import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { type Ref, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { InlineError } from '@/components/common/InlineError';
import { Modal } from '@/components/common/Modal';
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
import { mergePendingRecipient } from '@/lib/composeRecipients';
import {
  AI_DRAFT_TIMEOUT_MS,
  createDraftRequestTracker,
  type DraftOutcome,
  draftHasLinksOrImages,
} from '@/lib/draftRequest';
import { eoDocAttachment } from '@/lib/eoDocAttachment';
import { errorText } from '@/lib/errors';
import { replaceBodyKeepingSignature, withoutSignature } from '@/lib/signature';
import { useDraftContextSource } from '@/stores/draftContextStore';
import type { ComposeTab } from '@/stores/emailStore';
import { useEmailStore } from '@/stores/emailStore';
import { useLogStore } from '@/stores/logStore';
import { useOutboxStore } from '@/stores/outboxStore';
import type { Account } from '@/types';
import { AiInstructionBar } from './AiInstructionBar';

/** What the tab bar needs to close this tab the way its own × does. */
export interface ComposeTabHandle {
  /** Whether closing has to wait for the user, who has just been asked. */
  askBeforeClosing: () => boolean;
}

interface ComposeTabViewProps {
  tab: ComposeTab;
  accounts: Account[];
  onClose: () => void;
  ref?: Ref<ComposeTabHandle>;
  /** The tab on screen. Inactive tabs stay mounted behind it, so only the
   *  active one is offered to the chat as the draft being written. */
  isActive?: boolean;
}

function getDomain(email: string): string {
  return extractEmail(email).split('@')[1]?.toLowerCase() || '';
}

function extractEmail(raw: string): string {
  const match = raw.match(/<([^>]+)>/);
  return (match ? match[1] : raw).trim().toLowerCase();
}

type RecipientField = 'to' | 'cc' | 'bcc';
export function ComposeTabView({ tab, accounts, onClose, ref, isActive = true }: ComposeTabViewProps) {
  const { t } = useTranslation(['compose', 'common']);
  const addLog = useLogStore((s) => s.addLog);

  const selfEmails = accounts.map((a) => a.email.toLowerCase());
  const [fromAccountId, setFromAccountId] = useState(tab.accountId);
  const senderOptions = useSenderOptions(accounts);
  const [subject, setSubject] = useState(tab.subject);
  const [bodyHtml, setBodyHtml] = useState(tab.bodyHtml);
  // A tab opened on a new message gets the From account's signature; one
  // carrying an existing body (a draft, the outbox, a maximized composer)
  // already has it and only swaps it when the account changes.
  useComposerSignature({
    accountId: fromAccountId,
    kind: 'new',
    insertOnOpen: tab.insertSignature === true,
    setBodyHtml,
  });
  const [isSending, setIsSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [sent, setSent] = useState(false);
  const [confirmingDiscard, setConfirmingDiscard] = useState(false);
  const [confirmingClose, setConfirmingClose] = useState(false);
  const [isDiscarding, setIsDiscarding] = useState(false);
  const [toRecipients, setToRecipients] = useState<string[]>(tab.toAddresses);
  const [ccRecipients, setCcRecipients] = useState<string[]>(tab.ccAddresses ?? []);
  // The chat panel reads this tab's draft while it is the tab on screen.
  useDraftContextSource(isActive && !sent, {
    kind: tab.replyToEmailId ? 'reply' : 'new',
    accountId: fromAccountId,
    subject,
    to: toRecipients,
    cc: ccRecipients,
    bodyHtml,
    replyToEmailId: tab.replyToEmailId ?? null,
  });
  const [showCc, setShowCc] = useState((tab.ccAddresses ?? []).length > 0);
  const [bccRecipients, setBccRecipients] = useState<string[]>(tab.bccAddresses ?? []);
  const [showBcc, setShowBcc] = useState((tab.bccAddresses ?? []).length > 0);
  const [attachments, setAttachments] = useState<EmailAttachment[]>(tab.fileAttachments ?? []);
  // The draft's files: those it opened with (a reopened draft, the CLI) and
  // those attached here, stored for it as they arrive. Saved with the draft
  // and sent from it.
  const draftFiles = useDraftFiles(
    fromAccountId,
    (tab.attachments ?? []).map((a) => ({ filePath: a.filePath, filename: a.filename, mimeType: a.mimeType })),
  );
  const hasDraftAttachments = draftFiles.files.length > 0;
  const fileInputRef = useRef<HTMLInputElement>(null);
  const [toInput, setToInput] = useState('');
  const [ccInput, setCcInput] = useState('');
  const [bccInput, setBccInput] = useState('');
  // AI draft state. Request id in a ref so the once-registered listener below
  // matches the right response without re-binding per request — same contract
  // as ComposeModal, which this view replaces when the user maximizes.
  const draftTrackerRef = useRef(createDraftRequestTracker());
  const [isGeneratingDraft, setIsGeneratingDraft] = useState(false);
  // Why the last AI request failed, shown under the instructions.
  const [aiError, setAiError] = useState<string | null>(null);
  const [aiDraftsEnabled, setAiDraftsEnabled] = useState(true);
  const [suggestions, setSuggestions] = useState<RecipientSuggestion[]>([]);
  const [activeField, setActiveField] = useState<RecipientField | null>(null);
  const [selectedIdx, setSelectedIdx] = useState(0);
  const suggestionsRef = useRef(0);
  /** The draft as the tab holds it now. */
  const draftState = (): ComposeDraftState => ({
    accountId: fromAccountId,
    // A reopened reply keeps answering its message.
    emailId: tab.replyToEmailId,
    // A valid address still in the input box (typed, not tokenised) is a
    // recipient the user means; the saved draft must not drop it.
    toAddresses: mergePendingRecipient(toRecipients, toInput),
    ccAddresses: mergePendingRecipient(ccRecipients, ccInput),
    bccAddresses: mergePendingRecipient(bccRecipients, bccInput),
    subject,
    plainBody: prepareOutgoingHtml(bodyHtml).plainText,
    bodyHtml,
    attachments: draftFiles.forSave,
    // A save landing after Discard would bring the draft back.
    isSending: isSending || isDiscarding,
    sent,
  });
  // Auto-save, seeded with this tab's backing draft id when editing an existing
  // draft so saves upsert that row instead of spawning duplicates. That draft,
  // as it opened, is what the row holds: opening it is not an edit.
  const autosaverRef = useRef<DraftAutosaver | null>(null);
  const debouncedRef = useRef<DebouncedDraftSaver>(
    createDebouncedDraftSaver((state) => autosaverRef.current?.save(state) ?? Promise.resolve(), 800),
  );
  if (autosaverRef.current === null) {
    autosaverRef.current = createDraftAutosaver(
      api.saveDraft,
      (err) => addLog('debug', 'system', `Draft auto-save failed: ${errorText(err)}`),
      tab.draftId,
      tab.draftId && !tab.unsaved ? draftState() : undefined,
      (id, accountId) => api.deleteDraft?.(id, accountId) ?? Promise.resolve(),
    );
  }

  const allRecipients = [...toRecipients, ...ccRecipients, ...bccRecipients];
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

  // Debounced auto-save ~0.8s after the last edit. Upserts the backing draft
  // (and pushes to the provider's Drafts folder on Gmail/Outlook).
  // biome-ignore lint/correctness/useExhaustiveDependencies: draftState reads exactly these
  useEffect(() => {
    const state = draftState();
    // A body holding only the inserted signature is not something to save.
    const typed = { ...state, plainBody: prepareOutgoingHtml(withoutSignature(bodyHtml)).plainText };
    if (!shouldAutosaveDraft(typed)) {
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
    fromAccountId,
    isSending,
    isDiscarding,
    sent,
    draftFiles.forSave,
    tab.replyToEmailId,
  ]);

  useEffect(() => {
    const debounced = debouncedRef.current;
    return () => debounced.cancel();
  }, []);

  // The lock screen unmounts this tab: it must come back as it is now, on the
  // same draft. The text goes first, as the save may outlast the lock.
  useBeforeLock(async () => {
    if (sent || isDiscarding) return;
    const state = draftState();
    const { toAddresses, ccAddresses, bccAddresses } = state;
    const keep = () =>
      useEmailStore.getState().updateComposeTab(tab.id, {
        accountId: fromAccountId,
        toAddresses,
        ccAddresses,
        bccAddresses,
        subject,
        bodyHtml,
        draftId: autosaverRef.current?.currentId(),
        unsaved: !autosaverRef.current?.holds(state),
        attachments: draftFiles.files.map((f) => ({
          id: f.filePath,
          draftId: autosaverRef.current?.currentId() ?? '',
          filePath: f.filePath,
          filename: f.filename ?? '',
          mimeType: f.mimeType ?? '',
        })),
        fileAttachments: attachments,
        insertSignature: false,
      });
    keep();
    debouncedRef.current.flushPending();
    await autosaverRef.current?.flush();
    keep();
  });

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
    if (fileInputRef.current) fileInputRef.current.value = '';
  };
  // A file dropped anywhere on the composer is attached, not opened.
  const { isOver: fileOver, dropProps } = useFileDrop(handleFiles);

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

  // Load the drafts feature flag; default ON so the button doesn't flicker off
  // for users who never touched the setting.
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
    const draft = plainTextToHtml(outcome.event.body);
    setBodyHtml((current) => replaceBodyKeepingSignature(current, draft, 'new'));
    addLog('success', 'ai', 'AI draft ready');
  };

  // Subscribe once to draft-generated / draft-failed; the tracker matches them
  // to this composer's request so a reply-side AI Draft can't overwrite this body.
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

  const canDraftWithAi = mergePendingRecipient(toRecipients, toInput).length > 0 && !!subject.trim();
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

  /** Start an AI request (`start` returns its id) and wait for its outcome,
   *  at most `AI_DRAFT_TIMEOUT_MS`. Same contract as ComposeModal. */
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
    const kind = tab.replyToEmailId ? 'reply' : 'new';
    void requestAi('AI polish', () => api.polishDraft(fromAccountId, kind, typedBody, instructions || null));
  };

  /** Send now (`scheduleAt` null: through the undo window when it is on)
   *  or schedule the message. The one send entry point of this composer. */
  const submit = async (scheduleAt: Date | null) => {
    // Same rule as ComposeModal: an address left in the input box counts.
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
    if (!ready || draftFiles.isStoring || isGeneratingDraft) return;
    setSendError(null);
    setIsSending(true);
    try {
      // Flush any edit still inside the debounce window (including a recent
      // From account switch) and wait for every save so the draft id and its
      // owner account are final; auto-save stops while sending.
      debouncedRef.current.flushPending();
      const rawDraftId = await autosaverRef.current?.flush();
      const draftOwner = autosaverRef.current?.currentAccountId();
      const draftOwnedBySender = !draftOwner || draftOwner === fromAccountId || Boolean(tab.replyToEmailId);
      const draftId = draftOwnedBySender ? rawDraftId : undefined;
      const staleDraft =
        !draftOwnedBySender && rawDraftId && draftOwner ? { id: rawDraftId, accountId: draftOwner } : null;
      // The draft's files go out from the draft, which queueing reads.
      if (hasDraftAttachments && !draftId) {
        setSendError(t('compose:draftFilesNotSaved'));
        return;
      }
      const message: OutgoingMessage = {
        accountId: fromAccountId,
        replyToEmailId: tab.replyToEmailId ?? null,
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
        draftHoldsFiles: hasDraftAttachments,
        sendDirect: () => sendDirect(message, draftId, staleDraft, prepared.inlineImages),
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

  /** Undo send off and no files on the draft: send at once, as before the
   *  outbox existed. A draft holding files is always queued, which adds them. */
  const sendDirect = async (
    message: OutgoingMessage,
    draftId: string | undefined,
    staleDraft: { id: string; accountId: string } | null,
    inlineImages: EmailAttachment[],
  ) => {
    if (message.replyToEmailId) {
      await api.sendReply(
        message.replyToEmailId,
        message.body,
        fromAccountId,
        message.to,
        message.cc,
        message.bodyHtml ?? undefined,
        inlineImages,
        message.attachments,
        message.bcc,
        message.subject,
      );
    } else {
      await api.sendNewEmail(
        fromAccountId,
        message.to,
        message.cc,
        message.subject,
        message.body,
        message.attachments,
        message.bodyHtml ?? undefined,
        inlineImages,
        message.bcc,
      );
    }
    // Drop the backing draft (local + provider copy) now that it's sent, so it
    // doesn't linger in Drafts or get re-pulled on the next sync.
    if (draftId) {
      delayLock(api.deleteDraft?.(draftId, autosaverRef.current?.currentAccountId() ?? fromAccountId).catch(() => {}));
    } else if (staleDraft) {
      delayLock(api.deleteDraft?.(staleDraft.id, staleDraft.accountId).catch(() => {}));
    }
    addLog('success', 'sync', `Email sent to ${message.to.join(', ')}`);
    setSent(true);
    // The backend stored the optimistic Sent row before returning — nudge
    // the list to refetch so the Sent view shows the message instantly.
    useEmailStore.getState().bumpSentRefresh();
    setTimeout(onClose, 1200);
  };

  const handleSend = () => delayLock(submit(null));
  const handleSendKey = useComposerSendKey(handleSend, isSending || sent || isGeneratingDraft);

  // The autosaved draft keeps the text, not the files: those live here until
  // the message goes out, so closing the tab with some asks first.
  const askBeforeClosing = () => {
    if (attachments.length === 0 || sent) return false;
    setConfirmingClose(true);
    return true;
  };
  useImperativeHandle(ref, () => ({ askBeforeClosing }));

  /** The autosave has already written the message: discarding it means
   *  removing that draft. Closing the tab is what keeps it. */
  const handleDiscard = async () => {
    setConfirmingDiscard(false);
    setIsDiscarding(true);
    debouncedRef.current.cancel();
    const draftId = await autosaverRef.current?.flush();
    if (draftId) {
      await api
        .deleteDraft(draftId, autosaverRef.current?.currentAccountId() ?? fromAccountId)
        .catch((err) => addLog('error', 'sync', `Could not delete the draft: ${errorText(err)}`));
    }
    onClose();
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
        onClick={() => document.getElementById(`compose-tab-${tab.id}-${field}-input`)?.focus()}
      >
        {recipients.map((r) => (
          <span
            key={r}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-xs font-medium bg-gray-100 text-gray-700"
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
        ))}
        <div className="relative flex-1 min-w-[120px]">
          <input
            id={`compose-tab-${tab.id}-${field}-input`}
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
                  className={`w-full text-left px-3 py-2 text-sm hover:bg-gray-50 flex items-center gap-2 ${i === selectedIdx ? 'bg-primary-50' : ''}`}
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

  return (
    <div
      className={`flex-1 bg-white flex flex-col overflow-hidden ${fileOver ? 'ring-2 ring-inset ring-primary-500' : ''}`}
      onKeyDownCapture={handleSendKey}
      {...dropProps}
    >
      {/* Header */}
      <div className="flex items-center justify-between px-5 py-3 border-b border-gray-200 flex-shrink-0">
        <h2 className="text-base font-semibold text-gray-900">{t('compose:newEmail')}</h2>
        <button
          type="button"
          data-testid="compose-tab-close"
          onClick={() => {
            if (!askBeforeClosing()) onClose();
          }}
          className="p-1 text-gray-400 hover:text-gray-600 rounded hover:bg-gray-100 transition-colors"
        >
          <svg className="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24">
            <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
          </svg>
        </button>
      </div>

      {/* Outside the scrolling body, to be seen without scrolling past the message. */}
      <InlineError message={sendError} className="mx-5 mt-3 flex-shrink-0" />
      {sent && (
        <div className="mx-5 mt-3 flex-shrink-0 px-3 py-2 bg-green-50 border border-green-200 rounded-lg text-xs text-green-700">
          {t('compose:sentConfirm')}
        </div>
      )}

      {/* Body */}
      <div className="flex-1 overflow-y-auto p-5">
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

        {renderTokenInput('to', t('compose:to'), toRecipients, toInput, setToInput)}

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

        {/* Maximizing the compose modal swaps it for this view, so the AI
            instructions have to exist here too — otherwise the feature
            silently disappears on maximize. */}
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
          contentClassName="min-h-[300px]"
          onAttachFiles={handleFiles}
        />

        <InlineError message={draftFiles.error} className="mt-2" />
        {(attachments.length > 0 || draftFiles.files.length > 0) && (
          <div className="mt-2 flex flex-wrap gap-2">
            {draftFiles.files.map((att, i) => (
              <div
                key={att.filePath}
                className="flex items-center gap-1.5 px-2.5 py-1 bg-primary-50 border border-primary-200 rounded-lg text-xs text-primary-700"
                title={att.filePath}
              >
                <svg className="w-3.5 h-3.5 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24">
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
                  onClick={() => draftFiles.remove(i)}
                  aria-label={t('compose:removeAttachment', { name: att.filename ?? '' })}
                  className="ml-0.5 text-primary-400 hover:text-red-500"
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
                <span className="max-w-[180px] truncate">{att.filename}</span>
                <button
                  type="button"
                  onClick={() => setAttachments((prev) => prev.filter((_, j) => j !== i))}
                  className="ml-0.5 text-gray-400 hover:text-red-500"
                >
                  ×
                </button>
              </div>
            ))}
          </div>
        )}
      </div>

      {/* Footer */}
      <div className="px-5 py-3 border-t border-gray-200 flex items-center gap-2 flex-shrink-0">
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
        <input
          ref={fileInputRef}
          type="file"
          multiple
          className="hidden"
          onChange={(e) => handleFiles(e.target.files)}
        />
        <TranslateComposeControl
          bodyHtml={bodyHtml}
          onApply={setBodyHtml}
          disabled={isSending || sent || isGeneratingDraft}
        />
        <div className="flex-1" />
        <button
          type="button"
          onClick={() => setConfirmingDiscard(true)}
          disabled={isSending || sent || isDiscarding}
          className="px-4 py-2 text-sm font-medium text-gray-700 bg-white border border-gray-300 rounded-lg hover:bg-gray-100 disabled:opacity-50"
        >
          {t('compose:discardDraft')}
        </button>
        <SendSplitButton
          testId="compose-tab-send"
          label={isSending ? t('compose:sending') : t('compose:send')}
          onSend={handleSend}
          onSchedule={(at) => delayLock(submit(at))}
          disabled={isSending || sent || draftFiles.isStoring || isGeneratingDraft || !readyToSend}
        />
      </div>
      <Modal
        open={confirmingDiscard}
        onClose={() => setConfirmingDiscard(false)}
        title={t('compose:discardConfirm')}
        size="sm"
        footer={
          <>
            <button
              type="button"
              onClick={() => setConfirmingDiscard(false)}
              className="px-4 py-2 text-sm font-medium text-gray-700 bg-white border border-gray-300 rounded-lg hover:bg-gray-100"
            >
              {t('common:actions.cancel')}
            </button>
            <button
              type="button"
              onClick={() => void handleDiscard()}
              className="px-4 py-2 text-sm font-medium text-white bg-red-600 rounded-lg hover:bg-red-700"
            >
              {t('compose:discardDraft')}
            </button>
          </>
        }
      >
        <p className="text-sm text-gray-700">{t('compose:discardHint')}</p>
      </Modal>
      <Modal
        open={confirmingClose}
        onClose={() => setConfirmingClose(false)}
        title={t('compose:closeWithFiles.title')}
        size="sm"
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
    </div>
  );
}
