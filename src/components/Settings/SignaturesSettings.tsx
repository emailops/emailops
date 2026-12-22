import type { TFunction } from 'i18next';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { EmailHtmlFrame } from '@/components/shared/EmailHtmlFrame';
import { RichTextEditor } from '@/components/shared/RichTextEditor';
import { Select } from '@/components/shared/Select';
import * as api from '@/lib/api';
import { normalizeComposeHtml } from '@/lib/composeEditorExtensions';
import { planEmailScheme } from '@/lib/emailScheme';
import { errorText } from '@/lib/errors';
import {
  browserSignatureImageDeps,
  prepareSignatureImage,
  SIGNATURE_IMAGE_TYPES,
  signatureImageHtml,
  signatureInlineImageHtml,
} from '@/lib/signatureImage';
import {
  detectComposerNormalization,
  honorHeightOnlyPreviewImages,
  insertAtRange,
  MAX_SIGNATURE_BYTES,
  neutralizeRemotePreviewImages,
  shouldResetRemotePreview,
  utf8ByteLength,
} from '@/lib/signaturePreview';
import { useLogStore } from '@/stores/logStore';
import { useSignatureStore } from '@/stores/signatureStore';
import { useThemeStore } from '@/stores/themeStore';
import type { Account, AccountSignature, SignatureImageIssue, SignatureInput, SignatureInspection } from '@/types';
import { SentFooterSetting } from './SentFooterSetting';

type EditorMode = 'visual' | 'html';
type Status = { kind: 'idle' } | { kind: 'busy'; label: string } | { kind: 'notice'; text: string };

interface InspectionEntry {
  sourceHtml: string;
  result: SignatureInspection;
}

interface UnsavedSignatureDraft {
  input: SignatureInput;
  mode: EditorMode;
}

const INSPECT_DEBOUNCE_MS = 250;

function inputOf(signature: AccountSignature): SignatureInput {
  return { html: signature.html, useForNew: signature.useForNew, useForReplies: signature.useForReplies };
}

function sameSignatureInput(a: SignatureInput, b: SignatureInput): boolean {
  return a.html === b.html && a.useForNew === b.useForNew && a.useForReplies === b.useForReplies;
}

function oversizedInspection(byteLength: number): SignatureInspection {
  return {
    sanitizedHtml: '',
    byteLength,
    maxBytes: MAX_SIGNATURE_BYTES,
    oversized: true,
    emptiedBySanitizer: false,
    strippedTags: [],
    strippedAttributes: [],
    strippedStyles: [],
    strippedUrls: [],
    unresolvedCidImages: false,
    remoteImageUrls: [],
    imageIssue: null,
  };
}

function formatImageIssue(issue: SignatureImageIssue, t: TFunction<['settings']>): string {
  switch (issue.code) {
    case 'unsupportedType':
      return t('settings:signatures.imageErrors.unsupportedMime', { mime: issue.mime });
    case 'badEncoding':
      return t('settings:signatures.imageErrors.badEncoding');
    case 'tooLarge':
      return t('settings:signatures.imageErrors.tooLargeBytes', {
        kb: Math.ceil(issue.bytes / 1024),
        maxKb: Math.round(issue.maxBytes / 1024),
      });
    case 'tooWide':
      return t('settings:signatures.imageErrors.tooWide', {
        width: issue.width,
        maxWidth: issue.maxWidth,
      });
    case 'unreadable':
      return t('settings:signatures.imageErrors.unreadable');
  }
}

function hasSanitizerRemovals(inspection: SignatureInspection): boolean {
  return (
    inspection.strippedTags.length > 0 ||
    inspection.strippedAttributes.length > 0 ||
    inspection.strippedStyles.length > 0 ||
    inspection.strippedUrls.length > 0
  );
}

/**
 * Settings → Signatures: one signature per account, edited either visually
 * (with the shared compose editor) or as raw HTML with a live sandboxed
 * preview and pre-save sanitizer diagnostics.
 */
export function SignaturesSettings({ accounts }: { accounts: Account[] }) {
  const { t } = useTranslation(['settings']);
  const appScheme = useThemeStore((s) => s.scheme);
  const addLog = useLogStore((s) => s.addLog);
  const load = useSignatureStore((s) => s.load);
  const save = useSignatureStore((s) => s.save);
  const [accountId, setAccountId] = useState(accounts[0]?.id ?? '');
  const [savedInput, setSavedInput] = useState<SignatureInput | null>(null);
  const [draft, setDraft] = useState<SignatureInput | null>(null);
  const [visualSeedHtml, setVisualSeedHtml] = useState('');
  const [mode, setMode] = useState<EditorMode>('visual');
  const [switchingMode, setSwitchingMode] = useState(false);
  const [addingImage, setAddingImage] = useState(false);
  const [status, setStatus] = useState<Status>({ kind: 'idle' });
  const [error, setError] = useState<string | null>(null);
  const [inspectionEntry, setInspectionEntry] = useState<InspectionEntry | null>(null);
  const [unsavedDrafts, setUnsavedDrafts] = useState<Record<string, UnsavedSignatureDraft>>({});
  const [allowRemotePreview, setAllowRemotePreview] = useState(false);
  const [approvedRemoteUrls, setApprovedRemoteUrls] = useState<string[]>([]);
  const imageInputRef = useRef<HTMLInputElement>(null);
  const htmlTextareaRef = useRef<HTMLTextAreaElement>(null);
  const accountIdRef = useRef(accountId);
  accountIdRef.current = accountId;
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const draftHtmlRef = useRef(draft?.html ?? '');
  draftHtmlRef.current = draft?.html ?? '';
  const unsavedDraftsRef = useRef(unsavedDrafts);
  unsavedDraftsRef.current = unsavedDrafts;
  const inspectSeqRef = useRef(0);
  const immediateInspectRef = useRef(true);

  const account = accounts.find((a) => a.id === accountId);

  const resetRemoteConsent = useCallback(() => {
    setAllowRemotePreview(false);
    setApprovedRemoteUrls([]);
  }, []);

  const runInspection = useCallback(
    async (html: string, forAccountId: string): Promise<SignatureInspection | null> => {
      const seq = ++inspectSeqRef.current;
      const bytes = utf8ByteLength(html);
      if (bytes > MAX_SIGNATURE_BYTES) {
        const result = oversizedInspection(bytes);
        if (seq === inspectSeqRef.current && accountIdRef.current === forAccountId) {
          setInspectionEntry({ sourceHtml: html, result });
          resetRemoteConsent();
        }
        return result;
      }
      try {
        const result = await api.inspectSignatureHtml(html);
        if (seq !== inspectSeqRef.current || accountIdRef.current !== forAccountId) return null;
        setInspectionEntry({ sourceHtml: html, result });
        setApprovedRemoteUrls((prevApproved) => {
          if (shouldResetRemotePreview(prevApproved, result.remoteImageUrls)) {
            setAllowRemotePreview(false);
            return [];
          }
          return prevApproved;
        });
        return result;
      } catch (err) {
        if (seq !== inspectSeqRef.current || accountIdRef.current !== forAccountId) return null;
        setInspectionEntry(null);
        addLog('error', 'account', `Could not inspect signature HTML: ${errorText(err)}`);
        return null;
      }
    },
    [addLog, resetRemoteConsent],
  );

  useEffect(() => {
    if (!accountId) return;
    let stale = false;
    inspectSeqRef.current += 1;
    immediateInspectRef.current = true;
    setDraft(null);
    setSavedInput(null);
    setVisualSeedHtml('');
    setInspectionEntry(null);
    setError(null);
    setStatus({ kind: 'idle' });
    resetRemoteConsent();
    void load(accountId).then((signature) => {
      if (stale) return;
      if (!signature) {
        setError(t('settings:signatures.loadFailed'));
        return;
      }
      const next = inputOf(signature);
      setSavedInput(next);
      const pending = unsavedDraftsRef.current[accountId];
      if (pending && !sameSignatureInput(pending.input, next)) {
        setDraft(pending.input);
        setVisualSeedHtml(pending.input.html);
        setMode(pending.mode);
      } else {
        if (pending) {
          setUnsavedDrafts((prev) => {
            if (!(accountId in prev)) return prev;
            const copy = { ...prev };
            delete copy[accountId];
            unsavedDraftsRef.current = copy;
            return copy;
          });
        }
        setDraft(next);
        setVisualSeedHtml(next.html);
      }
    });
    return () => {
      stale = true;
    };
  }, [accountId, load, resetRemoteConsent, t]);

  const draftHtml = draft?.html ?? null;
  useEffect(() => {
    if (draftHtml === null || !accountId) return;
    if (inspectionEntry?.sourceHtml === draftHtml) return;
    const immediate = immediateInspectRef.current;
    immediateInspectRef.current = false;
    if (immediate) {
      void runInspection(draftHtml, accountId);
      return;
    }
    const timer = window.setTimeout(() => {
      void runInspection(draftHtml, accountId);
    }, INSPECT_DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [accountId, draftHtml, inspectionEntry?.sourceHtml, runInspection]);

  const currentInspection =
    draft !== null && inspectionEntry?.sourceHtml === draft.html ? inspectionEntry.result : null;
  const remoteImageUrls = currentInspection?.remoteImageUrls ?? [];
  // Synchronous derivation prevents any 1-frame leak if a newly pasted URL has not been approved.
  const effectiveAllowRemotePreview =
    allowRemotePreview && remoteImageUrls.length > 0 && !shouldResetRemotePreview(approvedRemoteUrls, remoteImageUrls);

  const normalizedPreviewHtml = useMemo(
    () => (currentInspection ? normalizeComposeHtml(currentInspection.sanitizedHtml) : ''),
    [currentInspection],
  );

  const composerModified = useMemo(
    () =>
      currentInspection ? detectComposerNormalization(currentInspection.sanitizedHtml, normalizedPreviewHtml) : false,
    [currentInspection, normalizedPreviewHtml],
  );

  const visualSignatureScheme: 'light' | 'dark' | 'dark-invert' = useMemo(() => {
    if (appScheme === 'light') return 'light';
    if (!/style\s*=|bgcolor\s*=|<table\b|<font\b/i.test(visualSeedHtml)) return 'dark';
    return planEmailScheme(visualSeedHtml, 'dark').invert ? 'dark-invert' : 'dark';
  }, [appScheme, visualSeedHtml]);

  const frameHtml = useMemo(() => {
    const sized = honorHeightOnlyPreviewImages(normalizedPreviewHtml);
    return effectiveAllowRemotePreview ? sized : neutralizeRemotePreviewImages(sized);
  }, [effectiveAllowRemotePreview, normalizedPreviewHtml]);

  if (accounts.length === 0) {
    return (
      <div className="flex-1 overflow-y-auto px-6 py-5">
        <p className="text-sm text-gray-500">{t('settings:signatures.noAccounts')}</p>
      </div>
    );
  }

  const dirty = draft !== null && savedInput !== null && !sameSignatureInput(draft, savedInput);
  const busy = status.kind === 'busy' || switchingMode || addingImage;

  const clearUnsavedDraft = (forAccountId: string) => {
    setUnsavedDrafts((prev) => {
      if (!(forAccountId in prev)) return prev;
      const copy = { ...prev };
      delete copy[forAccountId];
      unsavedDraftsRef.current = copy;
      return copy;
    });
  };

  const handleAccountChange = (nextAccountId: string) => {
    if (nextAccountId === accountId || busy) return;
    if (draft && savedInput && !sameSignatureInput(draft, savedInput)) {
      const updated = { ...unsavedDraftsRef.current, [accountId]: { input: draft, mode } };
      unsavedDraftsRef.current = updated;
      setUnsavedDrafts(updated);
    } else if (accountId in unsavedDraftsRef.current) {
      clearUnsavedDraft(accountId);
    }
    const pendingNext = unsavedDraftsRef.current[nextAccountId];
    if (pendingNext) {
      setMode(pendingNext.mode);
    }
    setAccountId(nextAccountId);
  };

  const otherUnsavedAccounts = accounts.filter((a) => a.id !== accountId && Boolean(unsavedDrafts[a.id]));

  const blockingInspectionError = currentInspection?.oversized
    ? t('settings:signatures.warnings.oversized', {
        kb: Math.ceil(currentInspection.byteLength / 1024),
        maxKb: Math.round(currentInspection.maxBytes / 1024),
      })
    : currentInspection?.imageIssue
      ? formatImageIssue(currentInspection.imageIssue, t)
      : null;

  const update = (patch: Partial<SignatureInput>, options?: { immediateInspect?: boolean }) => {
    if (options?.immediateInspect) immediateInspectRef.current = true;
    setDraft((current) => (current ? { ...current, ...patch } : current));
    setStatus({ kind: 'idle' });
  };

  const handleModeSwitch = async (nextMode: EditorMode) => {
    if (nextMode === mode || !draft || busy) return;
    setError(null);
    if (nextMode === 'html') {
      setMode('html');
      return;
    }
    // Switching HTML -> Visual: never feed unsanitized HTML into the live Visual DOM.
    const bytes = utf8ByteLength(draft.html);
    if (bytes > MAX_SIGNATURE_BYTES) {
      setError(
        t('settings:signatures.warnings.oversized', {
          kb: Math.ceil(bytes / 1024),
          maxKb: Math.round(MAX_SIGNATURE_BYTES / 1024),
        }),
      );
      return;
    }
    const targetAccount = accountId;
    const sourceAtStart = draft.html;
    let inspected: SignatureInspection | null;
    if (inspectionEntry?.sourceHtml === sourceAtStart) {
      inspected = inspectionEntry.result;
    } else {
      setSwitchingMode(true);
      try {
        inspected = await runInspection(sourceAtStart, targetAccount);
      } finally {
        setSwitchingMode(false);
      }
    }
    if (accountIdRef.current !== targetAccount || draftHtmlRef.current !== sourceAtStart) return;
    if (!inspected) {
      setError(t('settings:signatures.inspectFailed'));
      return;
    }
    if (inspected.oversized) {
      setError(
        t('settings:signatures.warnings.oversized', {
          kb: Math.ceil(inspected.byteLength / 1024),
          maxKb: Math.round(inspected.maxBytes / 1024),
        }),
      );
      return;
    }
    // Sync draft.html alongside visualSeedHtml so subsequent Visual actions
    // (such as "Add image") never re-introduce unsanitized HTML into the DOM.
    const sanitized = inspected.sanitizedHtml;
    setDraft((current) => (current ? { ...current, html: sanitized } : current));
    setVisualSeedHtml(sanitized);
    setMode('visual');
  };

  const handleSave = async () => {
    if (!draft || blockingInspectionError) return;
    const targetAccount = accountId;
    const hadCleanup =
      currentInspection !== null && (hasSanitizerRemovals(currentInspection) || currentInspection.emptiedBySanitizer);
    setError(null);
    setStatus({ kind: 'busy', label: t('settings:signatures.saving') });
    try {
      const stored = await save(targetAccount, draft);
      clearUnsavedDraft(targetAccount);
      if (accountIdRef.current !== targetAccount) return;
      const next = inputOf(stored);
      immediateInspectRef.current = true;
      setSavedInput(next);
      setDraft(next);
      setVisualSeedHtml(next.html);
      setStatus({
        kind: 'notice',
        text: hadCleanup ? t('settings:signatures.savedCleaned') : t('settings:signatures.saved'),
      });
    } catch (err) {
      if (accountIdRef.current !== targetAccount) return;
      setStatus({ kind: 'idle' });
      setError(errorText(err));
      addLog('error', 'account', `Could not save the signature: ${errorText(err)}`);
    }
  };

  /** "Add image": validate, downscale and insert the picked image. */
  const handleImageFile = async (file: File | undefined) => {
    if (!file || !draft || addingImage) return;
    const targetAccount = accountId;
    const activeMode = mode;
    const textarea = htmlTextareaRef.current;
    const selStart = textarea ? textarea.selectionStart : draft.html.length;
    const selEnd = textarea ? textarea.selectionEnd : draft.html.length;
    setError(null);
    setAddingImage(true);
    let prepared: Awaited<ReturnType<typeof prepareSignatureImage>>;
    try {
      prepared = await prepareSignatureImage(file, browserSignatureImageDeps);
    } finally {
      setAddingImage(false);
    }
    if (accountIdRef.current !== targetAccount || modeRef.current !== activeMode) return;
    if (!prepared.ok) {
      const message = t(`settings:signatures.imageErrors.${prepared.code}` as const);
      setError(message);
      addLog('error', 'account', `Signature image ${file.name} refused (${prepared.code}): ${message}`);
      return;
    }
    const dims = { width: prepared.width, height: prepared.height };
    if (activeMode === 'html') {
      const snippet = signatureInlineImageHtml(prepared.dataUrl, file.name, dims);
      let nextCaret = selStart + snippet.length;
      immediateInspectRef.current = true;
      setDraft((current) => {
        if (!current) return current;
        const { next, caret } = insertAtRange(current.html, selStart, selEnd, snippet);
        nextCaret = caret;
        return { ...current, html: next };
      });
      requestAnimationFrame(() => {
        const el = htmlTextareaRef.current;
        if (el) {
          el.focus();
          el.setSelectionRange(nextCaret, nextCaret);
        }
      });
    } else {
      const appended = signatureImageHtml(prepared.dataUrl, file.name, dims);
      immediateInspectRef.current = true;
      setDraft((current) => {
        if (!current) return current;
        const nextHtml = current.html + appended;
        setVisualSeedHtml(nextHtml);
        return { ...current, html: nextHtml };
      });
    }
    setStatus({ kind: 'notice', text: t('settings:signatures.imageAdded') });
    addLog('info', 'account', `Signature image ${file.name} added to the editor`);
  };

  const handleImport = async () => {
    const targetAccount = accountId;
    setError(null);
    setStatus({ kind: 'busy', label: t('settings:signatures.importing') });
    addLog('info', 'account', 'Importing the Gmail signature…');
    try {
      const html = await api.importProviderSignature(targetAccount);
      if (accountIdRef.current !== targetAccount) return;
      if (html) {
        update({ html }, { immediateInspect: true });
        setVisualSeedHtml(html);
        resetRemoteConsent();
        setStatus({ kind: 'notice', text: t('settings:signatures.imported') });
        addLog('success', 'account', 'Gmail signature imported into the editor');
      } else {
        setStatus({ kind: 'notice', text: t('settings:signatures.importNone') });
      }
    } catch (err) {
      if (accountIdRef.current !== targetAccount) return;
      setStatus({ kind: 'idle' });
      setError(errorText(err));
      addLog('error', 'account', `Could not import the Gmail signature: ${errorText(err)}`);
    }
  };

  const handleDiscard = () => {
    if (!savedInput) return;
    clearUnsavedDraft(accountId);
    immediateInspectRef.current = true;
    setDraft(savedInput);
    setVisualSeedHtml(savedInput.html);
    setError(null);
    resetRemoteConsent();
    setStatus({ kind: 'idle' });
  };

  const handleToggleRemotePreview = () => {
    if (effectiveAllowRemotePreview) {
      resetRemoteConsent();
      return;
    }
    setApprovedRemoteUrls([...remoteImageUrls]);
    setAllowRemotePreview(true);
    addLog('info', 'account', `Loaded ${remoteImageUrls.length} remote image(s) in signature preview`);
  };

  const showSanitizerNotice =
    currentInspection !== null &&
    !blockingInspectionError &&
    (currentInspection.emptiedBySanitizer ||
      currentInspection.unresolvedCidImages ||
      hasSanitizerRemovals(currentInspection) ||
      composerModified);

  return (
    <div className="flex-1 overflow-y-auto px-6 py-5 space-y-4" data-testid="signatures-settings">
      <section>
        <h3 className="text-sm font-semibold text-gray-700 mb-1">{t('settings:signatures.title')}</h3>
        <p className="text-xs text-gray-500">{t('settings:signatures.help')}</p>
      </section>

      {error && (
        <div
          role="alert"
          className="rounded border border-red-200 bg-red-50 px-3 py-2 text-xs text-red-700"
          data-testid="signature-error-banner"
        >
          {error}
        </div>
      )}

      {accounts.length > 1 && (
        <div className="space-y-2">
          <Select
            ariaLabel={t('settings:signatures.account')}
            testId="signature-account-select"
            value={accountId}
            options={accounts.map((a) => {
              const hasUnsaved = a.id === accountId ? dirty : Boolean(unsavedDrafts[a.id]);
              return {
                value: a.id,
                label: hasUnsaved ? t('settings:signatures.accountUnsavedOption', { email: a.email }) : a.email,
              };
            })}
            onChange={handleAccountChange}
            disabled={busy}
            size="sm"
          />
          {otherUnsavedAccounts.length > 0 && (
            <div
              className="flex flex-wrap items-center gap-1.5 rounded border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-800"
              data-testid="signature-other-unsaved"
            >
              <span>{t('settings:signatures.unsavedOtherAccounts')}</span>
              {otherUnsavedAccounts.map((other) => (
                <button
                  key={other.id}
                  type="button"
                  onClick={() => handleAccountChange(other.id)}
                  disabled={busy}
                  className="underline font-medium hover:text-amber-950 disabled:opacity-50"
                >
                  {other.email}
                </button>
              ))}
            </div>
          )}
        </div>
      )}

      {draft && (
        <>
          <div className="flex items-center justify-between gap-2">
            <div
              role="tablist"
              aria-label={t('settings:signatures.modeLabel')}
              className="inline-flex rounded border border-gray-300 bg-gray-50 p-0.5"
            >
              <button
                type="button"
                role="tab"
                aria-selected={mode === 'visual'}
                data-testid="signature-mode-visual"
                onClick={() => void handleModeSwitch('visual')}
                disabled={busy}
                className={`px-2.5 py-1 text-xs font-medium rounded transition-colors ${
                  mode === 'visual' ? 'bg-white text-gray-900 shadow-xs' : 'text-gray-600 hover:text-gray-900'
                }`}
              >
                {t('settings:signatures.modeVisual')}
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={mode === 'html'}
                data-testid="signature-mode-html"
                onClick={() => void handleModeSwitch('html')}
                disabled={busy}
                className={`px-2.5 py-1 text-xs font-medium rounded transition-colors ${
                  mode === 'html' ? 'bg-white text-gray-900 shadow-xs' : 'text-gray-600 hover:text-gray-900'
                }`}
              >
                {t('settings:signatures.modeHtml')}
              </button>
            </div>
          </div>

          {mode === 'visual' ? (
            <div
              className="bg-white rounded border border-gray-300 text-gray-900 overflow-hidden"
              data-signature-scheme={visualSignatureScheme}
              data-testid="signature-visual-container"
            >
              <RichTextEditor
                key={accountId}
                value={visualSeedHtml}
                onChange={(html) => {
                  setVisualSeedHtml(html);
                  update({ html });
                }}
                placeholder={t('settings:signatures.editorPlaceholder')}
                contentClassName="signature-visual-editor"
                disabled={busy}
              />
            </div>
          ) : (
            <div className="space-y-3">
              <div>
                <textarea
                  ref={htmlTextareaRef}
                  data-testid="signature-html-source"
                  aria-label={t('settings:signatures.htmlSourceLabel')}
                  value={draft.html}
                  onChange={(e) => update({ html: e.target.value })}
                  placeholder={t('settings:signatures.htmlSourcePlaceholder')}
                  disabled={busy}
                  rows={10}
                  spellCheck={false}
                  autoCorrect="off"
                  autoCapitalize="off"
                  className="w-full rounded border border-gray-300 bg-white px-3 py-2 font-mono text-xs text-gray-900 focus:border-primary-500 focus:outline-none focus:ring-2 focus:ring-primary-100 disabled:opacity-50"
                />
                <p className="mt-1 text-xs text-gray-500">{t('settings:signatures.htmlHelp')}</p>
              </div>

              <div className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-xs font-medium text-gray-700">{t('settings:signatures.previewTitle')}</span>
                  {remoteImageUrls.length > 0 && (
                    <button
                      type="button"
                      data-testid="signature-toggle-remote-preview"
                      onClick={handleToggleRemotePreview}
                      className="px-2 py-1 text-xs text-gray-700 border border-gray-300 rounded hover:bg-gray-100"
                    >
                      {effectiveAllowRemotePreview
                        ? t('settings:signatures.hideRemotePreview')
                        : t('settings:signatures.loadRemotePreview')}
                    </button>
                  )}
                </div>

                {remoteImageUrls.length > 0 && (
                  <p className="rounded border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-800">
                    {t('settings:signatures.remoteImagesNotice', { count: remoteImageUrls.length })}
                  </p>
                )}

                <div
                  className="rounded border border-gray-200 bg-white p-3 max-h-72 overflow-y-auto"
                  data-signature-scheme={appScheme === 'light' ? 'light' : 'dark'}
                >
                  {frameHtml.trim() ? (
                    <EmailHtmlFrame
                      html={frameHtml}
                      allowRemoteContent={effectiveAllowRemotePreview}
                      title={t('settings:signatures.previewFrameTitle')}
                    />
                  ) : (
                    <p className="text-xs text-gray-500">{t('settings:signatures.previewEmpty')}</p>
                  )}
                </div>
              </div>
            </div>
          )}

          <p className="text-xs text-gray-500">{t('settings:signatures.imagesHelp')}</p>

          {blockingInspectionError && (
            <div
              role="alert"
              className="rounded border border-red-200 bg-red-50 px-3 py-2 text-xs text-red-700"
              data-testid="signature-blocking-feedback"
            >
              {blockingInspectionError}
            </div>
          )}

          {showSanitizerNotice && currentInspection && (
            <div
              className="rounded border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-800 space-y-1"
              data-testid="signature-warnings"
            >
              {currentInspection.emptiedBySanitizer && <p>{t('settings:signatures.warnings.emptiedBySanitizer')}</p>}
              {hasSanitizerRemovals(currentInspection) && (
                <div>
                  <p>{t('settings:signatures.warnings.strippedSummary')}</p>
                  <details className="mt-1">
                    <summary className="cursor-pointer font-medium">
                      {t('settings:signatures.warnings.strippedDetails')}
                    </summary>
                    <ul className="mt-1 list-disc pl-4 space-y-0.5">
                      {currentInspection.strippedTags.length > 0 && (
                        <li>
                          {t('settings:signatures.warnings.strippedTags', {
                            items: currentInspection.strippedTags.join(', '),
                          })}
                        </li>
                      )}
                      {currentInspection.strippedAttributes.length > 0 && (
                        <li>
                          {t('settings:signatures.warnings.strippedAttributes', {
                            items: currentInspection.strippedAttributes.join(', '),
                          })}
                        </li>
                      )}
                      {currentInspection.strippedStyles.length > 0 && (
                        <li>
                          {t('settings:signatures.warnings.strippedStyles', {
                            items: currentInspection.strippedStyles.join(', '),
                          })}
                        </li>
                      )}
                      {currentInspection.strippedUrls.length > 0 && (
                        <li>
                          {t('settings:signatures.warnings.strippedUrls', {
                            items: currentInspection.strippedUrls.join(', '),
                          })}
                        </li>
                      )}
                    </ul>
                  </details>
                </div>
              )}
              {currentInspection.unresolvedCidImages && <p>{t('settings:signatures.warnings.unresolvedCidImages')}</p>}
              {composerModified && <p>{t('settings:signatures.warnings.composerNormalized')}</p>}
            </div>
          )}

          <div className="space-y-2">
            <label className="flex items-center gap-2 text-sm text-gray-700">
              <input
                type="checkbox"
                checked={draft.useForNew}
                onChange={(e) => update({ useForNew: e.target.checked })}
                disabled={busy}
              />
              {t('settings:signatures.useForNew')}
            </label>
            <label className="flex items-center gap-2 text-sm text-gray-700">
              <input
                type="checkbox"
                checked={draft.useForReplies}
                onChange={(e) => update({ useForReplies: e.target.checked })}
                disabled={busy}
              />
              {t('settings:signatures.useForReplies')}
            </label>
            <p className="text-xs text-gray-500">{t('settings:signatures.placementHelp')}</p>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={() => void handleSave()}
              disabled={busy || !dirty || blockingInspectionError !== null}
              className="px-3 py-1.5 text-sm bg-primary-600 text-white rounded hover:bg-primary-500 disabled:opacity-50"
            >
              {t('settings:signatures.save')}
            </button>
            {dirty && (
              <button
                type="button"
                onClick={handleDiscard}
                disabled={busy}
                className="px-3 py-1.5 text-sm text-gray-700 hover:text-gray-900 hover:bg-gray-100 rounded"
              >
                {t('settings:signatures.discard')}
              </button>
            )}
            <button
              type="button"
              data-testid="signature-add-image"
              onClick={() => imageInputRef.current?.click()}
              disabled={busy}
              title={t('settings:signatures.addImageHint')}
              className="px-3 py-1.5 text-sm text-gray-700 border border-gray-300 hover:text-gray-900 hover:bg-gray-100 rounded"
            >
              {t('settings:signatures.addImage')}
            </button>
            <input
              ref={imageInputRef}
              type="file"
              data-testid="signature-image-input"
              accept={SIGNATURE_IMAGE_TYPES.join(',')}
              className="hidden"
              onChange={(e) => {
                const file = e.target.files?.[0];
                // Picking the same file again must fire `change` again.
                e.target.value = '';
                void handleImageFile(file);
              }}
            />
            {account?.provider === 'gmail' && (
              <button
                type="button"
                onClick={() => void handleImport()}
                disabled={busy}
                className="px-3 py-1.5 text-sm text-gray-700 border border-gray-300 hover:text-gray-900 hover:bg-gray-100 rounded"
              >
                {t('settings:signatures.importGmail')}
              </button>
            )}
            {status.kind === 'busy' && <span className="text-xs text-gray-500">{status.label}</span>}
            {status.kind === 'notice' && <span className="text-xs text-green-600">{status.text}</span>}
          </div>
        </>
      )}
      <SentFooterSetting />
    </div>
  );
}
