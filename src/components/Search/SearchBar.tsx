import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { TagChips } from '@/components/common/TagChips';
import type { MailboxView, ParsedSearchQuery, SenderSuggestion, ThreadPage } from '@/lib/api';
import * as api from '@/lib/api';
import { accountColorClass, accountColorSwatchClass } from '@/lib/colors';
import { type PaletteItem, type PaletteRow, type PaletteTarget, rankPalette } from '@/lib/commandPalette';
import { errorText } from '@/lib/errors';
import { formatDate as formatDateIntl, formatTime as formatTimeIntl } from '@/lib/intl';
import { selectEffectiveAccountId, useAccountStore } from '@/stores/accountStore';
import { junkChip, useJunkStore } from '@/stores/junkStore';
import { useOverlay } from '@/stores/overlayStore';
import type { Email } from '@/types';

/** Detect an autocomplete trigger (`from:` or `to:` token) at the cursor position.
 *  Returns the field, the prefix typed so far, and the token's start index.
 *  Handles optional whitespace after the colon (e.g. `from: jo` as well as `from:jo`). */
function detectAutocompleteTrigger(
  text: string,
  cursor: number,
): { field: 'from' | 'to'; prefix: string; tokenStart: number } | null {
  const textUpToCursor = text.slice(0, cursor);
  // Match (from|to): followed by optional whitespace, then zero-or-more non-whitespace chars at end.
  // The trailing \S* must reach the end of the text-up-to-cursor, ensuring we're still typing the value.
  const match = /(?:^|\s)(from|to):\s*(\S*)$/i.exec(textUpToCursor);
  if (!match) return null;
  // Compute start of the 'from:' / 'to:' token, skipping any leading whitespace in the match.
  const leadingWs = match[0].length - match[0].trimStart().length;
  return {
    field: match[1].toLowerCase() as 'from' | 'to',
    prefix: match[2], // \S* guarantees no surrounding whitespace
    tokenStart: match.index + leadingWs,
  };
}

interface SearchBarProps {
  /** Query scope: an account id, or null for the unified ("All accounts")
   *  view — the backend then searches every enabled account. */
  accountId: string | null;
  /** The view the panel opened over: its preview lists what that view lists. */
  view: MailboxView;
  /** Places the palette can open (`buildPaletteItems`), ranked as you type. */
  paletteItems: PaletteItem[];
  onNavigate: (target: PaletteTarget) => void;
  onSelectEmail: (email: Email) => void;
  onApplySearch: (query: string) => void;
  onClose: () => void;
}

/** How many rows the panel previews. Applying the search lists them all. */
const PREVIEW_ROWS = 50;

export function SearchBar({
  accountId,
  view,
  paletteItems,
  onNavigate,
  onSelectEmail,
  onApplySearch,
  onClose,
}: SearchBarProps) {
  useOverlay();
  const { t, i18n } = useTranslation(['common', 'inbox']);
  const locale = i18n.language || 'en';
  // `accountId === null` is the unified view (search all enabled accounts) —
  // only a truly empty account list blocks searching. Sender autocomplete
  // needs one concrete account, so it falls back to the first enabled one.
  const hasAccounts = useAccountStore((s) => s.accounts.length > 0);
  const effectiveAccountId = useAccountStore((s) => selectEffectiveAccountId(s.accounts, s.activeAccountId));
  // Unified results mix accounts: each hit names its account with a chip.
  const accounts = useAccountStore((s) => s.accounts);
  const accountEmailById = useMemo(
    () => (accountId === null ? new Map(accounts.map((a) => [a.id, a.email])) : null),
    [accountId, accounts],
  );
  const verdicts = useJunkStore((s) => s.verdictsByEmail);
  const [query, setQuery] = useState('');
  const [isSearching, setIsSearching] = useState(false);
  const [results, setResults] = useState<ThreadPage | null>(null);
  const [searchError, setSearchError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const latestRequestIdRef = useRef(0);
  /** The query and promise for the currently in-flight fetch (if any) */
  const inFlightRef = useRef<{ query: string; promise: Promise<ThreadPage> } | null>(null);

  // Autocomplete state for from:/to: tokens
  const [autocomplete, setAutocomplete] = useState<{
    field: 'from' | 'to';
    prefix: string;
    tokenStart: number;
    suggestions: SenderSuggestion[];
    selectedIndex: number;
  } | null>(null);
  const autocompleteReqRef = useRef(0);

  // Places the query names, ranked on every key press (no backend call), and
  // the highlighted row Enter runs.
  const paletteRows = useMemo(() => rankPalette(paletteItems, query), [paletteItems, query]);
  const [highlight, setHighlight] = useState(0);
  // The rows can shrink while the palette is open (folders refetched after a
  // sync): clamp, so the row drawn highlighted is the one Enter runs.
  const activeRow = Math.min(highlight, Math.max(paletteRows.length - 1, 0));

  // Focus input on mount
  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  // Handle keyboard shortcuts
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        onClose();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [onClose]);

  useEffect(() => {
    return () => {
      if (debounceRef.current) {
        clearTimeout(debounceRef.current);
      }
    };
  }, []);

  const performSearch = useCallback(
    async (searchQuery: string): Promise<ThreadPage | null> => {
      if (!searchQuery.trim()) {
        setResults(null);
        setSearchError(null);
        setIsSearching(false);
        return null;
      }

      if (!accountId && !hasAccounts) {
        setResults(null);
        setSearchError('Select an account before searching.');
        setIsSearching(false);
        return null;
      }

      // Reuse an in-flight fetch for the same query
      if (inFlightRef.current && inFlightRef.current.query === searchQuery) {
        return inFlightRef.current.promise;
      }

      const requestId = latestRequestIdRef.current + 1;
      latestRequestIdRef.current = requestId;
      setIsSearching(true);
      setSearchError(null);

      // A search reaches flagged mail, and a hit must not paint without its warning.
      const promise = api
        .listThreads(accountId, searchQuery, view, false, null, PREVIEW_ROWS, false)
        .then(async (result) => {
          await useJunkStore.getState().fetchVerdicts(result.emails.map((email) => email.id));
          return result;
        });
      inFlightRef.current = { query: searchQuery, promise };

      try {
        const result = await promise;

        if (latestRequestIdRef.current !== requestId) {
          return result;
        }

        setResults(result);
        return result;
      } catch (error) {
        if (latestRequestIdRef.current !== requestId) {
          return null;
        }

        setResults(null);
        setSearchError(errorText(error));
        return null;
      } finally {
        if (latestRequestIdRef.current === requestId) {
          setIsSearching(false);
        }
        // Clear in-flight ref if it still points to this request
        if (inFlightRef.current && inFlightRef.current.promise === promise) {
          inFlightRef.current = null;
        }
      }
    },
    [accountId, hasAccounts, view],
  );

  /** Fetch sender suggestions for the current autocomplete trigger */
  const fetchSuggestions = useCallback(
    async (field: 'from' | 'to', prefix: string, tokenStart: number) => {
      const autocompleteAccountId = accountId ?? effectiveAccountId;
      if (!autocompleteAccountId) return;
      const reqId = autocompleteReqRef.current + 1;
      autocompleteReqRef.current = reqId;
      try {
        const suggestions = await api.autocompleteSenders(autocompleteAccountId, prefix, 8);
        if (autocompleteReqRef.current !== reqId) return;
        if (suggestions.length === 0) {
          setAutocomplete(null);
          return;
        }
        setAutocomplete({ field, prefix, tokenStart, suggestions, selectedIndex: 0 });
      } catch {
        if (autocompleteReqRef.current === reqId) setAutocomplete(null);
      }
    },
    [accountId, effectiveAccountId],
  );

  const handleInputChange = useCallback(
    (value: string) => {
      setQuery(value);
      setHighlight(0);

      // Check for autocomplete trigger at cursor position
      const cursor = inputRef.current?.selectionStart ?? value.length;
      const trigger = detectAutocompleteTrigger(value, cursor);
      if (trigger) {
        fetchSuggestions(trigger.field, trigger.prefix.trim(), trigger.tokenStart);
      } else {
        // Drop any lookup still in flight: a late answer would cover the places.
        autocompleteReqRef.current += 1;
        setAutocomplete(null);
      }

      // Debounce search — wait until user stops typing (800ms)
      if (debounceRef.current) {
        clearTimeout(debounceRef.current);
      }

      if (!value.trim()) {
        setResults(null);
        setSearchError(null);
        return;
      }

      debounceRef.current = setTimeout(() => {
        performSearch(value);
      }, 800);
    },
    [performSearch, fetchSuggestions],
  );

  /** Insert the selected sender into the query, replacing the autocomplete token */
  const applySuggestion = useCallback(
    (suggestion: SenderSuggestion) => {
      if (!autocomplete) return;
      const before = query.slice(0, autocomplete.tokenStart);
      const after = query.slice(inputRef.current?.selectionStart ?? query.length);
      const inserted = `${autocomplete.field}:${suggestion.email} `;
      const newValue = `${before}${inserted}${after}`;
      setQuery(newValue);
      setAutocomplete(null);
      // Restore focus and place cursor right after the inserted text
      queueMicrotask(() => {
        const input = inputRef.current;
        if (!input) return;
        const pos = before.length + inserted.length;
        input.focus();
        input.setSelectionRange(pos, pos);
      });
    },
    [autocomplete, query],
  );

  /** List every match for the query in the mail list and close. */
  const applySearch = useCallback(() => {
    if (debounceRef.current) {
      clearTimeout(debounceRef.current);
      debounceRef.current = null;
    }
    const trimmed = query.trim();
    if (!trimmed) return;
    onApplySearch(trimmed);
    onClose();
  }, [query, onApplySearch, onClose]);

  const runPaletteRow = useCallback(
    (row: PaletteRow) => {
      if (row.type === 'search') {
        applySearch();
        return;
      }
      onNavigate(row.item.target);
      onClose();
    },
    [applySearch, onNavigate, onClose],
  );

  /** Keyboard navigation for autocomplete dropdown */
  const handleInputKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLInputElement>) => {
      if (!autocomplete) {
        // Enter and the arrows pick an IME candidate while composing (zh).
        if (e.nativeEvent.isComposing || e.keyCode === 229) return;
        if (paletteRows.length === 0) return;
        if (e.key === 'ArrowDown') {
          e.preventDefault();
          setHighlight((activeRow + 1) % paletteRows.length);
        } else if (e.key === 'ArrowUp') {
          e.preventDefault();
          setHighlight((activeRow - 1 + paletteRows.length) % paletteRows.length);
        } else if (e.key === 'Enter') {
          e.preventDefault();
          runPaletteRow(paletteRows[activeRow]);
        }
        return;
      }
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setAutocomplete((prev) =>
          prev ? { ...prev, selectedIndex: (prev.selectedIndex + 1) % prev.suggestions.length } : null,
        );
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        setAutocomplete((prev) =>
          prev
            ? {
                ...prev,
                selectedIndex: (prev.selectedIndex - 1 + prev.suggestions.length) % prev.suggestions.length,
              }
            : null,
        );
      } else if (e.key === 'Tab' && autocomplete.suggestions.length > 0) {
        e.preventDefault();
        applySuggestion(autocomplete.suggestions[autocomplete.selectedIndex]);
      } else if (e.key === 'Enter' && autocomplete.suggestions.length > 0) {
        // Only apply suggestion if user actively navigated (not index 0) or prefix is short
        // Otherwise let Enter fall through to form submit for complete typed emails
        if (autocomplete.selectedIndex > 0 || autocomplete.prefix.length < 5) {
          e.preventDefault();
          applySuggestion(autocomplete.suggestions[autocomplete.selectedIndex]);
        } else {
          // Dismiss autocomplete and let form submit
          setAutocomplete(null);
        }
      } else if (e.key === 'Escape') {
        e.preventDefault();
        setAutocomplete(null);
      }
    },
    [autocomplete, applySuggestion, paletteRows, activeRow, runPaletteRow],
  );

  const handleSubmit = useCallback(
    (e: React.FormEvent) => {
      e.preventDefault();
      // If autocomplete dropdown is showing, Enter already got intercepted by onKeyDown.
      // If it wasn't (e.g., no suggestions), fall through to normal submit.
      applySearch();
    },
    [applySearch],
  );

  const handleResultClick = useCallback(
    (email: Email) => {
      const appliedQuery = query.trim();
      if (appliedQuery) onApplySearch(appliedQuery);
      onSelectEmail(email);
      onClose();
    },
    [onApplySearch, onClose, onSelectEmail, query],
  );

  return (
    <div className="fixed inset-0 z-50 flex items-start justify-center pt-[10vh] bg-black/50">
      {/* Capped to the viewport: with many places listed, the mail results
          shrink and scroll instead of running off the screen. */}
      <div className="w-full max-w-2xl max-h-[85vh] flex flex-col bg-white rounded-xl shadow-2xl overflow-hidden">
        {/* Search Input */}
        <form onSubmit={handleSubmit} className="relative">
          <div className="flex items-center px-4 border-b border-gray-200">
            <svg className="w-5 h-5 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                strokeWidth={2}
                d="M21 21l-6-6m2-5a7 7 0 11-14 0 7 7 0 0114 0z"
              />
            </svg>
            <input
              ref={inputRef}
              type="text"
              value={query}
              onChange={(e) => handleInputChange(e.target.value)}
              onKeyDown={handleInputKeyDown}
              // Limited to the operators the list understands.
              placeholder={t('inbox:searchBox.fullPlaceholder', {
                operators:
                  'from:, to:, cc:, subject:, has:attachment, before:YYYY-MM-DD, after:YYYY-MM-DD, id:, tag:, tag:intent=…',
              })}
              className="flex-1 px-4 py-4 text-lg outline-none"
            />
            {isSearching && <div className="animate-spin rounded-full h-5 w-5 border-b-2 border-primary-600"></div>}
            <button type="button" onClick={onClose} className="ml-2 p-2 text-gray-400 hover:text-gray-600 rounded-lg">
              <svg className="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
              </svg>
            </button>
          </div>
        </form>

        {/* Autocomplete dropdown for from:/to: */}
        {autocomplete && autocomplete.suggestions.length > 0 && (
          <div className="border-b border-gray-200 bg-white max-h-64 overflow-y-auto">
            {autocomplete.suggestions.map((s, idx) => (
              <button
                key={s.email}
                type="button"
                onMouseDown={(e) => {
                  e.preventDefault(); // keep input focused
                  applySuggestion(s);
                }}
                onMouseEnter={() => setAutocomplete((prev) => (prev ? { ...prev, selectedIndex: idx } : null))}
                className={`w-full text-left px-4 py-2 flex items-center gap-3 ${
                  idx === autocomplete.selectedIndex ? 'bg-primary-50' : 'hover:bg-gray-50'
                }`}
              >
                <svg
                  className="w-4 h-4 text-gray-400 flex-shrink-0"
                  fill="none"
                  stroke="currentColor"
                  viewBox="0 0 24 24"
                >
                  <path
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    strokeWidth={2}
                    d="M16 12a4 4 0 10-8 0 4 4 0 008 0zm0 0v1.5a2.5 2.5 0 005 0V12a9 9 0 10-9 9m4.5-1.206a8.959 8.959 0 01-4.5 1.207"
                  />
                </svg>
                <div className="flex-1 min-w-0">
                  {s.name && s.name !== s.email && <div className="text-sm text-gray-900 truncate">{s.name}</div>}
                  <div
                    className={`${s.name && s.name !== s.email ? 'text-xs text-gray-500' : 'text-sm text-gray-900'} truncate`}
                  >
                    {s.email}
                  </div>
                </div>
              </button>
            ))}
            <div className="px-4 py-1.5 text-[10px] text-gray-400 border-t border-gray-100 bg-gray-50">
              {t('inbox:searchBox.autocompleteHint')}
            </div>
          </div>
        )}

        {/* Places the query names (views, accounts, folders…), then "search mail" */}
        {!autocomplete && paletteRows.length > 0 && (
          <ul className="border-b border-gray-200 py-1">
            {paletteRows.map((row, idx) => (
              <li key={row.type === 'search' ? 'search' : row.item.id}>
                <button
                  type="button"
                  data-testid="palette-row"
                  onMouseDown={(e) => e.preventDefault() /* keep input focused */}
                  onClick={() => runPaletteRow(row)}
                  onMouseEnter={() => setHighlight(idx)}
                  className={`w-full text-left px-4 py-2 flex items-center gap-3 text-sm ${
                    idx === activeRow ? 'bg-primary-50' : 'hover:bg-gray-50'
                  }`}
                >
                  {row.type === 'search' ? (
                    <span className="flex-1 truncate text-gray-700">
                      {t('inbox:palette.searchMail', { query: query.trim() })}
                    </span>
                  ) : (
                    <>
                      {row.item.color && (
                        <span
                          data-testid="palette-account-color"
                          className={`w-2 h-2 rounded-full flex-shrink-0 ${accountColorSwatchClass(row.item.color)}`}
                          aria-hidden="true"
                        />
                      )}
                      <span className="flex-1 truncate text-gray-900">{row.item.label}</span>
                      <span className="flex-shrink-0 max-w-[50%] truncate text-xs text-gray-500">{row.item.hint}</span>
                    </>
                  )}
                </button>
              </li>
            ))}
          </ul>
        )}

        {/* Search Tips */}
        {!query && (
          <div className="p-4 bg-gray-50 border-b border-gray-200">
            <h4 className="text-xs font-semibold text-gray-500 uppercase mb-2">{t('inbox:searchTips.title')}</h4>
            <p className="text-sm text-gray-600 mb-2">{t('inbox:searchTips.goToHint')}</p>
            <div className="grid grid-cols-2 gap-2 text-sm text-gray-600">
              <div>
                <code className="text-primary-600">from:</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.senderHint')}
              </div>
              <div>
                <code className="text-primary-600">to:</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.recipientHint')}
              </div>
              <div>
                <code className="text-primary-600">cc:</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.ccHint')}
              </div>
              <div>
                <code className="text-primary-600">subject:</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.subjectHint')}
              </div>
              <div>
                <code className="text-primary-600">has:attachment</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.attachmentHint')}
              </div>
              <div>
                <code className="text-primary-600">is:unread</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.unreadHint')}
              </div>
              <div>
                <code className="text-primary-600">after:</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.afterHint')}
              </div>
              <div>
                <code className="text-primary-600">before:</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.beforeHint')}
              </div>
              <div>
                <code className="text-primary-600">tag:</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.tagHint')}
              </div>
              <div className="col-span-2">
                <code className="text-primary-600">"…" OR -… ( )</code> {/* // i18n-ignore: literal query syntax */}{' '}
                {t('inbox:searchTips.booleanHint')}
              </div>
              <div>
                {/* // i18n-ignore (next line): today / this week / this month are literal query values */}
                <code className="text-primary-600">today</code> {/* // i18n-ignore */} /{' '}
                <code className="text-primary-600">this week</code> {/* // i18n-ignore */} /{' '}
                <code className="text-primary-600">this month</code> {/* // i18n-ignore */}
              </div>
            </div>
          </div>
        )}

        {/* Parsed Query Info */}
        {results?.parsedQuery && <ParsedQueryDisplay query={results.parsedQuery} />}

        {/* Results */}
        <div className="max-h-96 min-h-0 overflow-y-auto">
          {searchError && (
            <div className="p-4 border-b border-red-100 bg-red-50 text-sm text-red-700">
              Search failed: {searchError}
            </div>
          )}
          {results && results.emails.length === 0 && (
            <div className="p-8 text-center text-gray-500">No emails found for "{query}"</div>
          )}
          {results && results.emails.length > 0 && (
            <ul>
              {results.emails.map((email) => {
                const junk = junkChip(email.id, [], verdicts[email.id]);
                return (
                  <li key={email.id}>
                    <button
                      onClick={() => handleResultClick(email)}
                      className="relative w-full text-left px-4 py-3 hover:bg-gray-50 transition-colors border-b border-gray-100"
                    >
                      {/* The account's colour on the left edge, like the mail list's band in All accounts, here in every scope. */}
                      <span
                        data-testid="account-bar"
                        className={`absolute left-0 top-1.5 bottom-1.5 w-[3px] rounded-r ${accountColorClass(accounts, email.accountId)}`}
                        aria-hidden="true"
                      />
                      <div className="flex items-center justify-between">
                        <span className="flex items-center gap-2 min-w-0">
                          <span className={`font-medium truncate ${email.isRead ? 'text-gray-700' : 'text-gray-900'}`}>
                            {email.sender}
                          </span>
                          {accountEmailById && (
                            <span
                              data-testid="account-chip"
                              className="inline-flex items-center gap-1 flex-shrink-0 max-w-[16rem] rounded-full px-1.5 text-[11px] bg-gray-100 text-gray-700"
                            >
                              <span
                                className={`w-1.5 h-1.5 rounded-full flex-shrink-0 ${accountColorClass(accounts, email.accountId)}`}
                                aria-hidden="true"
                              />
                              <span className="truncate">
                                {accountEmailById.get(email.accountId) ?? email.accountId}
                              </span>
                            </span>
                          )}
                          {junk && (
                            <span data-testid="junk-chip" className="flex-shrink-0">
                              <TagChips tags={[junk]} compact nowrap />
                            </span>
                          )}
                        </span>
                        <span className="text-xs text-gray-400">{formatDate(email.timestamp, locale)}</span>
                      </div>
                      <div className={`text-sm ${email.isRead ? 'text-gray-500' : 'text-gray-700'}`}>
                        {email.subject || t('common:labels.noSubject')}
                      </div>
                      <div className="text-sm text-gray-400 truncate">{email.snippet}</div>
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
        </div>

        {/* Footer */}
        {results && (
          <div className="px-4 py-2 bg-gray-50 border-t border-gray-200 text-xs text-gray-500">
            {results.nextCursor
              ? t('inbox:searchPanel.firstResults', { count: results.emails.length })
              : t('inbox:searchPanel.results', { count: results.emails.length })}
          </div>
        )}
      </div>
    </div>
  );
}

function ParsedQueryDisplay({ query }: { query: ParsedSearchQuery }) {
  const { i18n } = useTranslation();
  const locale = i18n.language || 'en';
  const filters = [];
  if (query.fromFilter) filters.push(`from: ${query.fromFilter}`);
  if (query.toFilter) filters.push(`to: ${query.toFilter}`);
  if (query.ccFilter) filters.push(`cc: ${query.ccFilter}`);
  if (query.subjectFilter) filters.push(`subject: ${query.subjectFilter}`);
  if (query.isUnread) filters.push('unread only');
  if (query.hasAttachment === true) filters.push('has:attachment');
  if (query.hasAttachment === false) filters.push('-has:attachment');
  const numericDate: Intl.DateTimeFormatOptions = { year: 'numeric', month: 'numeric', day: 'numeric' };
  if (query.afterTimestamp) filters.push(`after: ${formatDateIntl(query.afterTimestamp, locale, numericDate)}`);
  if (query.beforeTimestamp) filters.push(`before: ${formatDateIntl(query.beforeTimestamp, locale, numericDate)}`);
  if (query.keywords.length > 0) filters.push(`keywords: ${query.keywords.join(', ')}`);

  if (filters.length === 0) return null;

  return (
    <div className="px-4 py-2 bg-blue-50 border-b border-blue-100">
      <div className="flex items-center gap-2 text-xs text-blue-700">
        <svg className="w-4 h-4" fill="currentColor" viewBox="0 0 20 20">
          <path d="M9 4.804A7.968 7.968 0 005.5 4c-1.255 0-2.443.29-3.5.804v10A7.969 7.969 0 015.5 14c1.669 0 3.218.51 4.5 1.385A7.962 7.962 0 0114.5 14c1.255 0 2.443.29 3.5.804v-10A7.968 7.968 0 0014.5 4c-1.255 0-2.443.29-3.5.804V12a1 1 0 11-2 0V4.804z" />
        </svg>
        <span>Searching: {filters.join(' • ')}</span>
      </div>
    </div>
  );
}

function formatDate(timestamp: number, locale: string): string {
  const date = new Date(timestamp * 1000);
  const now = new Date();
  const diff = now.getTime() - date.getTime();

  if (diff < 24 * 60 * 60 * 1000) {
    return formatTimeIntl(timestamp, locale, { hour: '2-digit', minute: '2-digit' });
  } else if (diff < 7 * 24 * 60 * 60 * 1000) {
    return formatDateIntl(timestamp, locale, { weekday: 'short' });
  } else {
    return formatDateIntl(timestamp, locale, { month: 'short', day: 'numeric' });
  }
}
