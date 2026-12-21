import { type ReactNode, useCallback, useEffect, useMemo, useRef } from 'react';
import { useTranslation } from 'react-i18next';
import { usePersistedPref } from '@/hooks/usePersistedPref';
import { useSenderNames } from '@/hooks/useSenderNames';
import { accountColorClass } from '@/lib/colors';
import { filterFromQuery } from '@/lib/filterQuery';
import {
  BUILTIN_NEWSLETTERS_ID,
  formatUnreadBadge,
  resolveActiveInboxTab,
  resolveVisibleProviderCategories,
  VIRTUAL_CATEGORY_DOT,
  VIRTUAL_CATEGORY_TAB_ACTIVE,
  VIRTUAL_CATEGORY_TAB_TEXT,
} from '@/lib/inboxCategories';
import {
  DEFAULT_LIST_COLUMNS,
  DEFAULT_LIST_SORT,
  LIST_COLUMNS_PREF,
  type ListColumns,
  listSortable,
  nextListSort,
  parseListColumns,
} from '@/lib/listColumns';
import { selectPageFailed } from '@/lib/listPaging';
import { mailboxTitle } from '@/lib/mailboxTitle';
import { isUnifiedMode, type SyncProgress, selectEffectiveAccountId, useAccountStore } from '@/stores/accountStore';
import { useEmailStore } from '@/stores/emailStore';
import { useFilterStore } from '@/stores/filterStore';
import { isHiddenFromInbox, isFlagged as isJunkFlagged, useJunkStore } from '@/stores/junkStore';
import { useSelectionStore } from '@/stores/selectionStore';
import { useShortcutStore } from '@/stores/shortcutStore';
import { useTagStore } from '@/stores/tagStore';
import type { Email, EmailCategory, InboxTabKey, SmartFilter, TagCriterion, VirtualCategory } from '@/types';
import { ActiveSearchNotice } from './ActiveSearchNotice';
import { BulkToolbar } from './BulkToolbar';
import type { RulePrefill } from './EmailRow';
import { FolderCleanup } from './FolderCleanup';
import { InboxSearchBox } from './InboxSearchBox';
import { InboxTagFilterBar } from './InboxTagFilterBar';
import { ListColumnHeader } from './ListColumnHeader';
import { ReadFilterToggle } from './ReadFilterToggle';
import { VirtualEmailList } from './VirtualEmailList';

interface InboxProps {
  emails: Email[];
  isLoading: boolean;
  isSyncing: boolean;
  syncProgress: SyncProgress | null;
  isLoadingMore: boolean;
  hasMore: boolean;
  selectedEmailId: string | null;
  /** `auto` is set when the split layout picked the email itself (first load
   *  of a list), not the user — such a selection must not mark it read. */
  onSelectEmail: (email: Email, opts?: { auto?: boolean }) => void;
  onLoadMore: () => void;
  /** Ask again for what failed: the first page or the next one. */
  onRetry?: () => void;
  onAddSenderFilter?: (senderEmail: string) => void;
  onHideSenderFromFilters?: (senderEmail: string) => void;
  onCreateAttachmentRule?: (prefill: RulePrefill) => void;
  onCreateClassificationRule?: (prefill: RulePrefill) => void;
  selectedCategories: Set<EmailCategory>;
  /** Replace the current category selection with a new set. Called when the user picks a tab. */
  onSelectCategories: (categories: Set<EmailCategory>) => void;
  /** When false, category tabs are hidden and filtering is bypassed (e.g. for IMAP accounts). */
  showCategoryFilter?: boolean;
  /** Categories actually configured for sync on the active Gmail account. Drives which
   *  tabs are visible — users can't filter by a category they haven't opted to sync.
   *  When undefined, no tabs render (treated as "not yet known"). The parent should
   *  combine this with `showCategoryFilter` to gate visibility for non-Gmail accounts. */
  availableCategories?: EmailCategory[];
  /** Unified active tab (All, provider category, or virtual category). When omitted,
   *  derived from `selectedCategories` for backwards compatibility with legacy callers. */
  activeTab?: InboxTabKey;
  /** Called when the user selects any tab (All, provider category, or virtual category). */
  onSelectTab?: (tab: InboxTabKey) => void;
  /** User-configured virtual categories rendered alongside provider category tabs. */
  virtualCategories?: VirtualCategory[];
  /** Capped unread thread counts (`100` -> `"99+"`) keyed by serialized `InboxTabKey`. */
  tabUnreadCounts?: Record<string, number>;
  /** Open the virtual categories manager modal (optionally pre-filled with tag chips). */
  onManageVirtualCategories?: (prefillTags?: TagCriterion[]) => void;
  /** Ranked tag suggestions powering the collapsible tag-chip filter bar. */
  tagSuggestions?: SmartFilter[];
  /** Currently checked secondary tag filter chips. */
  selectedTagChips?: TagCriterion[];
  onToggleTagChip?: (tag: TagCriterion) => void;
  onClearTagChips?: () => void;
  /** Whether the collapsible tag-chip bar below tabs is expanded. */
  tagBarOpen?: boolean;
  onToggleTagBar?: () => void;
  /** True on the Inbox view: shows the tag-filter toggle button and virtual-category affordances. */
  showTagFilterControls?: boolean;
  onCollapse?: () => void;
  /** Header chat button. With the panel open it starts a fresh chat; with the
   *  panel closed (`isChatPanelOpen` false) it re-docks the panel. Omitted
   *  when AI is disabled. */
  onNewChat?: () => void;
  /** Whether the docked chat panel is visible; picks the header button's label. */
  isChatPanelOpen?: boolean;
  onOpenInTab?: (email: Email) => void;
  /** Open a new chat session seeded with the cleaned email thread. */
  onChatAboutThread?: (email: Email) => void;
  /** When true, the first email is not auto-selected on load (used in full-width layout). */
  disableAutoSelect?: boolean;
  /** When true, the list fills the available width instead of using the fixed 384px sidebar width. */
  fullWidth?: boolean;
  /** Display name of the active account shown in the inbox title. */
  accountName?: string;
  /** Pane title: the mailbox the user opened plus the account (see `mailboxTitle`). */
  title?: string;
  /** Account ID used for sender autocomplete in the inline search box. */
  accountId?: string | null;
  /** Called when the user submits a search query from the inline search box. */
  onSearch?: (query: string) => void;
  /** Sync now, offered by the empty list of an account with no mail yet. */
  onSync?: () => void;
  /** Column width in pixels for the split layout (resizable). Omitted: 384px. */
  width?: number;
}

interface CategoryTabConfig {
  key: EmailCategory;
  /** Tailwind text color class kept on the tab label (active and inactive). */
  textColor: string;
  /** Tailwind color classes for the active tab (text + bottom-border). */
  activeColor: string;
  icon: ReactNode;
}

const CATEGORIES: CategoryTabConfig[] = [
  {
    key: 'primary',
    textColor: 'text-blue-600',
    activeColor: 'text-blue-600 border-blue-600',
    icon: (
      <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          d="M3 8l7.89 5.26a2 2 0 002.22 0L21 8M5 19h14a2 2 0 002-2V7a2 2 0 00-2-2H5a2 2 0 00-2 2v10a2 2 0 002 2z"
        />
      </svg>
    ),
  },
  {
    key: 'social',
    textColor: 'text-pink-600',
    activeColor: 'text-pink-600 border-pink-600',
    icon: (
      <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          d="M17 20h5v-2a4 4 0 00-3-3.87M9 20H4v-2a4 4 0 013-3.87m6-2a4 4 0 100-8 4 4 0 000 8zm6 0a3 3 0 100-6 3 3 0 000 6zM7 12a3 3 0 100-6 3 3 0 000 6z"
        />
      </svg>
    ),
  },
  {
    key: 'updates',
    textColor: 'text-amber-600',
    activeColor: 'text-amber-600 border-amber-600',
    icon: (
      <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          d="M13 16h-1v-4h-1m1-4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z"
        />
      </svg>
    ),
  },
  {
    key: 'forums',
    textColor: 'text-purple-600',
    activeColor: 'text-purple-600 border-purple-600',
    icon: (
      <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          d="M17 8h2a2 2 0 012 2v6a2 2 0 01-2 2h-2v3l-4-3H7a2 2 0 01-2-2v-1m12-6V5a2 2 0 00-2-2H5a2 2 0 00-2 2v8a2 2 0 002 2h2l4 3v-3h2"
        />
      </svg>
    ),
  },
  {
    key: 'promotions',
    textColor: 'text-emerald-600',
    activeColor: 'text-emerald-600 border-emerald-600',
    icon: (
      <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
        <path
          strokeLinecap="round"
          strokeLinejoin="round"
          d="M7 7h.01M7 3h5c.512 0 1.024.195 1.414.586l7 7a2 2 0 010 2.828l-7 7a2 2 0 01-2.828 0l-7-7A1.994 1.994 0 013 12V7a4 4 0 014-4z"
        />
      </svg>
    ),
  },
];

export function Inbox({
  emails,
  isLoading,
  isSyncing,
  isLoadingMore,
  hasMore,
  selectedEmailId,
  onSelectEmail,
  onLoadMore,
  onRetry,
  onAddSenderFilter,
  onHideSenderFromFilters,
  onCreateAttachmentRule,
  onCreateClassificationRule,
  selectedCategories,
  onSelectCategories,
  showCategoryFilter = true,
  availableCategories,
  activeTab: controlledActiveTab,
  onSelectTab,
  virtualCategories = [],
  tabUnreadCounts,
  onManageVirtualCategories,
  tagSuggestions = [],
  selectedTagChips = [],
  onToggleTagChip,
  onClearTagChips,
  tagBarOpen = false,
  onToggleTagBar,
  showTagFilterControls = false,
  onCollapse,
  onNewChat,
  onOpenInTab,
  onChatAboutThread,
  disableAutoSelect = false,
  fullWidth = false,
  accountName,
  title,
  isChatPanelOpen = true,
  accountId,
  onSearch,
  onSync,
  width,
}: InboxProps) {
  const { t } = useTranslation(['inbox', 'common', 'chat', 'sidebar']);
  const enabledVirtualCategories = useMemo(() => virtualCategories.filter((vc) => vc.enabled), [virtualCategories]);

  // Only render provider tabs for categories the active account is actually
  // syncing, or synthesize `primary` on IMAP when virtual categories are active
  // so IMAP users get `All | Primary | <virtuals>` split-inbox tabs.
  const visibleProviderKeys = useMemo(() => {
    const providerAllowed = showCategoryFilter ? availableCategories : undefined;
    return resolveVisibleProviderCategories(providerAllowed, showTagFilterControls ? enabledVirtualCategories : []);
  }, [availableCategories, showCategoryFilter, showTagFilterControls, enabledVirtualCategories]);

  const visibleCategories = useMemo(() => {
    const allowed = new Set(visibleProviderKeys);
    return CATEGORIES.filter((c) => allowed.has(c.key));
  }, [visibleProviderKeys]);

  const searchQuery = useEmailStore((s) => s.searchQuery);
  const unreadOnly = useEmailStore((s) => s.unreadOnly);
  const setUnreadOnly = useEmailStore((s) => s.setUnreadOnly);
  const pageFailed = useEmailStore((s) => selectPageFailed(s.paging));
  const listError = useEmailStore((s) => s.listError);

  // Active tab selection model:
  // When `activeTab` is passed by the parent, resolve it against visible provider
  // and enabled virtual tabs (falling back to "all" during search or if a tab
  // vanished). Otherwise derive it from legacy `selectedCategories` for tests.
  const activeTab: InboxTabKey = useMemo(() => {
    if (controlledActiveTab) {
      return resolveActiveInboxTab(controlledActiveTab, visibleProviderKeys, virtualCategories, searchQuery);
    }
    if (searchQuery || visibleCategories.length === 0) return { kind: 'all' };
    const allSelected = visibleCategories.every((c) => selectedCategories.has(c.key));
    if (allSelected || selectedCategories.size === 0) return { kind: 'all' };
    if (selectedCategories.size === 1) {
      const only = Array.from(selectedCategories)[0];
      if (visibleCategories.some((c) => c.key === only)) return { kind: 'category', category: only };
    }
    return { kind: 'all' };
  }, [controlledActiveTab, visibleProviderKeys, virtualCategories, searchQuery, visibleCategories, selectedCategories]);

  // Per-account guard: ensures the auto-expand-to-All recovery (see effect below)
  // fires at most once per account per app session, so an explicit user pick
  // isn't immediately overridden.
  const autoExpandedAccountsRef = useRef<Set<string>>(new Set());

  const handleSelectTab = useCallback(
    (tab: InboxTabKey) => {
      if (onSelectTab) {
        onSelectTab(tab);
      } else if (tab.kind === 'all') {
        onSelectCategories(new Set(visibleCategories.map((c) => c.key)));
      } else if (tab.kind === 'category') {
        onSelectCategories(new Set([tab.category]));
      }
      // User made an explicit choice — mark this account as handled so the
      // auto-expand effect below stops nudging the selection.
      if (accountId) autoExpandedAccountsRef.current.add(accountId);
    },
    [accountId, onSelectTab, onSelectCategories, visibleCategories],
  );
  // `min-w-0` pairs with `flex-1`: without it the column keeps its
  // min-content width and overflows (clipping its own toolbar buttons) rather
  // than narrowing when something else — e.g. the docked chat panel — takes
  // horizontal space.
  // Split layout: a fixed column, resizable when the parent passes `width`.
  // Like the old `w-96`, it may still shrink when the window is too narrow.
  const widthClass = fullWidth ? 'flex-1 min-w-0' : width === undefined ? 'w-96' : '';
  const widthStyle = !fullWidth && width !== undefined ? { width } : undefined;
  const scrollContainerRef = useRef<HTMLDivElement>(null);

  // Unified ("All accounts") mode: rows get a colored per-account indicator,
  // and sender autocomplete falls back to the first enabled account (the
  // sentinel id must never reach the backend).
  const isUnified = useAccountStore((s) => isUnifiedMode(s.activeAccountId));
  const allAccounts = useAccountStore((s) => s.accounts);
  const autocompleteAccountId = useAccountStore((s) => selectEffectiveAccountId(s.accounts, s.activeAccountId));
  const activeFilter = useFilterStore((s) => s.activeFilter);
  // Search results mix every account, so they also get a readable chip.
  const showAccountChip = Boolean(searchQuery);
  const accountEmailById = useMemo(() => new Map(allAccounts.map((a) => [a.id, a.email])), [allAccounts]);
  const getAccountBadge = useMemo(() => {
    if (!isUnified) return undefined;
    return (email: Email) => ({
      colorClass: accountColorClass(allAccounts, email.accountId),
      label: accountEmailById.get(email.accountId) ?? email.accountId,
      chip: showAccountChip,
    });
  }, [isUnified, allAccounts, accountEmailById, showAccountChip]);
  // Each row is judged against its own account, never the active one: the
  // unified view mixes rows from several.
  const getOwnerEmail = useCallback((email: Email) => accountEmailById.get(email.accountId), [accountEmailById]);

  // A selection belongs to the list it was made in: switching account,
  // mailbox, filter or search clears it.
  const listScope = useEmailStore((s) => s.listScope);
  // A search or smart filter replaces the Sent list with its own results.
  const inSentView = listScope === 'sent' && !searchQuery && !activeFilter;
  const activeAccountId = useAccountStore((s) => s.activeAccountId);
  const clearSelection = useSelectionStore((s) => s.clear);
  const hasSelection = useSelectionStore((s) => s.ids.size > 0);
  // biome-ignore lint/correctness/useExhaustiveDependencies: the deps are the triggers, not values read by the effect
  useEffect(() => clearSelection(), [activeAccountId, listScope, activeFilter, searchQuery, clearSelection]);

  // The full-width list's column header: its sort (session state, applied by
  // the backend to every page) and its optional columns (a saved preference).
  // The split layout has no header, so it lists newest first.
  const listSort = useEmailStore((s) => s.listSort);
  const setListSort = useEmailStore((s) => s.setListSort);
  const [listColumns, setListColumns] = usePersistedPref<ListColumns>(LIST_COLUMNS_PREF, DEFAULT_LIST_COLUMNS, {
    parse: parseListColumns,
  });
  const sortIsDefault = listSort.key === DEFAULT_LIST_SORT.key && listSort.dir === DEFAULT_LIST_SORT.dir;
  useEffect(() => {
    if (!fullWidth && !sortIsDefault) setListSort(DEFAULT_LIST_SORT);
  }, [fullWidth, sortIsDefault, setListSort]);

  const clearSearchQuery = useEmailStore((s) => s.clearSearchQuery);
  const focusEmailId = useEmailStore((s) => s.focusEmailId);
  const navigationMode = useEmailStore((s) => s.navigationMode);

  const filteredEmails = useMemo(() => {
    // When search or smart filter is active, emails are already server-filtered
    if (searchQuery || activeFilter) return emails;
    // In navigation mode (jumped to a specific email), skip category filtering
    if (navigationMode) return emails;
    if (controlledActiveTab) {
      // Virtual categories and "All" span every provider category (server-filtered).
      if (activeTab.kind !== 'category') return emails;
      if (!showCategoryFilter && !showTagFilterControls) return emails;
      return emails.filter((email) => email.category === activeTab.category);
    }
    // Legacy callers passing only `selectedCategories` (without `activeTab`).
    if (!showCategoryFilter || selectedCategories.size === 0) return emails;
    return emails.filter((email) => selectedCategories.has(email.category));
  }, [
    emails,
    controlledActiveTab,
    activeTab,
    selectedCategories,
    activeFilter,
    navigationMode,
    showCategoryFilter,
    showTagFilterControls,
    searchQuery,
  ]);

  // Junk removal is applied last and only when the user asked for it. It is a
  // view filter, nothing more: the message stays where the server put it and
  // remains reachable through search and the provider's own folders. A search
  // or an explicit smart filter bypasses it — when the user went looking for
  // something, hiding results would be the wrong answer.
  const junkFlaggedAction = useJunkStore((s) => s.flaggedAction);
  const junkVerdicts = useJunkStore((s) => s.verdictsByEmail);
  const visibleEmails = useMemo(() => {
    if (junkFlaggedAction !== 'hide') return filteredEmails;
    if (searchQuery || activeFilter) return filteredEmails;
    return filteredEmails.filter((email) => !isHiddenFromInbox(junkVerdicts[email.id], junkFlaggedAction));
  }, [filteredEmails, junkFlaggedAction, junkVerdicts, searchQuery, activeFilter]);
  // Rows of the user's own messages name their recipients the way those
  // people sign when they write in.
  const nameOf = useSenderNames(visibleEmails);

  // Whether any of the loaded messages are flagged, regardless of the current
  // setting — the toggle only appears when it would do something.
  //
  // Deliberately not shown as a number. This counts the *loaded* rows, and the
  // list loads incrementally, so the figure climbed as the user scrolled: a
  // label that changes while you read it describes nothing, and reads as though
  // junk were arriving live.
  const flaggedCount = useMemo(
    () => filteredEmails.filter((email) => isJunkFlagged(junkVerdicts[email.id])).length,
    [filteredEmails, junkVerdicts],
  );
  const setJunkFlaggedAction = useJunkStore((s) => s.setFlaggedAction);

  // Keyboard shortcuts walk the rows the user sees (useGlobalShortcuts):
  // publish them, and forget them when the list goes away.
  const setListEmails = useShortcutStore((s) => s.setListEmails);
  const setCursor = useShortcutStore((s) => s.setCursor);
  const cursorId = useShortcutStore((s) => s.cursorId);
  useEffect(() => setListEmails(visibleEmails), [visibleEmails, setListEmails]);
  useEffect(() => () => setListEmails([]), [setListEmails]);
  // A click moves the keyboard cursor too, so j/k continue from there.
  const handleSelectEmail = useCallback(
    (email: Email, opts?: { auto?: boolean }) => {
      setCursor(email.id);
      onSelectEmail(email, opts);
    },
    [setCursor, onSelectEmail],
  );

  // Auto-expand the category selection to "All" when the active filter would
  // show an empty list despite emails being available in other categories.
  // Common after the first sync of a new account: the default selection is
  // "Primary" but the initial batch may only contain Updates/Promotions, so
  // the user would otherwise see a misleading empty inbox. We only nudge once
  // per account per session (tracked via the ref) so an explicit choice by
  // the user — including via handleTabClick above — is respected afterwards.
  // Legacy client-filtered auto-expand: only applies when the caller does not
  // control `activeTab` (server-filtered lists only contain rows of the active
  // tab, and the default tab is All anyway).
  useEffect(() => {
    if (controlledActiveTab) return;
    if (!accountId || !showCategoryFilter) return;
    if (isLoading || isSyncing) return;
    if (searchQuery || activeFilter || activeTab.kind !== 'category' || selectedTagChips.length > 0) return;
    if (visibleCategories.length <= 1) return;
    if (emails.length === 0) return;
    if (autoExpandedAccountsRef.current.has(accountId)) return;
    const hasAnyMatch = emails.some((e) => e.category === activeTab.category);
    if (!hasAnyMatch) {
      autoExpandedAccountsRef.current.add(accountId);
      handleSelectTab({ kind: 'all' });
    }
  }, [
    controlledActiveTab,
    accountId,
    emails,
    activeTab,
    selectedTagChips.length,
    visibleCategories,
    isSyncing,
    isLoading,
    showCategoryFilter,
    searchQuery,
    activeFilter,
    handleSelectTab,
  ]);

  // Load tags for visible emails
  const loadTags = useTagStore((s) => s.loadTags);
  useEffect(() => {
    if (filteredEmails.length === 0) return;
    const ids = filteredEmails.map((e) => e.id);
    void useJunkStore.getState().loadVerdicts(ids);
    void loadTags(ids);
  }, [filteredEmails, loadTags]);

  // Auto-select the first visible email once per list load (split layout
  // only). Armed while a list is loading or empty, spent by the first
  // auto-select or by any selection. Re-selecting on every null selection
  // reopened — and marked read — the next email as soon as the user closed
  // the pane or deleted/moved the open one.
  const autoSelectArmedRef = useRef(true);
  useEffect(() => {
    if (isLoading || filteredEmails.length === 0) {
      autoSelectArmedRef.current = true;
      return;
    }
    if (selectedEmailId) {
      autoSelectArmedRef.current = false;
      return;
    }
    if (disableAutoSelect || !autoSelectArmedRef.current) return;
    autoSelectArmedRef.current = false;
    onSelectEmail(filteredEmails[0], { auto: true });
  }, [disableAutoSelect, filteredEmails, selectedEmailId, isLoading, onSelectEmail]);

  // Check if we need to load more (content doesn't fill container)
  const checkIfNeedMoreEmails = useCallback(() => {
    const container = scrollContainerRef.current;
    if (!container || isLoadingMore || !hasMore || isLoading) return;

    const { scrollHeight, clientHeight } = container;
    // A hidden list reads as empty; `onVisible` asks again when it is back.
    if (clientHeight === 0) return;
    // If content doesn't fill the container (no scrollbar), load more
    if (scrollHeight <= clientHeight + 10) {
      onLoadMore();
    }
  }, [isLoadingMore, hasMore, isLoading, onLoadMore]);

  // Auto-load more if content doesn't fill the container
  useEffect(() => {
    // Small delay to let the DOM render first
    const timeoutId = setTimeout(checkIfNeedMoreEmails, 150);
    return () => clearTimeout(timeoutId);
  }, [checkIfNeedMoreEmails]);

  // Show loading only on initial load when we have no emails
  if (isLoading && emails.length === 0) {
    return (
      <div className={`${widthClass} border-r border-gray-200 bg-white flex items-center justify-center`}>
        <div className="text-center">
          <div className="animate-spin rounded-full h-8 w-8 border-b-2 border-primary-600 mx-auto"></div>
          <p className="mt-2 text-sm text-gray-500">{t('inbox:loadingEmails')}</p>
        </div>
      </div>
    );
  }

  // Decide which empty-state message to show in the list area.
  // The header (title + search + categories) stays visible in all cases so the
  // user can edit their search or switch categories even when the current
  // query/filter yields zero results.
  const hasActiveFilter = Boolean(searchQuery) || Boolean(activeFilter);
  const hasTagChips = showTagFilterControls && selectedTagChips.length > 0;
  const hasCategoryFilter = activeTab.kind !== 'all';
  // A sidebar filter travels as a one-token query; anything else is a
  // free-text search.
  const isTextSearch = Boolean(searchQuery?.trim()) && !filterFromQuery(searchQuery);
  const emptyStateMessage: string = listError
    ? t('inbox:list.firstPageFailed')
    : isSyncing
      ? t('inbox:emptyState.syncing')
      : unreadOnly
        ? t('inbox:readFilter.empty')
        : isTextSearch
          ? t('inbox:emptyState.noSearchResults')
          : hasActiveFilter || hasCategoryFilter || hasTagChips
            ? t('inbox:emptyState.noFilterResults')
            : t('inbox:emptyState.noEmails');
  // A search has its own way out (ActiveSearchNotice) and a sync is filling
  // the list, so neither gets a button here.
  const emptyStateAction = (() => {
    if (listError) return onRetry ? { label: t('common:actions.retry'), onClick: onRetry } : undefined;
    if (isSyncing || hasActiveFilter) return undefined;
    if (unreadOnly) return { label: t('inbox:emptyState.showAll'), onClick: () => setUnreadOnly(false) };
    if (hasTagChips && onClearTagChips) {
      return { label: t('inbox:tagFilterBar.clearFilters'), onClick: onClearTagChips };
    }
    if (hasCategoryFilter) {
      return { label: t('inbox:emptyState.showAllCategories'), onClick: () => handleSelectTab({ kind: 'all' }) };
    }
    return onSync ? { label: t('inbox:emptyState.syncNow'), onClick: onSync } : undefined;
  })();

  const displayedVirtualTabs = showTagFilterControls ? enabledVirtualCategories : [];
  const totalTabCount = visibleCategories.length + displayedVirtualTabs.length;
  const showTabs = totalTabCount > 0 || (showTagFilterControls && Boolean(onManageVirtualCategories));
  const showTagBar = showTagFilterControls && (tagBarOpen || selectedTagChips.length > 0);
  const activeVirtualCategory =
    activeTab.kind === 'virtual' ? (enabledVirtualCategories.find((vc) => vc.id === activeTab.id) ?? null) : null;
  const scopedBannerAccounts = (() => {
    if (!isUnified || searchQuery || activeFilter || !activeVirtualCategory) return [];
    const ids = activeVirtualCategory.accountIds ?? [];
    if (ids.length === 0) return [];
    const byId = new Map(allAccounts.map((a) => [a.id, a]));
    const matched = [];
    for (const id of ids) {
      const acc = byId.get(id);
      if (acc?.enabled) matched.push(acc);
    }
    return matched;
  })();
  const virtualTabLabel = (vc: VirtualCategory) =>
    vc.id === BUILTIN_NEWSLETTERS_ID && vc.name === 'Newsletters'
      ? t('inbox:virtualCategories.presets.newsletters')
      : vc.name;
  return (
    <div
      className={`${widthClass} border-r border-gray-200 bg-gradient-to-b from-white to-gray-50 flex flex-col`}
      style={widthStyle}
    >
      <div className={`px-4 pt-4 ${showTabs ? '' : 'pb-4'} border-b border-gray-200 bg-white`}>
        {/* While rows are selected the bulk toolbar takes the header row's
            place (count, select-all, actions); the tabs stay below it. */}
        {hasSelection ? (
          <div className="min-h-9 flex items-center">
            <BulkToolbar emails={visibleEmails} />
          </div>
        ) : (
          <div className="flex items-center gap-2">
            {/* Title */}
            {/* The title gives way before the search: it truncates, the
                search keeps room to type (the header also holds the
                All / Unread toggle). */}
            <div className="flex items-center gap-1.5 max-w-[45%] min-w-0">
              <h2 className="text-lg font-semibold text-gray-900 truncate">
                {title ?? mailboxTitle('inbox', accountName, (key) => t(key as 'sidebar:inbox'))}
              </h2>
              {isSyncing && (
                <div className="animate-spin rounded-full h-3.5 w-3.5 border-b-2 border-primary-600 flex-shrink-0" />
              )}
            </div>

            {/* Inline search — centered, ~50ch wide.
                Only shown in full-width layout. In split layout the lateral
                search bar is used instead, so we hide this to avoid duplication. */}
            {fullWidth && (
              <div className="flex-1 flex justify-center min-w-[10rem]">
                <InboxSearchBox
                  accountId={isUnified ? autocompleteAccountId : accountId}
                  externalQuery={searchQuery ?? ''}
                  onSubmit={(q) => onSearch?.(q)}
                  onClear={clearSearchQuery}
                />
              </div>
            )}

            {/* Action buttons */}
            <div className="flex items-center gap-1 flex-shrink-0">
              <ReadFilterToggle />
              {showTagFilterControls && onToggleTagBar && (
                <button
                  type="button"
                  onClick={onToggleTagBar}
                  aria-expanded={showTagBar}
                  aria-label={t('inbox:tagFilterBar.toggleAria')}
                  title={t('inbox:tagFilterBar.toggleTitle')}
                  data-testid="inbox-tag-filter-toggle"
                  className={`relative inline-flex items-center gap-1 p-1.5 rounded transition-colors ${
                    showTagBar || selectedTagChips.length > 0
                      ? 'bg-primary-100 text-primary-700'
                      : 'text-gray-400 hover:text-gray-600 hover:bg-gray-100'
                  }`}
                >
                  <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
                    <path
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      d="M3 4a1 1 0 011-1h16a1 1 0 011 1v2.586a1 1 0 01-.293.707l-6.414 6.414a1 1 0 00-.293.707V17l-4 4v-6.586a1 1 0 00-.293-.707L3.293 7.293A1 1 0 013 6.586V4z"
                    />
                  </svg>
                  {selectedTagChips.length > 0 && (
                    <span className="text-[10px] font-semibold leading-none">{selectedTagChips.length}</span>
                  )}
                </button>
              )}
              {/* Always-visible new-chat affordance. Sits in the list toolbar
                  rather than the AI FEATURES sidebar section so starting a chat
                  never depends on that section being expanded or scrolled into
                  view. Starts a fresh conversation and docks the panel. */}
              {onNewChat && (
                <button
                  onClick={onNewChat}
                  title={isChatPanelOpen ? t('chat:panel.newChat') : t('chat:panel.open')}
                  aria-label={isChatPanelOpen ? t('chat:panel.newChat') : t('chat:panel.open')}
                  className="p-1.5 rounded text-gray-400 hover:text-gray-600 hover:bg-gray-100 transition-colors"
                >
                  <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      strokeWidth={2}
                      d="M8 12h.01M12 12h.01M16 12h.01M21 12c0 4.418-4.03 8-9 8a9.863 9.863 0 01-4.255-.949L3 20l1.395-3.72C3.512 15.042 3 13.574 3 12c0-4.418 4.03-8 9-8s9 3.582 9 8z"
                    />
                  </svg>
                </button>
              )}
              {onCollapse && (
                <button
                  onClick={onCollapse}
                  title={t('inbox:collapse')}
                  className="p-1.5 rounded text-gray-400 hover:text-gray-600 hover:bg-gray-100 transition-colors"
                >
                  <svg className="h-4 w-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={2}>
                    <path d="M10 3L5 8l5 5" strokeLinecap="round" strokeLinejoin="round" />
                  </svg>
                </button>
              )}
            </div>
          </div>
        )}

        {/* Category tabs — provider categories + user virtual categories at the same level. */}
        {showTabs && (
          <div
            role="tablist"
            aria-label={t('inbox:categoriesAria')}
            title={searchQuery ? t('inbox:searchAllCategories') : undefined}
            /* Wraps rather than scrolls. `overflow-x-auto` looked fine on a wide
               pane but clipped silently on a narrow one: macOS hides scrollbars,
               so with five or six categories the ones past the fold had no
               affordance at all and were simply unreachable. Wrapping costs a
               second row only when the pane is too narrow to fit one. */
            className="mt-3 -mx-4 px-4 flex flex-wrap items-stretch gap-1 border-b border-transparent"
          >
            {totalTabCount > 1 && (
              <CategoryTab
                isActive={activeTab.kind === 'all'}
                disabled={Boolean(searchQuery)}
                onClick={() => handleSelectTab({ kind: 'all' })}
                textColor="text-primary-600"
                activeColor="text-primary-600 border-primary-600"
                label={t('inbox:allCategories')}
                unreadCount={tabUnreadCounts?.all}
                icon={
                  <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
                    <path strokeLinecap="round" strokeLinejoin="round" d="M4 6h16M4 12h16M4 18h16" />
                  </svg>
                }
              />
            )}
            {visibleCategories.map(({ key, textColor, activeColor, icon }) => (
              <CategoryTab
                key={key}
                isActive={activeTab.kind === 'category' && activeTab.category === key}
                disabled={Boolean(searchQuery)}
                onClick={() => handleSelectTab({ kind: 'category', category: key })}
                textColor={textColor}
                activeColor={activeColor}
                label={t(`inbox:categoryFilter.${key}` as const)}
                unreadCount={tabUnreadCounts?.[`category:${key}`]}
                icon={icon}
              />
            ))}
            {displayedVirtualTabs.map((vc) => (
              <CategoryTab
                key={`virtual:${vc.id}`}
                isActive={activeTab.kind === 'virtual' && activeTab.id === vc.id}
                disabled={Boolean(searchQuery)}
                onClick={() => handleSelectTab({ kind: 'virtual', id: vc.id })}
                textColor={VIRTUAL_CATEGORY_TAB_TEXT[vc.color] ?? VIRTUAL_CATEGORY_TAB_TEXT.cyan}
                activeColor={VIRTUAL_CATEGORY_TAB_ACTIVE[vc.color] ?? VIRTUAL_CATEGORY_TAB_ACTIVE.cyan}
                label={virtualTabLabel(vc)}
                unreadCount={tabUnreadCounts?.[`virtual:${vc.id}`]}
                icon={
                  <span
                    className={`w-2 h-2 rounded-full ${VIRTUAL_CATEGORY_DOT[vc.color] ?? VIRTUAL_CATEGORY_DOT.cyan}`}
                  />
                }
              />
            ))}
            {showTagFilterControls && onManageVirtualCategories && (
              <button
                type="button"
                onClick={() => onManageVirtualCategories()}
                title={t('inbox:virtualCategories.manage')}
                aria-label={t('inbox:virtualCategories.manage')}
                data-testid="manage-virtual-categories-btn"
                className="flex items-center px-2 py-2 text-xs text-gray-400 hover:text-gray-700 hover:bg-gray-50 border-b-2 border-transparent -mb-px transition-colors"
              >
                <svg className="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" strokeWidth={2}>
                  <path strokeLinecap="round" strokeLinejoin="round" d="M12 4v16m8-8H4" />
                </svg>
              </button>
            )}
          </div>
        )}
      </div>
      {showTagBar && onToggleTagChip && onClearTagChips && (
        <InboxTagFilterBar
          suggestions={tagSuggestions}
          selectedChips={selectedTagChips}
          disabled={Boolean(searchQuery)}
          onToggleChip={onToggleTagChip}
          onClearChips={onClearTagChips}
          onSaveAsVirtualCategory={onManageVirtualCategories}
        />
      )}
      {scopedBannerAccounts.length > 0 && (
        <div
          data-testid="virtual-category-accounts-banner"
          className="px-4 py-1.5 border-b border-primary-200 bg-primary-50 text-xs text-primary-700 flex items-center gap-1.5 flex-wrap"
        >
          <svg
            className="w-3.5 h-3.5 flex-shrink-0"
            fill="none"
            stroke="currentColor"
            viewBox="0 0 24 24"
            strokeWidth={2}
            aria-hidden="true"
          >
            <path
              strokeLinecap="round"
              strokeLinejoin="round"
              d="M13 16h-1v-4h-1m1-4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z"
            />
          </svg>
          <span className="font-medium">{t('inbox:virtualCategories.appliesToAccounts')}</span>
          {scopedBannerAccounts.map((acc) => (
            <span
              key={acc.id}
              className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-white border border-primary-200 text-gray-800 font-medium"
            >
              <span className={`w-1.5 h-1.5 rounded-full flex-shrink-0 ${accountColorClass(allAccounts, acc.id)}`} />
              <span className="truncate max-w-[180px]">{acc.name || acc.email}</span>
            </span>
          ))}
        </div>
      )}
      {flaggedCount > 0 && !searchQuery && !activeFilter && (
        <label className="flex items-center gap-2 px-4 py-1.5 text-xs text-gray-500 border-b border-gray-100 cursor-pointer select-none">
          <input
            type="checkbox"
            className="rounded border-gray-300"
            checked={junkFlaggedAction === 'hide'}
            onChange={(e) => void setJunkFlaggedAction(e.target.checked ? 'hide' : 'dim')}
          />
          <span>{t('inbox:junk.hideFlagged')}</span>
        </label>
      )}
      {searchQuery && !isLoading && !listError && visibleEmails.length === 0 && (
        <ActiveSearchNotice query={searchQuery} onClear={clearSearchQuery} />
      )}
      <FolderCleanup />
      {fullWidth && visibleEmails.length > 0 && (
        <ListColumnHeader
          columns={listColumns}
          onColumnsChange={setListColumns}
          sort={listSort}
          onSort={(key) => {
            setListSort(nextListSort(listSort, key));
            // The list reloads from its first page in the new order: show it.
            if (scrollContainerRef.current) scrollContainerRef.current.scrollTop = 0;
          }}
          sortable={listSortable(listScope, Boolean(searchQuery))}
          inSentView={inSentView}
        />
      )}
      <VirtualEmailList
        emails={visibleEmails}
        selectedEmailId={selectedEmailId}
        focusEmailId={focusEmailId}
        cursorEmailId={cursorId}
        showCursor={fullWidth}
        scrollContainerRef={scrollContainerRef}
        isLoadingMore={isLoadingMore}
        hasMore={hasMore}
        isSyncing={isSyncing}
        pageFailed={pageFailed && emails.length > 0}
        onRetry={onRetry}
        onVisible={checkIfNeedMoreEmails}
        emptyStateMessage={emptyStateMessage}
        emptyStateAction={emptyStateAction}
        onSelectEmail={handleSelectEmail}
        onLoadMore={onLoadMore}
        onAddSenderFilter={onAddSenderFilter}
        onHideSenderFromFilters={onHideSenderFromFilters}
        onCreateAttachmentRule={onCreateAttachmentRule}
        onCreateClassificationRule={onCreateClassificationRule}
        onOpenInTab={onOpenInTab}
        onChatAboutThread={onChatAboutThread}
        compact={fullWidth}
        columns={listColumns}
        getAccountBadge={getAccountBadge}
        getOwnerEmail={getOwnerEmail}
        nameOf={nameOf}
        inSentView={inSentView}
      />
    </div>
  );
}

interface CategoryTabProps {
  isActive: boolean;
  /** Set while a search is active: the search spans every category. */
  disabled: boolean;
  onClick: () => void;
  /** Tailwind text color class applied even when the tab is inactive. */
  textColor: string;
  /** Tailwind classes applied to text + border-bottom when active. */
  activeColor: string;
  label: string;
  unreadCount?: number;
  icon: ReactNode;
}

function CategoryTab({
  isActive,
  disabled,
  onClick,
  textColor,
  activeColor,
  label,
  unreadCount,
  icon,
}: CategoryTabProps) {
  const unreadBadge = formatUnreadBadge(unreadCount);
  return (
    <button
      role="tab"
      aria-selected={isActive}
      disabled={disabled}
      onClick={onClick}
      className={`group relative flex items-center gap-1.5 px-3 py-2 text-xs border-b-2 -mb-px transition-colors whitespace-nowrap disabled:cursor-default ${
        isActive
          ? `${activeColor} font-semibold bg-white`
          : disabled
            ? 'font-medium text-gray-400 border-transparent'
            : `${textColor} font-medium opacity-80 border-transparent hover:opacity-100 hover:bg-gray-50`
      }`}
    >
      <span>{icon}</span>
      <span>{label}</span>
      {unreadBadge && (
        <span
          data-testid="category-tab-unread-badge"
          className={`inline-flex items-center justify-center min-w-[1.125rem] h-4 px-1 rounded-full text-[10px] font-semibold tabular-nums ${
            isActive ? 'bg-primary-100 text-primary-700' : 'bg-gray-100 text-gray-600'
          }`}
        >
          {unreadBadge}
        </span>
      )}
    </button>
  );
}
