import type { DraftAttachmentInput, SaveDraftRequest } from '@/lib/api';
import type { Draft } from '@/types';

/**
 * Snapshot of the composer used to decide whether to auto-save and to build the
 * save request. Pure — no React, unit-testable in isolation.
 */
export interface ComposeDraftState {
  /** Existing draft id being edited, or undefined for a not-yet-saved draft. */
  draftId?: string;
  /** The email a reply draft answers; it ties the draft to its thread and
   *  makes a later send go out as a reply. Unset for a new message. */
  emailId?: string;
  accountId: string;
  toAddresses: string[];
  ccAddresses: string[];
  bccAddresses: string[];
  subject: string;
  /** Plain-text body (derived from the rich HTML). */
  plainBody: string;
  /** Rich HTML body preserved on the draft for later editing. */
  bodyHtml: string;
  /**
   * File-path attachments this composer manages. `undefined` means the composer
   * doesn't manage attachments (the save leaves the draft's existing files
   * untouched — the backend treats a missing field as "don't touch"). An empty
   * array explicitly clears them.
   */
  attachments?: DraftAttachmentInput[];
  isSending: boolean;
  sent: boolean;
}

/**
 * Auto-save fires only when the composer holds meaningful content and is not
 * mid-send or already sent. This stops an empty (just-opened) composer from
 * creating a blank draft, and stops a save racing a send.
 */
export function shouldAutosaveDraft(s: ComposeDraftState): boolean {
  if (s.isSending || s.sent) return false;
  const recipients = s.toAddresses.length + s.ccAddresses.length + s.bccAddresses.length;
  return recipients > 0 || s.subject.trim().length > 0 || s.plainBody.trim().length > 0;
}

/** What the Send button and the send handler both look at. */
export interface SendReadiness {
  to: string[];
  cc: string[];
  bcc: string[];
  subject: string;
  /** New messages ask for a subject; a reply carries the thread's. */
  requireSubject: boolean;
  /** The body as plain text (see `prepareOutgoingHtml`). */
  plainBody: string;
  inlineImages: number;
  attachments: number;
}

/**
 * Whether there is a message to send: a recipient (To, Cc or Bcc), a subject where one is
 * required, and something in it — text, an inline image or an attachment (a
 * file with no text is an ordinary email). The button is enabled exactly
 * when this holds, so a click never does nothing.
 */
export function canSend(s: SendReadiness): boolean {
  if (s.to.length + s.cc.length + s.bcc.length === 0) return false;
  if (s.requireSubject && !s.subject.trim()) return false;
  return s.plainBody.trim().length > 0 || s.inlineImages > 0 || s.attachments > 0;
}

/** Build the backend save request from the composer snapshot. */
export function buildSaveDraftRequest(s: ComposeDraftState): SaveDraftRequest {
  return {
    id: s.draftId,
    ...(s.emailId ? { emailId: s.emailId } : {}),
    accountId: s.accountId,
    toAddresses: s.toAddresses,
    ccAddresses: s.ccAddresses,
    bccAddresses: s.bccAddresses,
    subject: s.subject,
    body: s.plainBody,
    bodyHtml: s.bodyHtml.trim() ? s.bodyHtml : null,
    // Omit the field entirely when unmanaged so the backend preserves existing
    // files; send the (possibly empty) list when the composer manages them.
    ...(s.attachments !== undefined ? { attachments: s.attachments } : {}),
  };
}

/**
 * What a save of this snapshot writes to the draft row, as one comparable
 * value: every field of the save request except the draft id. Two snapshots
 * with the same value save the same draft.
 */
export function savedDraftContent(s: ComposeDraftState): string {
  const { id: _id, ...content } = buildSaveDraftRequest(s);
  return JSON.stringify(content);
}

/**
 * `Re: <subject>`, never `Re: Re: <subject>` — the same rule the backend
 * applies when it builds the reply, so the draft shows the subject it will send.
 */
export function replySubject(subject: string): string {
  const trimmed = subject.trim();
  return trimmed.toLowerCase().startsWith('re:') ? trimmed : `Re: ${trimmed}`;
}

/**
 * The reply draft to bring back when a thread opens: the most recently edited
 * draft that answers one of the thread's emails, or `null`.
 */
export function findThreadReplyDraft(drafts: Draft[], threadEmailIds: string[]): Draft | null {
  const ids = new Set(threadEmailIds);
  return drafts
    .filter((d) => d.emailId !== null && ids.has(d.emailId))
    .reduce<Draft | null>((latest, d) => (latest === null || d.updatedAt > latest.updatedAt ? d : latest), null);
}

/** Persist a draft and return at least its id (structurally compatible with `api.saveDraft`). */
type SaveDraftFn = (req: SaveDraftRequest) => Promise<{ id: string }>;
/** Delete a draft from an account (structurally compatible with `api.deleteDraft`). */
type DeleteDraftFn = (draftId: string, accountId: string) => Promise<unknown>;

export interface DraftAutosaver {
  /**
   * Enqueue a save for the given composer snapshot. Resolves when the save
   * (and any earlier queued save) completes.
   */
  save: (state: ComposeDraftState) => Promise<void>;
  /** The id of the draft row this composer is backing, or undefined if none saved yet. */
  currentId: () => string | undefined;
  /** Whether the draft row holds exactly this content. */
  holds: (state: ComposeDraftState) => boolean;
  /** The account that owns `currentId`, or undefined if none saved yet. */
  currentAccountId: () => string | undefined;
  /** Back an existing draft from now on: one the chat saved for this reply. */
  adopt: (id: string, accountId?: string) => void;
  /** Await any in-flight/queued save and return the final draft id. */
  flush: () => Promise<string | undefined>;
}

/**
 * Serializes debounced auto-saves so a single draft upserts one row instead of
 * piling up duplicates.
 *
 * The bug this prevents: the debounced effect snapshots `draftId` at schedule
 * time, but `saveDraft` is async (a provider round-trip can exceed the debounce
 * window). If a second save fires before the first returns its new id, it also
 * sends `id=undefined` and the backend inserts a fresh row. Here we (a) chain
 * saves so only one runs at a time and (b) inject the freshest id at execution
 * time, so the second save always upserts the row the first created.
 *
 * When the composer switches to a different `accountId` after a draft was
 * already saved under an earlier account, the backend rejects upserting one
 * account's draft under another account (and `queue_outgoing` refuses to claim
 * another account's draft on send). In that case this creates a fresh draft
 * under the new account and, once saved, removes the previous account's draft
 * best-effort via `deleteDraft`.
 *
 * It also saves only content the row does not hold yet (`savedDraftContent`):
 * `opened` is the draft a composer opened, and each save after that. Every
 * save marks the draft as edited here, and on Gmail and Outlook pushes it, so
 * a draft that was only opened must not be saved.
 */
export function createDraftAutosaver(
  saveDraft: SaveDraftFn,
  onError?: (err: unknown) => void,
  initialId?: string,
  opened?: ComposeDraftState,
  deleteDraft?: DeleteDraftFn,
): DraftAutosaver {
  // Seed with an existing draft id when editing (e.g. opened from the Drafts
  // view) so the first save upserts that row instead of creating a duplicate.
  let currentId: string | undefined = initialId;
  let currentAccountId: string | undefined = initialId ? opened?.accountId : undefined;
  // What the row holds, as far as this composer knows.
  let stored: string | undefined = opened ? savedDraftContent(opened) : undefined;
  let chain: Promise<void> = Promise.resolve();

  const save = (state: ComposeDraftState): Promise<void> => {
    chain = chain.then(async () => {
      const content = savedDraftContent(state);
      if (content === stored) return;
      const accountChanged =
        currentId !== undefined && currentAccountId !== undefined && state.accountId !== currentAccountId;
      const previousId = accountChanged ? currentId : undefined;
      const previousAccountId = accountChanged ? currentAccountId : undefined;
      try {
        // Read the id produced by any prior save, not the stale snapshot.
        // Drop the id when moving to another account so a fresh draft is
        // created under the new owner instead of failing ownership checks.
        const saved = await saveDraft(
          buildSaveDraftRequest({ ...state, draftId: accountChanged ? undefined : currentId }),
        );
        currentId = saved.id;
        currentAccountId = state.accountId;
        stored = content;
        if (previousId && previousAccountId && deleteDraft) {
          await Promise.resolve(deleteDraft(previousId, previousAccountId)).catch(() => {});
        }
      } catch (err) {
        onError?.(err);
      }
    });
    return chain;
  };

  const flush = async (): Promise<string | undefined> => {
    await chain;
    return currentId;
  };

  const adopt = (id: string, accountId?: string) => {
    currentId = id;
    if (accountId !== undefined) currentAccountId = accountId;
    // Someone else wrote that row: its content is not known here.
    stored = undefined;
  };

  return {
    save,
    currentId: () => currentId,
    holds: (state) => currentId !== undefined && savedDraftContent(state) === stored,
    currentAccountId: () => currentAccountId,
    adopt,
    flush,
  };
}

/** Debounced front for a draft saver: one save per quiet period, and the
 * pending edit is never lost when the composer closes. */
export interface DebouncedDraftSaver {
  /** Remember `state` and (re)start the quiet-period timer. */
  schedule: (state: ComposeDraftState) => void;
  /** Save right now whatever is still waiting; no-op when nothing is. */
  flushPending: () => void;
  /** Drop a pending save (after a successful send, or a deliberate discard). */
  cancel: () => void;
}

/**
 * The bug this exists for: the debounced effect cleared its timer on unmount,
 * so the last edits before Escape (typically the subject, typed last) never
 * reached the draft row. `flushPending` on close saves them.
 */
export function createDebouncedDraftSaver(
  save: (state: ComposeDraftState) => Promise<void>,
  delayMs: number,
): DebouncedDraftSaver {
  let pending: ComposeDraftState | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const run = () => {
    timer = null;
    const state = pending;
    pending = null;
    if (state) void save(state);
  };
  const cancel = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    pending = null;
  };
  return {
    schedule: (state) => {
      if (timer !== null) clearTimeout(timer);
      pending = state;
      timer = setTimeout(run, delayMs);
    },
    flushPending: () => {
      if (timer === null) return;
      clearTimeout(timer);
      run();
    },
    cancel,
  };
}
