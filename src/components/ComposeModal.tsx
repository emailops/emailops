import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { InlineError } from '@/components/common/InlineError';
import { Modal } from '@/components/common/Modal';
import { AiInstructionBar } from '@/components/EmailView/AiInstructionBar';
import { AttachMenu } from '@/components/shared/AttachMenu';
import { RichTextEditor } from '@/components/shared/RichTextEditor';
import { Select } from '@/components/shared/Select';
import { SendSplitButton } from '@/components/shared/SendSplitButton';
import { TranslateComposeControl } from '@/components/shared/TranslateComposeControl';
import { useComposerSendKey } from '@/hooks/useComposerSendKey';
import { useComposerSignature } from '@/hooks/useComposerSignature';
import { useDraftFiles } from '@/hooks/useDraftFiles';
import { useFileDrop } from '@/hooks/useFileDrop';
import { useSenderOptions } from '@/hooks/useSenderOptions';
import type {
  DraftAttachmentInput,
  DraftFailedEvent,
  DraftGeneratedEvent,
  EmailAttachment,
  OutgoingMessage,
  RecipientSuggestion,
} from '@/lib/api';
import * as api from '@/lib/api';
import { delayLock, useBeforeLock } from '@/lib/beforeLock';
import {
  type ComposeDraftState,
  canSend,
  createDebouncedDraftSaver,
  createDraftAutosaver,
  type DebouncedDraftSaver,
  type DraftAutosaver,
  shouldAutosaveDraft,
} from '@/lib/composeDraft';
import { plainTextToHtml, prepareOutgoingHtml } from '@/lib/composeHtml';
import { extractEmail, mergePendingRecipient } from '@/lib/composeRecipients';
import {
  AI_DRAFT_TIMEOUT_MS,
  createDraftRequestTracker,
  type DraftOutcome,
  draftHasLinksOrImages,
} from '@/lib/draftRequest';
import { eoDocAttachment } from '@/lib/eoDocAttachment';
import { errorText } from '@/lib/errors';
import { replaceBodyKeepingSignature, withoutSignature } from '@/lib/signature';
import { useLogStore } from '@/stores/logStore';
import { useOutboxStore } from '@/stores/outboxStore';
import { useOverlay } from '@/stores/overlayStore';
import type { Account } from '@/types';

export interface ComposeMaximizeState {
  accountId: string;
  /** Includes a valid address still sitting in the input box. */
  toAddresses: string[];
  ccAddresses: string[];
  bccAddresses: string[];
  subject: string;
  /** Rich-text HTML body so the maximized tab can keep formatting + inline images. */
  bodyHtml: string;
  /** Draft row this composer auto-saved, so the tab upserts it instead of
   *  creating a second draft. Undefined when nothing was saved yet. */
  draftId?: string;
  /** EO Docs attached in the modal, carried into the tab. */
  attachments: EmailAttachment[];
  /** Files attached in the modal, already stored for the draft. */
  draftFiles: DraftAttachmentInput[];
}

interface ComposeModalProps {
  accounts: Account[];
  defaultAccountId: string;
  /** Pre-fill the To field. Used by the Contacts view's "Compose" action. */
  defaultToRecipients?: string[];
  onClose: () => void;
  onMaximize?: (state: ComposeMaximizeState) => void;
}

type RecipientField = 'to' | 'cc' | 'bcc';

function getDomain(email: string): string {
  return extractEmail(email).split('@')[1]?.toLowerCase() || '';
}

function detectUnusualRecipients(recipients: string[], selfEmails: string[]): string[] {
  const nonSelf = recipients.filter((r) => !selfEmails.includes(r.toLowerCase()));
  if (nonSelf.length < 2) return [];
  const domains = nonSelf.map(getDomain);
  const domainCounts: Record<string, number> = {};
  for (const d of domains) domainCounts[d] = (domainCounts[d] || 0) + 1;
  const maxCount = Math.max(...Object.values(domainCounts));
  const majorityDomains = new Set(
    Object.entries(domainCounts)
      .filter(([, c]) => c === maxCount)
      .map(([d]) => d),
  );
  return nonSelf.filter((r) => !majorityDomains.has(getDomain(r)));
}

export function ComposeModal({
  accounts,
  defaultAccountId,
  defaultToRecipients,
  onClose,
  onMaximize,
}: ComposeModalProps) {
  const isTopOverlay = useOverlay();
  const { t } = useTranslation(['compose', 'common']);
  const addLog = useLogStore((s) => s.addLog);
  const selfEmails = accounts.map((a) => a.email.toLowerCase());
  const [fromAccountId, setFromAccountId] = useState(defaultAccountId);
  const senderOptions = useSenderOptions(accounts);
  const [subject, setSubject] = useState('');
  // Rich-text HTML body. Empty string → editor shows empty state.
  const [bodyHtml, setBodyHtml] = useState('');
  // The From account's signature: inserted on open, swapped when it changes.
  useComposerSignature({ accountId: fromAccountId, kind: 'new', insertOnOpen: true, setBodyHtml });
  const [isSending, setIsSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [sent, setSent] = useState(false);
  const [toRecipients, setToRecipients] = useState<string[]>(() =>
    (defaultToRecipients ?? []).map((r) => r.trim().toLowerCase()).filter(Boolean),
  );
  const [ccRecipients, setCcRecipients] = useState<string[]>([]);
  const [showCc, setShowCc] = useState(false);
  const [bccRecipients, setBccRecipients] = useState<string[]>([]);
  const [showBcc, setShowBcc] = useState(false);
  // Files held only here: EO Docs, which are shared rather than attached.
  const [attachments, setAttachments] = useState<EmailAttachment[]>([]);
  // Files are stored for the draft as they are attached, so it keeps them.
  const draftFiles = useDraftFiles(fromAccountId);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const [toInput, setToInput] = useState('');
  const [ccInput, setCcInput] = useState('');
  const [bccInput, setBccInput] = useState('');
  const [suggestions, setSuggestions] = useState<RecipientSuggestion[]>([]);
  const [activeField, setActiveField] = useState<RecipientField | null>(null);
  const [selectedIdx, setSelectedIdx] = useState(0);
  const suggestionsRef = useRef(0);
  // Serializes debounced auto-saves so this composer upserts one draft row
  // instead of piling up rows (it tracks the id across saves and injects the
  // freshest one at execution time — see createDraftAutosaver).
  const autosaverRef = useRef<DraftAutosaver | null>(null);
  const debouncedRef = useRef<DebouncedDraftSaver>(
    createDebouncedDraftSaver((state) => autosaverRef.current?.save(state) ?? Promise.resolve(), 800),
  );
  if (autosaverRef.current === null) {
    autosaverRef.current = createDraftAutosaver(
      api.saveDraft,
      (err) => addLog('debug', 'system', `Draft auto-save failed: ${errorText(err)}`),
      undefined,
      undefined,
      (id, accountId) => api.deleteDraft?.(id, accountId) ?? Promise.resolve(),
    );
  }

  // AI draft state. The request id is held in a ref so the event listener
  // (registered once on mount) matches the right response without re-binding
  // each time a draft is requested — same pattern as EmailView's AI Draft.
  const draftTrackerRef = useRef(createDraftRequestTracker());
  const [isGeneratingDraft, setIsGeneratingDraft] = useState(false);
  // Why the last AI request failed, shown under the instructions.
  const [aiError, setAiError] = useState<string | null>(null);
  const [aiDraftsEnabled, setAiDraftsEnabled] = useState(true);

  useEffect(() => {
    api
      .getPref('ai_drafts_enabled')
      .then((val) => setAiDraftsEnabled(val !== 'false'))
      .catch(() => setAiDraftsEnabled(true));
  }, []);

  const applyDraftOutcomeRef = useRef<(outcome: DraftOutcome) => void>(() => {});
  applyDraftOutcomeRef.current = (outcome) => {
    setIsGeneratingDraft(false);
    // A failure or a timeout leaves the body as the user left it.
    if (outcome.kind === 'failed') {
      setAiError(t('compose:aiDraft.failed', { error: outcome.event.error }));
      addLog('error', 'ai', `AI draft failed: ${outcome.event.error}`);
      return;
    }
    if (outcome.kind === 'timedOut') {
      setAiError(t('compose:aiDraft.timedOut'));
      addLog('error', 'ai', 'AI draft timed out; the composer keeps its text');
      return;
    }
    // Replace the body with the generated or polished draft (the typed text
    // went to the model as the draft), above the signature. Convert plain
    // text → HTML so the rich-text editor renders line breaks correctly.
    const draft = plainTextToHtml(outcome.event.body);
    setBodyHtml((current) => replaceBodyKeepingSignature(current, draft, 'new'));
    addLog('success', 'ai', 'AI draft ready');
  };

  // Subscribe once to draft-generated / draft-failed. The tracker matches
  // them to this composer's request, so a stale event (or one meant for the
  // reply-side AI Draft) doesn't overwrite this composer's body.
  useEffect(() => {
    let disposed = false;
    let unlistenGen: UnlistenFn | undefined;
    let unlistenFail: UnlistenFn | undefined;
    void (async () => {
      const fnGen = await listen<DraftGeneratedEvent>('draft-generated', (event) => {
        const outcome = draftTrackerRef.current.accept({ kind: 'generated', event: event.payload });
        if (outcome) applyDraftOutcomeRef.current(outcome);
      });
      if (disposed) {
        fnGen();
        return;
      }
      unlistenGen = fnGen;

      const fnFail = await listen<DraftFailedEvent>('draft-failed', (event) => {
        const outcome = draftTrackerRef.current.accept({ kind: 'failed', event: event.payload });
        if (outcome) applyDraftOutcomeRef.current(outcome);
      });
      if (disposed) {
        fnFail();
        return;
      }
      unlistenFail = fnFail;
    })();
    return () => {
      disposed = true;
      unlistenGen?.();
      unlistenFail?.();
    };
  }, []);

  const allRecipients = [...toRecipients, ...ccRecipients, ...bccRecipients];
  const unusualRecipients = detectUnusualRecipients(allRecipients, selfEmails);
  const isLoadingAttachments = draftFiles.isStoring;
  const outgoing = useMemo(() => prepareOutgoingHtml(bodyHtml), [bodyHtml]);
  // What the user wrote, signature left out: the draft the AI works on.
  const typedBody = useMemo(() => prepareOutgoingHtml(withoutSignature(bodyHtml)).plainText.trim(), [bodyHtml]);
  const readyToSend = canSend({
    to: mergePendingRecipient(toRecipients, toInput),
    cc: mergePendingRecipient(ccRecipients, ccInput),
    bcc: mergePendingRecipient(bccRecipients, bccInput),
    subject,
    requireSubject: true,
    plainBody: outgoing.plainText,
    inlineImages: outgoing.inlineImages.length,
    attachments: attachments.length + draftFiles.files.length,
  });

  const contextDomain = (() => {
    const domains = allRecipients.filter((r) => !selfEmails.includes(r.toLowerCase())).map(getDomain);
    if (domains.length === 0) return undefined;
    const counts: Record<string, number> = {};
    for (const d of domains) counts[d] = (counts[d] || 0) + 1;
    return Object.entries(counts).sort((a, b) => b[1] - a[1])[0]?.[0];
  })();

  const fetchSuggestions = useCallback(
    async (prefix: string) => {
      if (prefix.length < 2) {
        setSuggestions([]);
        return;
      }
      const reqId = ++suggestionsRef.current;
      const account = accounts.find((a) => a.id === fromAccountId);
      if (!account) return;
      try {
        const results = await api.autocompleteRecipients(account.id, prefix, contextDomain, 8);
        if (suggestionsRef.current !== reqId) return;
        const existing = new Set([...toRecipients, ...ccRecipients, ...bccRecipients].map((r) => r.toLowerCase()));
        setSuggestions(results.filter((r) => !existing.has(r.email.toLowerCase())));
        setSelectedIdx(0);
      } catch {
        setSuggestions([]);
      }
    },
    [fromAccountId, accounts, toRecipients, ccRecipients, bccRecipients, contextDomain],
  );

  const recipientFields = {
    to: { list: toRecipients, setList: setToRecipients, setInput: setToInput },
    cc: { list: ccRecipients, setList: setCcRecipients, setInput: setCcInput },
    bcc: { list: bccRecipients, setList: setBccRecipients, setInput: setBccInput },
  };

  const addRecipient = (field: RecipientField, email: string) => {
    const trimmed = extractEmail(email);
    if (!trimmed || !trimmed.includes('@')) return;
    const { list, setList, setInput } = recipientFields[field];
    if (!list.includes(trimmed)) setList((prev) => [...prev, trimmed]);
    setInput('');
    setSuggestions([]);
  };

  const removeRecipient = (field: RecipientField, email: string) => {
    recipientFields[field].setList((prev) => prev.filter((r) => r !== email));
  };

  const handleFiles = (files: FileList | File[] | null) => {
    draftFiles.addFiles(files);
    // Reset the input so the same file can be re-selected if removed
    if (fileInputRef.current) fileInputRef.current.value = '';
  };
  // A file dropped anywhere on the composer is attached, not opened.
  const { isOver: fileOver, dropProps } = useFileDrop(handleFiles);

  const removeAttachment = (index: number) => {
    setAttachments((prev) => prev.filter((_, i) => i !== index));
  };

  const handleKeyDown = (field: RecipientField, e: React.KeyboardEvent<HTMLInputElement>, input: string) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setSelectedIdx((i) => Math.min(i + 1, suggestions.length - 1));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setSelectedIdx((i) => Math.max(i - 1, 0));
    } else if ((e.key === 'Enter' || e.key === 'Tab') && suggestions.length > 0) {
      e.preventDefault();
      addRecipient(field, suggestions[selectedIdx].email);
    } else if (e.key === 'Enter' && input.includes('@')) {
      e.preventDefault();
      addRecipient(field, input);
    } else if (e.key === 'Backspace' && input === '') {
      e.preventDefault();
      const { list } = recipientFields[field];
      if (list.length > 0) removeRecipient(field, list[list.length - 1]);
    }
  };

  // The autosaved draft keeps the text and the files, once they are stored;
  // a file still being stored, or an EO Doc, lives only here, so closing with
  // one asks first.
  const [confirmingClose, setConfirmingClose] = useState(false);
  const requestClose = () => {
    if (isSending) return;
    if ((attachments.length > 0 || isLoadingAttachments) && !sent) setConfirmingClose(true);
    else onClose();
  };
  const requestCloseRef = useRef(requestClose);
  requestCloseRef.current = requestClose;

  // Close on Escape, unless a dialog of this composer is open on top of it.
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented || !isTopOverlay()) return;
      e.preventDefault();
      requestCloseRef.current();
    };
    document.addEventListener('keydown', handler);
    return () => document.removeEventListener('keydown', handler);
  }, [isTopOverlay]);

  // Debounced auto-save: persist the draft ~0.8s after the last edit. The
  // backend upserts by id and, on Gmail/Outlook, pushes to the provider's
  // Drafts folder. Failures are non-fatal — the user keeps composing.
  useEffect(() => {
    const prepared = prepareOutgoingHtml(bodyHtml);
    const state: ComposeDraftState = {
      // The autosaver owns the draft id and injects it at execution time, so
      // this snapshot leaves it undefined.
      draftId: undefined,
      accountId: fromAccountId,
      // A valid address still in the input box (typed, not tokenised) is a
      // recipient the user means; the saved draft must not drop it.
      toAddresses: mergePendingRecipient(toRecipients, toInput),
      ccAddresses: mergePendingRecipient(ccRecipients, ccInput),
      bccAddresses: mergePendingRecipient(bccRecipients, bccInput),
      subject,
      plainBody: prepared.plainText,
      bodyHtml,
      attachments: draftFiles.forSave,
      isSending,
      sent,
    };
    // A body holding only the inserted signature is not something to save.
    const typed = { ...state, plainBody: prepareOutgoingHtml(withoutSignature(bodyHtml)).plainText };
    if (!shouldAutosaveDraft(typed)) {
      // Sending / sent: a save still waiting must not resurrect the draft.
      debouncedRef.current.cancel();
      return;
    }
    debouncedRef.current.schedule(state);
  }, [
    toRecipients,
    ccRecipients,
    bccRecipients,
    toInput,
    ccInput,
    bccInput,
    subject,
    bodyHtml,
    draftFiles.forSave,
    fromAccountId,
    isSending,
    sent,
  ]);

  // Closing the composer must not drop the edit still inside the quiet period.
  useEffect(() => {
    const debounced = debouncedRef.current;
    return () => debounced.flushPending();
  }, []);
  // Nor must the lock screen, after which nothing can be saved.
  useBeforeLock(async () => {
    debouncedRef.current.flushPending();
    await autosaverRef.current?.flush();
  });

  const handleMaximize = async () => {
    if (!onMaximize) return;
    // Save an edit still in the debounce window now and wait for every save,
    // so the tab gets the final draft id and upserts that row.
    debouncedRef.current.flushPending();
    const rawDraftId = await autosaverRef.current?.flush();
    const draftOwner = autosaverRef.current?.currentAccountId();
    const draftId = !draftOwner || draftOwner === fromAccountId ? rawDraftId : undefined;
    onMaximize({
      accountId: fromAccountId,
      toAddresses: mergePendingRecipient(toRecipients, toInput),
      ccAddresses: mergePendingRecipient(ccRecipients, ccInput),
      bccAddresses: mergePendingRecipient(bccRecipients, bccInput),
      subject,
      bodyHtml,
      draftId,
      attachments,
      draftFiles: draftFiles.files,
    });
  };

  /** Send now (`scheduleAt` null: through the undo window when it is on)
   *  or schedule the message. The one send entry point of this composer. */
  const submit = async (scheduleAt: Date | null) => {
    // Include a valid address still sitting in the input box (typed but not
    // tokenized) so it isn't silently dropped from the outgoing message.
    const to = mergePendingRecipient(toRecipients, toInput);
    const cc = mergePendingRecipient(ccRecipients, ccInput);
    const bcc = mergePendingRecipient(bccRecipients, bccInput);
    const prepared = prepareOutgoingHtml(bodyHtml);
    const plain = prepared.plainText.trim();
    const ready = canSend({
      to,
      cc,
      bcc,
      subject,
      requireSubject: true,
      plainBody: plain,
      inlineImages: prepared.inlineImages.length,
      attachments: attachments.length + draftFiles.files.length,
    });
    // The AI is about to replace the body: what would go out is not final.
    if (!ready || isLoadingAttachments || isGeneratingDraft) return;
    setSendError(null);
    setIsSending(true);
    try {
      // Save an edit still in the quiet period and wait for every save, so
      // the draft id is final; auto-save stops while sending.
      debouncedRef.current.flushPending();
      const rawDraftId = await autosaverRef.current?.flush();
      const draftOwner = autosaverRef.current?.currentAccountId();
      // If the From account changed and saving a new draft under the new
      // account failed, the old draft still belongs to the previous account
      // and cannot be claimed by `queue_outgoing` for `fromAccountId`.
      const draftOwnedBySender = !draftOwner || draftOwner === fromAccountId;
      const draftId = draftOwnedBySender ? rawDraftId : undefined;
      const staleDraft =
        !draftOwnedBySender && rawDraftId && draftOwner ? { id: rawDraftId, accountId: draftOwner } : null;
      // The files go out from the draft, which queueing reads.
      const draftHoldsFiles = draftFiles.files.length > 0;
      if (draftHoldsFiles && !draftId) {
        setSendError(t('compose:draftFilesNotSaved'));
        return;
      }
      const message: OutgoingMessage = {
        accountId: fromAccountId,
        replyToEmailId: null,
        to,
        cc,
        bcc,
        subject: subject.trim(),
        body: plain,
        bodyHtml: prepared.bodyHtml,
        inlineImages: prepared.inlineImages,
        attachments,
      };
      const outbox = useOutboxStore.getState();
      if (scheduleAt) {
        // The queued copy owns the content now; the draft leaves Drafts.
        await outbox.schedule(message, scheduleAt, draftId);
        if (staleDraft) delayLock(api.deleteDraft?.(staleDraft.id, staleDraft.accountId).catch(() => {}));
        setSent(true);
        onClose();
        return;
      }
      const outcome = await outbox.send(message, {
        draftId,
        draftHoldsFiles,
        sendDirect: async () => {
          await api.sendNewEmail(
            fromAccountId,
            to,
            cc,
            subject.trim(),
            plain,
            attachments,
            prepared.bodyHtml,
            prepared.inlineImages,
            bcc,
          );
          addLog('success', 'sync', `Email sent to ${[...to, ...cc, ...bcc].join(', ')}`);
          setSent(true);
          // Drop the auto-saved draft (local + provider copy) now that it's
          // sent, so it doesn't linger in Drafts or get re-pulled on the next sync.
          if (draftId) {
            delayLock(api.deleteDraft?.(draftId, fromAccountId).catch(() => {}));
          } else if (staleDraft) {
            delayLock(api.deleteDraft?.(staleDraft.id, staleDraft.accountId).catch(() => {}));
          }
          setTimeout(onClose, 1200);
        },
      });
      if (outcome === 'queued') {
        if (staleDraft) delayLock(api.deleteDraft?.(staleDraft.id, staleDraft.accountId).catch(() => {}));
        setSent(true);
        onClose();
      }
    } catch (err) {
      setSendError(errorText(err));
    } finally {
      setIsSending(false);
    }
  };

  const handleSend = () => delayLock(submit(null));
  const handleSendKey = useComposerSendKey(handleSend, isSending || sent || isLoadingAttachments || isGeneratingDraft);

  // Recipients + subject are the minimum the backend needs to draft a new
  // email; the subject is always part of the brief on that side.
  const canDraftWithAi = mergePendingRecipient(toRecipients, toInput).length > 0 && !!subject.trim();

  /** Start an AI request (`start` returns its id) and wait for its outcome,
   *  at most `AI_DRAFT_TIMEOUT_MS`. */
  const requestAi = async (what: string, start: () => Promise<string>) => {
    setAiError(null);
    setIsGeneratingDraft(true);
    addLog('info', 'ai', `Requesting ${what}…`);
    const token = draftTrackerRef.current.begin();
    setTimeout(() => {
      const expired = draftTrackerRef.current.expire(token);
      if (expired) applyDraftOutcomeRef.current(expired);
    }, AI_DRAFT_TIMEOUT_MS);
    try {
      const requestId = await start();
      const early = draftTrackerRef.current.resolve(requestId);
      if (early) applyDraftOutcomeRef.current(early);
    } catch (err) {
      setIsGeneratingDraft(false);
      draftTrackerRef.current.cancel();
      setAiError(t('compose:aiDraft.failed', { error: errorText(err) }));
      addLog('error', 'ai', `Failed to start ${what}: ${errorText(err)}`);
    }
  };

  // The instructions steer the model and are never part of the email; the
  // body goes to it as the draft (background for Generate, the text Polish
  // edits).
  const handleDraftWithAI = (instructions: string) => {
    const to = mergePendingRecipient(toRecipients, toInput);
    if (to.length === 0 || !subject.trim()) return;
    void requestAi('AI draft', () =>
      api.generateNewDraft(fromAccountId, to, subject.trim(), instructions || null, typedBody || null),
    );
  };

  const handlePolishWithAI = (instructions: string) => {
    if (!typedBody) return;
    void requestAi('AI polish', () => api.polishDraft(fromAccountId, 'new', typedBody, instructions || null));
  };

  const renderTokenInput = (
    field: RecipientField,
    label: string,
    recipients: string[],
    input: string,
    setInput: (v: string) => void,
  ) => (
    <div className="flex items-start gap-2 mb-2">
      <span className="text-sm text-gray-500 mt-1.5 w-8 flex-shrink-0">{label}</span>
      <div
        className="flex-1 flex flex-wrap gap-1 items-center border border-gray-300 rounded-lg px-2 py-1.5 bg-white min-h-[36px] focus-within:border-primary-500 focus-within:ring-2 focus-within:ring-primary-100"
        onClick={() => document.getElementById(`compose-${field}-input`)?.focus()}
      >
        {recipients.map((r) => {
          const isUnusual = unusualRecipients.includes(r);
          return (
            <span
              key={r}
              className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-xs font-medium ${
                isUnusual ? 'bg-amber-100 text-amber-800 border border-amber-300' : 'bg-gray-100 text-gray-700'
              }`}
              title={isUnusual ? t('compose:unusualDomain') : r}
            >
              {r}
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  removeRecipient(field, r);
                }}
                className="hover:text-red-500"
              >
                ×
              </button>
            </span>
          );
        })}
        <div className="relative flex-1 min-w-[120px]">
          <input
            id={`compose-${field}-input`}
            type="text"
            value={input}
            onChange={(e) => {
              setInput(e.target.value);
              setActiveField(field);
              void fetchSuggestions(e.target.value);
            }}
            onFocus={() => setActiveField(field)}
            onBlur={() => setTimeout(() => setActiveField(null), 200)}
            onKeyDown={(e) => handleKeyDown(field, e, input)}
            className="w-full text-sm outline-none bg-transparent py-0.5"
            placeholder={recipients.length === 0 ? t('compose:recipientsPlaceholder') : ''}
          />
          {activeField === field && suggestions.length > 0 && (
            <div className="absolute top-full left-0 mt-1 w-72 bg-white border border-gray-200 rounded-lg shadow-lg z-50 max-h-48 overflow-y-auto">
              {suggestions.map((s, i) => (
                <button
                  key={s.email}
                  type="button"
                  className={`w-full text-left px-3 py-2 text-sm hover:bg-gray-50 flex items-center gap-2 ${
                    i === selectedIdx ? 'bg-primary-50' : ''
                  }`}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    addRecipient(field, s.email);
                  }}
                >
                  <div className="flex-1 min-w-0">
                    <div className="truncate text-gray-900">{s.email}</div>
                    {s.name && <div className="truncate text-xs text-gray-500">{s.name}</div>}
                  </div>
                  {s.domainMatch && (
                    <span className="text-[10px] px-1.5 py-0.5 bg-green-100 text-green-700 rounded flex-shrink-0">
                      {t('compose:sameDomain')}
                    </span>
                  )}
                </button>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );

  return createPortal(
    <div className="fixed inset-0 z-50 flex items-center justify-center">
      <div className="absolute inset-0 bg-black/40" onClick={requestClose} />
      <div
        className={`relative bg-white rounded-xl shadow-2xl w-full max-w-2xl mx-4 flex flex-col max-h-[90vh] ${fileOver ? 'ring-2 ring-primary-500' : ''}`}
        onKeyDownCapture={handleSendKey}
        {...dropProps}
      >
        {/* Header */}
        <div className="flex items-center justify-between px-5 py-4 border-b border-gray-200">
          <h2 className="text-base font-semibold text-gray-900">{t('compose:newEmail')}</h2>
          <div className="flex items-center gap-1">
            {onMaximize && (
              <button
                type="button"
                onClick={() => void handleMaximize()}
                disabled={isSending || isLoadingAttachments || isGeneratingDraft}
                className="p-1 text-gray-400 hover:text-gray-600 rounded hover:bg-gray-100 transition-colors disabled:opacity-40"
                title={t('compose:openInTab')}
              >
                <svg className="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                  <path
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    strokeWidth={2}
                    d="M4 8V4m0 0h4M4 4l5 5m11-1V4m0 0h-4m4 0l-5 5M4 16v4m0 0h4m-4 0l5-5m11 5l-5-5m5 5v-4m0 4h-4"
                  />
                </svg>
              </button>
            )}
            <button
              type="button"
              onClick={requestClose}
              disabled={isSending}
              className="p-1 text-gray-400 hover:text-gray-600 rounded hover:bg-gray-100 transition-colors disabled:opacity-40"
            >
              <svg className="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
              </svg>
            </button>
          </div>
        </div>

        {/* Body */}
        <div className="p-5 flex-1 overflow-y-auto">
          {/* From */}
          <div className="flex items-center gap-2 mb-2">
            <span className="text-sm text-gray-500 w-14 flex-shrink-0">{t('compose:from')}</span>
            <div className="flex-1">
              <Select
                value={fromAccountId}
                onChange={setFromAccountId}
                options={senderOptions}
                ariaLabel={t('compose:from')}
                fullWidth
              />
            </div>
          </div>

          {/* To */}
          {renderTokenInput('to', t('compose:to'), toRecipients, toInput, setToInput)}

          {/* Cc / Bcc toggles */}
          {(!showCc || !showBcc) && (
            <div className="flex gap-3 mb-2 ml-16">
              {!showCc && (
                <button
                  type="button"
                  onClick={() => setShowCc(true)}
                  className="text-xs text-primary-500 hover:text-primary-600"
                >
                  + {t('compose:cc')}
                </button>
              )}
              {!showBcc && (
                <button
                  type="button"
                  onClick={() => setShowBcc(true)}
                  className="text-xs text-primary-500 hover:text-primary-600"
                >
                  + {t('compose:bcc')}
                </button>
              )}
            </div>
          )}
          {showCc && renderTokenInput('cc', t('compose:cc'), ccRecipients, ccInput, setCcInput)}
          {showBcc && renderTokenInput('bcc', t('compose:bcc'), bccRecipients, bccInput, setBccInput)}

          {/* Unusual recipient warning */}
          {unusualRecipients.length > 0 && (
            <div className="mb-3 ml-16 p-2 bg-amber-50 border border-amber-200 rounded-lg flex items-start gap-2">
              <svg className="w-4 h-4 text-amber-500 flex-shrink-0 mt-0.5" fill="currentColor" viewBox="0 0 20 20">
                <path
                  fillRule="evenodd"
                  d="M8.257 3.099c.765-1.36 2.722-1.36 3.486 0l5.58 9.92c.75 1.334-.213 2.98-1.742 2.98H4.42c-1.53 0-2.493-1.646-1.743-2.98l5.58-9.92zM11 13a1 1 0 11-2 0 1 1 0 012 0zm-1-8a1 1 0 00-1 1v3a1 1 0 002 0V6a1 1 0 00-1-1z"
                  clipRule="evenodd"
                />
              </svg>
              <div className="text-xs text-amber-700">
                <strong>{t('compose:unusualRecipients')}</strong>{' '}
                {t('compose:unusualRecipientsHint', { recipients: unusualRecipients.join(', ') })}
              </div>
            </div>
          )}

          {/* Subject */}
          <div className="flex items-center gap-2 mb-3">
            <span className="text-sm text-gray-500 w-14 flex-shrink-0">{t('compose:subject')}</span>
            <input
              type="text"
              value={subject}
              onChange={(e) => setSubject(e.target.value)}
              className="flex-1 text-sm border border-gray-300 rounded-lg px-3 py-1.5 bg-white focus:border-primary-500 focus:ring-2 focus:ring-primary-100 outline-none"
              placeholder={t('compose:subjectPlaceholderLong')}
            />
          </div>

          {aiDraftsEnabled && (
            <AiInstructionBar
              onGenerate={handleDraftWithAI}
              onPolish={handlePolishWithAI}
              isGenerating={isGeneratingDraft}
              hasDraft={typedBody.length > 0}
              draftHasLinksOrImages={draftHasLinksOrImages(bodyHtml)}
              canGenerate={canDraftWithAi && !isSending && !sent}
              generateTitle={t('compose:aiDraft.newTitle')}
              error={aiError}
            />
          )}

          {/* Body: locked while the AI writes it */}
          <RichTextEditor
            value={bodyHtml}
            onChange={setBodyHtml}
            disabled={isGeneratingDraft}
            placeholder={t('compose:bodyPlaceholder')}
            contentClassName="min-h-[240px]"
            onAttachFiles={handleFiles}
          />

          {/* Files being stored for the draft */}
          {isLoadingAttachments && (
            <div className="mt-3 text-xs text-gray-500">
              {t('compose:readingFiles', { count: draftFiles.storingNames.length })}{' '}
              <span className="text-gray-400">{draftFiles.storingNames.join(', ')}</span>
            </div>
          )}
          <InlineError message={draftFiles.error} className="mt-2" />

          {/* Attached files: the draft's, then EO Docs */}
          {draftFiles.files.length + attachments.length > 0 && (
            <div className="mt-2 flex flex-wrap gap-2">
              {draftFiles.files.map((file, i) => (
                <div
                  key={file.filePath}
                  className="flex items-center gap-1.5 px-2.5 py-1 bg-gray-100 border border-gray-200 rounded-lg text-xs text-gray-700"
                >
                  <span className="max-w-[180px] truncate" title={file.filename ?? undefined}>
                    {file.filename}
                  </span>
                  <button
                    type="button"
                    onClick={() => draftFiles.remove(i)}
                    aria-label={t('compose:removeAttachment', { name: file.filename ?? '' })}
                    className="ml-0.5 text-gray-400 hover:text-red-500"
                  >
                    ×
                  </button>
                </div>
              ))}
              {attachments.map((att, i) => (
                <div
                  key={att.filename}
                  className="flex items-center gap-1.5 px-2.5 py-1 bg-gray-100 border border-gray-200 rounded-lg text-xs text-gray-700"
                >
                  <svg
                    className="w-3.5 h-3.5 text-gray-400 flex-shrink-0"
                    fill="none"
                    stroke="currentColor"
                    viewBox="0 0 24 24"
                  >
                    <path
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      strokeWidth={2}
                      d="M15.172 7l-6.586 6.586a2 2 0 102.828 2.828l6.414-6.586a4 4 0 00-5.656-5.656l-6.415 6.585a6 6 0 108.486 8.486L20.5 13"
                    />
                  </svg>
                  <span className="max-w-[180px] truncate">{att.filename}</span>
                  <button
                    type="button"
                    onClick={() => removeAttachment(i)}
                    className="ml-0.5 text-gray-400 hover:text-red-500"
                  >
                    ×
                  </button>
                </div>
              ))}
            </div>
          )}

          {/* Hidden file input */}
          <input
            ref={fileInputRef}
            type="file"
            multiple
            className="hidden"
            onChange={(e) => handleFiles(e.target.files)}
          />
        </div>

        {/* Send error */}
        {sendError && (
          <div className="mx-5 mb-0 mt-0 px-3 py-2 bg-red-50 border border-red-200 rounded-lg flex items-start gap-2 text-xs text-red-700">
            <svg className="w-4 h-4 flex-shrink-0 mt-0.5" fill="currentColor" viewBox="0 0 20 20">
              <path
                fillRule="evenodd"
                d="M10 18a8 8 0 100-16 8 8 0 000 16zM8.707 7.293a1 1 0 00-1.414 1.414L8.586 10l-1.293 1.293a1 1 0 101.414 1.414L10 11.414l1.293 1.293a1 1 0 001.414-1.414L11.414 10l1.293-1.293a1 1 0 00-1.414-1.414L10 8.586 8.707 7.293z"
                clipRule="evenodd"
              />
            </svg>
            <span>{sendError}</span>
          </div>
        )}

        {/* Sent confirmation */}
        {sent && (
          <div className="mx-5 mb-0 px-3 py-2 bg-green-50 border border-green-200 rounded-lg flex items-center gap-2 text-xs text-green-700">
            <svg className="w-4 h-4 flex-shrink-0" fill="currentColor" viewBox="0 0 20 20">
              <path
                fillRule="evenodd"
                d="M10 18a8 8 0 100-16 8 8 0 000 16zm3.707-9.293a1 1 0 00-1.414-1.414L9 10.586 7.707 9.293a1 1 0 00-1.414 1.414l2 2a1 1 0 001.414 0l4-4z"
                clipRule="evenodd"
              />
            </svg>
            <span>{t('compose:sentConfirm')}</span>
          </div>
        )}

        {/* Footer */}
        <div className="px-5 py-4 border-t border-gray-200 flex items-center gap-2">
          <AttachMenu
            accountId={fromAccountId}
            disabled={isSending || sent}
            onPickFiles={() => fileInputRef.current?.click()}
            onPickEoDocs={(docs) => setAttachments((prev) => [...prev, ...docs.map(eoDocAttachment)])}
            className="p-2 text-gray-400 hover:text-gray-600 hover:bg-gray-100 rounded-lg transition-colors disabled:opacity-50"
            title={t('compose:attachFiles')}
          >
            <svg className="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                strokeWidth={2}
                d="M15.172 7l-6.586 6.586a2 2 0 102.828 2.828l6.414-6.586a4 4 0 00-5.656-5.656l-6.415 6.585a6 6 0 108.486 8.486L20.5 13"
              />
            </svg>
          </AttachMenu>
          <TranslateComposeControl
            bodyHtml={bodyHtml}
            onApply={setBodyHtml}
            disabled={isSending || sent || isGeneratingDraft}
          />
          <div className="flex-1" />
          <button
            type="button"
            onClick={requestClose}
            disabled={isSending || sent}
            className="px-4 py-2 text-sm font-medium text-gray-700 bg-white border border-gray-300 rounded-lg hover:bg-gray-100 disabled:opacity-50"
          >
            {t('common:actions.cancel')}
          </button>
          <SendSplitButton
            testId="compose-send"
            label={
              isSending ? t('compose:sending') : isLoadingAttachments ? t('compose:loadingFiles') : t('compose:send')
            }
            onSend={handleSend}
            onSchedule={(at) => delayLock(submit(at))}
            disabled={isSending || sent || isLoadingAttachments || isGeneratingDraft || !readyToSend}
          />
        </div>
      </div>
      <Modal
        open={confirmingClose}
        onClose={() => setConfirmingClose(false)}
        title={t('compose:closeWithFiles.title')}
        size="sm"
        zIndex={60}
        footer={
          <>
            <button
              type="button"
              onClick={() => setConfirmingClose(false)}
              className="px-4 py-2 text-sm font-medium text-gray-700 bg-white border border-gray-300 rounded-lg hover:bg-gray-100"
            >
              {t('compose:closeWithFiles.keep')}
            </button>
            <button
              type="button"
              onClick={onClose}
              className="px-4 py-2 text-sm font-medium text-white bg-red-600 rounded-lg hover:bg-red-700"
            >
              {t('common:actions.close')}
            </button>
          </>
        }
      >
        <p className="text-sm text-gray-700">{t('compose:closeWithFiles.body')}</p>
      </Modal>
    </div>,
    document.body,
  );
}
