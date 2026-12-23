import { create } from 'zustand';
import { i18n } from '@/i18n';
import type { EmailAttachment, MailboxView, ThreadAction, ThreadRef, ThreadSnooze } from '@/lib/api';
import * as api from '@/lib/api';
import { errorText, isAppErrorPayload } from '@/lib/errors';
import { filterFromQuery, planListSource } from '@/lib/filterQuery';
import type { InboxQueryFilter } from '@/lib/inboxCategories';
import { DEFAULT_LIST_SORT, type ListSort } from '@/lib/listColumns';
import {
  INITIAL_PAGING,
  type ListPaging,
  type ListPagingAction,
  listPagingReducer,
  lowerCursor,
  mergeHead,
  threadRowKey,
} from '@/lib/listPaging';
import { normalizeMimeType } from '@/lib/mimeType';
import { createPendingActionQueue } from '@/lib/pendingActions';
import { isUnifiedMode, useAccountStore } from '@/stores/accountStore';
import { useJunkStore } from '@/stores/junkStore';
import { useLogStore } from '@/stores/logStore';
import { useToastStore } from '@/stores/toastStore';
import { undoWindowMs } from '@/stores/undoWindowStore';
import type { ActiveFilter, DraftAttachment, Email, EmailAttachmentMeta, EmailCategory } from '@/types';

const PAGE_SIZE = 50;
/** Ceiling for a background refetch that keeps the loaded pages (see refetchLimit). */
const MAX_REFETCH = 500;

/**
 * Pure helper: should the inbox try to load another page after this fetch?
 *
 * Filtered/search endpoints return `totalCount = -1` (intentional — they skip the
 * extra COUNT query for performance). In that case we cannot compare against a
 * known total, so we fall back to a "page-is-full" heuristic: assume there's
 * more iff the backend handed us a full page. When `totalCount` is known and
 * non-negative we use the exact comparison instead.
 *
 * Regression: a bug where Globex filter only showed emails from 2026-03-23
 * onwards came from the fetchEmails path computing `emailsLength < totalCount`
 * with `totalCount = -1`, which collapsed to `false` and pinned hasMore=false
 * forever. Keep this function and its tests in sync.
 */
export function computeHasMore(emailsLength: number, totalCount: number, pageSize: number = PAGE_SIZE): boolean {
  if (totalCount > 0) return emailsLength < totalCount;
  return emailsLength >= pageSize;
}

/**
 * Pure helper: should we keep paging after a load-more returned `pageLength`
 * rows, bringing the list to `newTotal`?
 *
 * A short page is proof the backend has nothing left, and it outranks
 * `totalCount` — the two can legitimately describe different sets. The mailbox
 * views (Sent / Spam / Trash / custom folder) list one mailbox while
 * `totalCount` counts inbox threads, so trusting the total alone made the list
 * re-request an empty page forever with the spinner stuck on screen.
 */
export function computeHasMoreAfterPage(
  newTotal: number,
  pageLength: number,
  totalCount: number,
  pageSize: number = PAGE_SIZE,
): boolean {
  if (pageLength < pageSize) return false;
  if (totalCount > 0) return newTotal < totalCount;
  return true;
}

/**
 * Pure helper: how many rows a refetch has to ask for.
 *
 * Every refetch starts at offset 0 and *replaces* the list, so requesting a
 * single page silently undoes the user's paging. That is invisible on a normal
 * refetch (the list is being swapped anyway) but wrong for the background ones —
 * a sync batch, the refresh after a send, an account being enabled — which are
 * supposed to be transparent: a user five pages down would drop back to 50 rows
 * mid-read, with the container scrolled past the end of the shortened list.
 *
 * Capped, because a very deep list would otherwise turn every sync batch into a
 * progressively larger query.
 */
export function refetchLimit(loadedCount: number, pageSize: number = PAGE_SIZE, cap: number = MAX_REFETCH): number {
  return Math.max(pageSize, Math.min(loadedCount, cap));
}

/**
 * Pure helper: append a freshly-fetched page onto the existing list, dropping
 * any emails whose id is already present.
 *
 * A plain mailbox pages by row number. If a new email is inserted at the top of
 * the ordering between the initial fetch and a load-more — e.g. a post-send
 * sync pulling the Sent copy to position 0 — every row shifts down by one and
 * the next page re-returns a row already in the list. Appending it blindly
 * yields two React children with the same key, which React warns about and
 * renders incorrectly. A list with a query passes `threadRowKey`: a conversation
 * can change its row between pages, and must still show once.
 */
export function appendUniqueEmails(
  existing: Email[],
  more: Email[],
  keyOf: (email: Email) => string = (e) => e.id,
): Email[] {
  const seen = new Set(existing.map(keyOf));
  const additions: Email[] = [];
  for (const email of more) {
    if (seen.has(keyOf(email))) continue;
    seen.add(keyOf(email));
    additions.push(email);
  }
  return additions.length === more.length ? [...existing, ...more] : [...existing, ...additions];
}

/**
 * Pure helper: merge a freshly fetched thread into the one already on screen.
 *
 * The fetched rows are the source of truth for membership and ordering — a
 * row that disappeared (e.g. an optimistic sent copy replaced by the
 * provider's real one during reconciliation) is dropped. But `getThread`
 * returns rows with empty bodies (bodies load lazily), so a refresh must not
 * blank out bodies the user already has expanded: when the fetched body is
 * empty and the existing row has one, the existing body is kept.
 */
export function mergeThreadRefresh(existing: Email[], fetched: Email[]): Email[] {
  const bodies = new Map(existing.filter((e) => e.body).map((e) => [e.id, e.body]));
  return [...fetched]
    .sort((a, b) => a.timestamp - b.timestamp)
    .map((e) => (e.body ? e : { ...e, body: bodies.get(e.id) ?? e.body }));
}

/**
 * Drop one email from every list slice — inbox list, thread view, open
 * thread tabs, selection, total count. Used by moveEmail: the email left
 * its current view.
 */
export function removeEmailFromSlices(
  state: Pick<EmailStore, 'emails' | 'threadEmails' | 'selectedEmail' | 'totalCount' | 'tabs'>,
  emailId: string,
): Pick<EmailStore, 'emails' | 'threadEmails' | 'selectedEmail' | 'totalCount' | 'tabs'> {
  return {
    emails: state.emails.filter((e) => e.id !== emailId),
    threadEmails: state.threadEmails.filter((e) => e.id !== emailId),
    selectedEmail: state.selectedEmail?.id === emailId ? null : state.selectedEmail,
    totalCount: Math.max(0, state.totalCount - 1),
    tabs: state.tabs.map((t) =>
      t.type === 'thread' ? { ...t, threadEmails: t.threadEmails.filter((e) => e.id !== emailId) } : t,
    ),
  };
}

// ── Thread actions: pure reducers ───────────────────────────────────────────

/** Map key for one conversation — thread ids are only unique per account. */
export function threadKey(accountId: string, threadId: string): string {
  return `${accountId}\u0000${threadId}`;
}

const keyOf = (e: Pick<Email, 'accountId' | 'threadId'>) => threadKey(e.accountId, e.threadId);

/** The `threadKey` of a row's conversation. */
export const keyOfThread = keyOf;

/** The conversation an email belongs to, as the thread actions take it. */
export function threadRefOf(email: Pick<Email, 'accountId' | 'threadId'>): ThreadRef {
  return { accountId: email.accountId, threadId: email.threadId };
}

/** The view the list on screen runs in. */
export type ListScope = MailboxView;

type ThreadSlices = Pick<EmailStore, 'emails' | 'threadEmails' | 'selectedEmail' | 'totalCount' | 'tabs'>;

/** A conversation is starred when any of its messages is. */
export function isThreadStarred(threadEmails: readonly Email[]): boolean {
  return threadEmails.some((e) => e.isStarred);
}

/** A conversation is unread when any of its messages is. */
export function isThreadUnread(threadEmails: readonly Email[]): boolean {
  return threadEmails.some((e) => !e.isRead);
}

/**
 * Mirror of the backend planner on an open thread's messages: setting read or
 * clearing the star touches every message, marking unread or starring touches
 * the latest one (the thread then reads unread / starred).
 */
function patchThreadMessages(messages: Email[], flag: 'isRead' | 'isStarred', value: boolean): Email[] {
  const wholeThread = flag === 'isRead' ? value : !value;
  if (wholeThread) return messages.map((e) => (e[flag] === value ? e : { ...e, [flag]: value }));
  if (messages.length === 0) return messages;
  let latest = 0;
  messages.forEach((e, i) => {
    const l = messages[latest];
    if (e.timestamp > l.timestamp || (e.timestamp === l.timestamp && e.id > l.id)) latest = i;
  });
  return messages.map((e, i) => (i === latest ? { ...e, [flag]: value } : e));
}

/**
 * Pure: the optimistic read/star change for the conversations in `keys` — the
 * list rows (which stand for their thread), the selection and any open copy
 * of the thread.
 */
export function applyThreadFlag<S extends ThreadSlices>(
  state: S,
  keys: ReadonlySet<string>,
  flag: 'isRead' | 'isStarred',
  value: boolean,
): S {
  const row = (e: Email) => (keys.has(keyOf(e)) && e[flag] !== value ? { ...e, [flag]: value } : e);
  const openThread = state.threadEmails[0] ?? state.selectedEmail;
  const threadEmails =
    openThread && keys.has(keyOf(openThread))
      ? patchThreadMessages(state.threadEmails, flag, value)
      : state.threadEmails;
  const selectedEmail = state.selectedEmail
    ? (threadEmails.find((e) => e.id === state.selectedEmail?.id) ?? row(state.selectedEmail))
    : null;
  return {
    ...state,
    emails: state.emails.map(row),
    threadEmails,
    selectedEmail,
    tabs: state.tabs.map((t) =>
      t.type === 'thread' && keys.has(threadKey(t.accountId, t.threadId))
        ? { ...t, threadEmails: patchThreadMessages(t.threadEmails, flag, value) }
        : t,
    ),
  };
}

/** Pure: the conversations in `keys` leave the list (and the selection). */
export function removeThreads<S extends ThreadSlices>(state: S, keys: ReadonlySet<string>): S {
  const emails = state.emails.filter((e) => !keys.has(keyOf(e)));
  const deselect = state.selectedEmail !== null && keys.has(keyOf(state.selectedEmail));
  return {
    ...state,
    emails,
    totalCount: Math.max(0, state.totalCount - (state.emails.length - emails.length)),
    selectedEmail: deselect ? null : state.selectedEmail,
    threadEmails: deselect ? [] : state.threadEmails,
  };
}

/**
 * Pure: undo an optimistic change for the conversations in `failed` only. Their
 * rows come back from `before`, in their old place; every other row keeps what
 * happened to it since (other threads' changes, a refetch).
 */
export function restoreThreads<S extends ThreadSlices>(current: S, before: S, failed: ReadonlySet<string>): S {
  if (failed.size === 0) return current;
  const now = new Map(current.emails.map((e) => [e.id, e]));
  const emails: Email[] = [];
  for (const e of before.emails) {
    if (failed.has(keyOf(e))) emails.push(e);
    else {
      const kept = now.get(e.id);
      if (kept) emails.push(kept);
    }
  }
  const known = new Set(before.emails.map((e) => e.id));
  for (const e of current.emails) if (!known.has(e.id) && !failed.has(keyOf(e))) emails.push(e);
  // The conversation comes back into the list; it reopens only when nothing
  // else was opened since (auto-advance may already show the next one).
  const restoreSelection =
    before.selectedEmail !== null && failed.has(keyOf(before.selectedEmail)) && current.selectedEmail === null;
  return {
    ...current,
    emails,
    totalCount: Math.max(0, current.totalCount + (emails.length - current.emails.length)),
    selectedEmail: restoreSelection ? before.selectedEmail : current.selectedEmail,
    threadEmails: restoreSelection ? before.threadEmails : current.threadEmails,
    tabs: current.tabs.map((t) => {
      if (t.type !== 'thread' || !failed.has(threadKey(t.accountId, t.threadId))) return t;
      const old = before.tabs.find((b) => b.id === t.id);
      return old ?? t;
    }),
  };
}

/**
 * Pure: whether `action` takes a conversation out of the list on screen. A row
 * leaves only when it stops belonging to what the list shows: a query in the
 * inbox also reaches the archive, and one in Starred is not limited to stars.
 */
export function leavesList(action: ThreadAction, list: ListScope, hasQuery: boolean): boolean {
  switch (action) {
    case 'archive':
      return list === 'inbox' && !hasQuery;
    case 'moveToInbox':
      return list === 'archive' || list.startsWith('folder:');
    case 'notSpam':
      return list === 'spam';
    case 'unstar':
      return list === 'starred' && !hasQuery;
    case 'delete':
      return true;
    default:
      return false;
  }
}

/** Pure: snooze records keyed by conversation (`threadKey`). */
export function snoozeMap(records: readonly ThreadSnooze[]): Map<string, ThreadSnooze> {
  return new Map(records.map((r) => [threadKey(r.accountId, r.threadId), r]));
}

/** Pure: `map` with the conversations snoozed until `until` (a re-snooze
 *  replaces a woken record, as the backend does). */
export function withSnoozes(
  map: ReadonlyMap<string, ThreadSnooze>,
  threads: readonly ThreadRef[],
  until: number,
  now: number,
): Map<string, ThreadSnooze> {
  const next = new Map(map);
  for (const t of threads) {
    next.set(threadKey(t.accountId, t.threadId), {
      accountId: t.accountId,
      threadId: t.threadId,
      snoozedUntil: until,
      createdAt: now,
      wokeAt: null,
    });
  }
  return next;
}

/** Pure: `map` without the conversations in `keys`. */
export function withoutSnoozes(
  map: ReadonlyMap<string, ThreadSnooze>,
  keys: ReadonlySet<string>,
): Map<string, ThreadSnooze> {
  const next = new Map(map);
  for (const k of keys) next.delete(k);
  return next;
}

/** The conversation of `email` is snoozed (hidden from the inbox). */
export function isSnoozed(
  map: ReadonlyMap<string, ThreadSnooze>,
  email: Pick<Email, 'accountId' | 'threadId'>,
): boolean {
  const record = map.get(keyOf(email));
  return record !== undefined && record.wokeAt === null;
}

/** The conversation came back from a snooze and is still unread — the row
 *  shows a "Snoozed" marker until it is read. */
export function isBackFromSnooze(
  map: ReadonlyMap<string, ThreadSnooze>,
  email: Pick<Email, 'accountId' | 'threadId' | 'isRead'>,
): boolean {
  const record = map.get(keyOf(email));
  return record !== undefined && record.wokeAt !== null && !email.isRead;
}

/** Pure: whether snoozing takes a conversation out of the list on screen (the
 *  inbox), and unsnoozing out of the Snoozed view. A query reaches snoozed mail. */
export function snoozeLeavesList(action: 'snooze' | 'unsnooze', list: ListScope, hasQuery: boolean): boolean {
  if (hasQuery) return false;
  return action === 'snooze' ? list === 'inbox' : list === 'snoozed';
}

/** A snooze time for toasts and the Snoozed view ("Thu, Oct 8, 08:00"). */
export function formatSnoozeTime(unixSeconds: number): string {
  return new Intl.DateTimeFormat(i18n.language || 'en', {
    weekday: 'short',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(new Date(unixSeconds * 1000));
}

/**
 * Stale-response guards for thread loads. Every selection (and every reset)
 * takes a new id; a thread fetch writes only while its id is still the latest,
 * so a slow response for a previous selection cannot replace the thread of the
 * email on screen — which would also point Reply at the wrong message.
 */
let threadRequestSeq = 0;

/** Stale-response guard for background refreshes of a list with a query. */
let refreshRequestSeq = 0;

/** Changes whenever the user navigates to another conversation (or none):
 *  lets a slow action tell whether what it was started on is still shown. */
export function selectionGeneration(): number {
  return threadRequestSeq;
}
/** Latest load id per open thread tab (keyed by tab id). A tab closed and
 *  reopened, or wiped by `reset`, must not receive the older load's result. */
const tabLoadIds = new Map<string, number>();

export interface EmailThreadTab {
  type: 'thread';
  id: string;
  threadId: string;
  accountId: string;
  subject: string;
  threadEmails: Email[];
  isLoading: boolean;
  focusEmailId: string | null;
}

export interface AttachmentViewTab {
  type: 'attachment';
  /** The attachment meta id. */
  id: string;
  /** Account and email the attachment belongs to — the chat reads an open
   *  PDF through them. */
  accountId: string;
  emailId: string;
  filename: string;
  mimeType: string;
  /** Sender of the email it came from: an HTML attachment follows the same
   *  trusted-sender policy for remote content as that email. */
  senderEmail: string;
  dataUrl: string;
  isLoading: boolean;
}

export interface ComposeTab {
  type: 'compose';
  id: string;
  accountId: string;
  toAddresses: string[];
  /** Cc recipients. Present when editing a draft that had a Cc list. */
  ccAddresses?: string[];
  /** Bcc recipients, likewise. */
  bccAddresses?: string[];
  subject: string;
  /** Rich-text HTML body. Maximizing from the compose modal hands the
   *  editor's HTML straight to the tab so formatting and inline images
   *  survive the switch. */
  bodyHtml: string;
  /** Backing draft row id when this tab was opened to edit an existing draft.
   *  Auto-save upserts this row instead of creating a new one. */
  draftId?: string;
  /** The tab holds edits its draft does not: save them when it opens. */
  unsaved?: boolean;
  /** File-path attachments carried over from the draft being edited, so the tab
   *  can display them, preserve them across auto-saves, and send them. */
  attachments?: DraftAttachment[];
  /** Files attached in the compose modal before it was opened in a tab
   *  (base64, not yet on any draft row). */
  fileAttachments?: EmailAttachment[];
  /** The message this tab replies to (a reply draft, or a reply taken back
   *  from the outbox): it is sent as a reply, threaded on that message. */
  replyToEmailId?: string;
  /** A new message opened straight in a tab (mailto link, chat): insert the
   *  From account's signature. Unset for a body that already exists. */
  insertSignature?: boolean;
}

export type EmailTab = EmailThreadTab | AttachmentViewTab | ComposeTab;

/**
 * A reply draft the chat just generated for an existing inbound email.
 * `EmailView` consumes this once the matching thread is loaded so the
 * inline `ReplyCompose` opens with the AI body prepended to the quoted
 * template — same shape the "AI Draft" button produces.
 */
export interface PendingChatDraft {
  emailId: string;
  body: string;
  /** The draft the chat saved for this reply: the composer takes it over. */
  draftId?: string;
}

interface EmailStore {
  emails: Email[];
  selectedEmail: Email | null;
  threadEmails: Email[];
  isLoading: boolean;
  isLoadingThread: boolean;
  totalCount: number;
  error: string | null;
  searchQuery: string | null;
  focusEmailId: string | null;
  /** True after navigateToEmail — disables category filtering until next explicit inbox action */
  navigationMode: boolean;
  /** True only while navigateToEmail is loading its list — fetchEmails stands
   *  aside so it cannot overwrite the list being built around the focused email. */
  navigationInFlight: boolean;
  currentFetchId: number;
  /** Where the list stands: `hasMore` and `isLoadingMore` are selectors over
   *  it. After a failed page it stays off until the list is fetched again or
   *  the user asks for more, so scrolling does not retry in a tight loop. */
  paging: ListPaging;
  /** Why the first page failed. The list shows it in place of its rows, so it
   *  never reads as an empty result. */
  listError: string | null;
  /** Ask again for what failed: the first page, or the next one. */
  retryList: (accountId: string | null, mailbox?: MailboxView) => Promise<void>;
  tabs: EmailTab[];
  activeTabId: string | null;
  /**
   * Chat-generated reply draft waiting to be opened inside its thread.
   * Set by the chat-tool-effect dispatcher, consumed by `EmailView` once
   * the thread for `emailId` is mounted with its latest email loaded.
   */
  pendingChatDraft: PendingChatDraft | null;
  setPendingChatDraft: (draft: PendingChatDraft) => void;
  consumePendingChatDraft: () => void;
  openTab: (email: Email, focusId?: string) => Promise<void>;
  openAttachmentTab: (meta: EmailAttachmentMeta, senderEmail: string) => Promise<void>;
  openComposeTab: (
    accountId: string,
    toAddresses?: string[],
    subject?: string,
    bodyHtml?: string,
    opts?: {
      draftId?: string;
      ccAddresses?: string[];
      bccAddresses?: string[];
      attachments?: DraftAttachment[];
      fileAttachments?: EmailAttachment[];
      replyToEmailId?: string;
      insertSignature?: boolean;
    },
  ) => void;
  /** Put what a compose tab holds back in the store, before it is unmounted. */
  updateComposeTab: (tabId: string, content: Partial<Omit<ComposeTab, 'type' | 'id'>>) => void;
  closeTab: (tabId: string) => void;
  setActiveTab: (tabId: string | null) => void;
  /** `accountId: null` = unified ("All accounts") view — merged across every
   *  enabled account. Callers translate the UI sentinel via `toQueryAccountId`. */
  fetchEmails: (
    accountId: string | null,
    filter?: ActiveFilter | null,
    selectedCategories?: EmailCategory[],
    silent?: boolean,
    mailbox?: MailboxView,
    inboxFilter?: InboxQueryFilter | null,
  ) => Promise<void>;
  loadMoreEmails: (
    accountId: string | null,
    filter?: ActiveFilter | null,
    selectedCategories?: EmailCategory[],
    mailbox?: MailboxView,
    inboxFilter?: InboxQueryFilter | null,
  ) => Promise<void>;
  /** Last inbox category/tag filter applied to the list (used by retryList & stale-row clearing). */
  lastInboxFilter: InboxQueryFilter | null;
  /** `markRead: false` opens the email without marking it read (the split
   *  layout's automatic first selection). */
  selectEmail: (email: Email | null, focusId?: string, opts?: { markRead?: boolean }) => Promise<void>;
  /**
   * Silently refetch the thread currently on screen (selected pane and/or
   * matching thread tab). Used right after a reply is sent — the backend has
   * already inserted the optimistic Sent row when the send command returns —
   * and when a sync batch lands, so a pending row is transparently swapped
   * for the provider's reconciled copy.
   */
  refreshThread: (accountId: string, threadId: string) => Promise<void>;
  /**
   * Monotonic counter bumped after every successful send. App-level effects
   * watch it to silently refresh the email list (Sent view shows the new
   * mail instantly) without components holding App's fetch closure.
   */
  sentRefreshTick: number;
  bumpSentRefresh: () => void;
  /** Monotonic counter bumped after backend thread/flag/move/snooze actions settle
   *  so tab unread counters re-sync with SQLite even if the action outlived debounce. */
  threadActionTick: number;
  /**
   * Monotonic counter bumped when a committed email mutation changes mailbox
   * visibility (delete, spam/unspam, untrash, move). `filterStore` watches it
   * to keep sidebar Smart Filter counts in sync without a circular import.
   */
  filterStatsRevision: number;
  bumpFilterStats: () => void;
  navigateToEmail: (accountId: string, emailId: string) => Promise<void>;
  markAsRead: (accountId: string, emailId: string) => Promise<void>;
  /** What the list on screen shows, recorded by `fetchEmails` — decides
   *  whether a thread action takes rows out of it. */
  listScope: ListScope;
  /** The list header's Unread toggle: every list path asks the backend for
   *  unread rows only. Session state — it survives view and account switches
   *  (`reset` leaves it alone) and starts off at launch. Marking a row read
   *  does not take it out of the list; the next fetch does. */
  unreadOnly: boolean;
  setUnreadOnly: (on: boolean) => void;
  /** The full-width list's column-header sort. Session state like
   *  `unreadOnly`: newest first at launch; `useEmails` refetches the list
   *  when it changes, and a mailbox list asks the backend for this order. */
  listSort: ListSort;
  setListSort: (sort: ListSort) => void;
  /**
   * Thread actions, for one conversation or many (bulk selection). Each
   * updates the UI optimistically, sends the change to the account, and rolls
   * back — with an error toast — exactly the conversations the backend could
   * not change. Resolve once the backend answered; they never reject.
   *
   * Marking unread leaves the open thread, so it is not marked read again the
   * moment it is looked at. Archive and move-to-inbox drop the conversation
   * from a list it no longer belongs to.
   */
  setThreadsRead: (threads: ThreadRef[], read: boolean) => Promise<void>;
  setThreadsStarred: (threads: ThreadRef[], starred: boolean) => Promise<void>;
  /**
   * Archive and delete wait out the undo window (Settings → Appearance, 6 s
   * by default, `undoWindowStore`): the rows change at once, a toast offers
   * Undo, and the provider is only called when the window closes — or
   * earlier, when another archive/delete starts, a new view is opened, or the
   * app unloads. Undo restores the rows without any provider call. With the
   * window off they reach the provider at once, without Undo. Resolve once
   * the action committed or was undone.
   */
  archiveThreads: (threads: ThreadRef[]) => Promise<void>;
  deleteThreads: (threads: ThreadRef[]) => Promise<void>;
  moveThreadsToInbox: (threads: ThreadRef[]) => Promise<void>;
  /** Take the conversations' Spam messages back to the inbox, at the
   *  provider too, and record that they are not junk. */
  markThreadsNotSpam: (threads: ThreadRef[]) => Promise<void>;
  /**
   * Move the given messages (bulk selection) to the inbox or an IMAP folder of
   * `accountId`, in one backend call. Rows leave the list at once; those the
   * backend refuses come back, with one toast.
   */
  moveEmailsToMailbox: (accountId: string, emailIds: string[], target: MailboxView) => Promise<void>;
  /** Conversations taken out of the list by an archive/delete still inside
   *  its undo window: a refetch must not bring them back meanwhile. */
  pendingRemovals: ReadonlySet<string>;
  /** Snooze records of the account scope on screen, keyed by `threadKey`
   *  (snoozed and woken). Refreshed with every list fetch. */
  snoozes: ReadonlyMap<string, ThreadSnooze>;
  fetchSnoozes: (accountId: string | null) => Promise<void>;
  /**
   * Hide the conversations until `until` (unix seconds). Local, so it applies
   * at once: the rows leave the inbox and a toast offers Undo (which
   * unsnoozes). Refused conversations come back with an error toast.
   */
  snoozeThreads: (threads: ThreadRef[], until: number) => Promise<void>;
  /** Bring snoozed conversations back to the inbox now. */
  unsnoozeThreads: (threads: ThreadRef[]) => Promise<void>;
  /** Messages deleted one by one (from a message's own ⋮ menu): inside their
   *  undo window, or deleted for good. The conversation view hides them
   *  (`withoutPendingMessages`) whatever a refresh, or an Undo of the whole
   *  conversation restoring older rows, brings back. Undo or a refusal takes
   *  one out again. */
  pendingMessageRemovals: ReadonlySet<string>;
  /**
   * Delete one message of a conversation, through the same undo window as
   * `deleteThreads`: hidden from the conversation at once, sent to the Trash
   * when the window closes, back on Undo or when the provider refuses. The
   * list row follows once the delete is done. Resolves once it committed or
   * was undone; never rejects.
   */
  deleteThreadMessage: (email: Email) => Promise<void>;
  /** Move an email to the inbox or a custom folder (IMAP accounts only).
   *  Throws on failure so callers can surface the error. */
  moveEmail: (accountId: string, emailId: string, targetMailbox: MailboxView) => Promise<void>;
  updateEmail: (updated: Email) => void;
  setSearchQuery: (query: string) => void;
  clearSearchQuery: () => void;
  clearError: () => void;
  reset: () => void;
  /** Account key the list was last reset for (see `resetForAccount`). */
  resetAccountKey: string | null;
  /**
   * Clear the list, selection and tabs because the app switched to
   * `accountKey` — a no-op when it was already reset for that key. The App
   * effect that calls this re-runs whenever the account list reloads (saving
   * account settings, reordering, re-auth), and an unconditional reset there
   * closed every open tab while the account stayed the same.
   */
  resetForAccount: (accountKey: string) => void;
}

/** Stamp each row of a list with a query with its thread's latest activity
 *  timestamp and (for ranked text searches) its match-quality tier. */
function withThreadActivity(
  emails: Email[],
  threadLatestAt: Record<string, number> | undefined,
  matchRanks?: Record<string, number>,
): Email[] {
  if (!threadLatestAt && !matchRanks) return emails;
  return emails.map((e) => {
    const latest = threadLatestAt?.[e.id];
    const rank = matchRanks?.[e.id];
    if (latest === undefined && rank === undefined) return e;
    return {
      ...e,
      ...(latest !== undefined ? { threadLatestAt: latest } : {}),
      ...(rank !== undefined ? { matchRank: rank } : {}),
    };
  });
}

/** Inbox category + tag filters apply only to the Inbox view. */
function activeInboxFilterFor(
  inboxFilter: InboxQueryFilter | null | undefined,
  view: MailboxView,
): InboxQueryFilter | null {
  if (view !== 'inbox' || !inboxFilter) return null;
  if (inboxFilter.category === null && inboxFilter.tagFilter === null) return null;
  return inboxFilter;
}

export const useEmailStore = create<EmailStore>((set, get) => ({
  emails: [],
  selectedEmail: null,
  threadEmails: [],
  isLoading: false,
  isLoadingThread: false,
  totalCount: 0,
  error: null,
  searchQuery: null,
  focusEmailId: null,
  navigationMode: false,
  navigationInFlight: false,
  currentFetchId: 0,
  paging: INITIAL_PAGING,
  listError: null,
  lastInboxFilter: null,
  retryList: async (accountId, mailbox) => {
    const inboxFilter = get().lastInboxFilter;
    if (get().emails.length === 0) {
      await get().fetchEmails(accountId, null, [], false, mailbox, inboxFilter);
      return;
    }
    set((state) => ({ paging: listPagingReducer(state.paging, { type: 'retried' }) }));
    await get().loadMoreEmails(accountId, null, [], mailbox, inboxFilter);
  },
  tabs: [],
  activeTabId: null,
  pendingChatDraft: null,
  resetAccountKey: null,
  listScope: 'inbox',
  unreadOnly: false,
  listSort: DEFAULT_LIST_SORT,
  pendingRemovals: new Set<string>(),
  pendingMessageRemovals: new Set<string>(),
  snoozes: new Map<string, ThreadSnooze>(),
  threadActionTick: 0,

  setPendingChatDraft: (draft) => set({ pendingChatDraft: draft }),

  setUnreadOnly: (on) => set({ unreadOnly: on }),
  setListSort: (sort) => set({ listSort: sort }),
  consumePendingChatDraft: () => set({ pendingChatDraft: null }),

  openTab: async (email, focusId) => {
    if (!email.isRead) void get().markAsRead(email.accountId, email.id);

    // Thread ids are only unique per account.
    const tabId = keyOf(email);
    const existing = get().tabs.find((t) => t.id === tabId);
    if (existing) {
      // Opening another email of an open thread shows that email.
      set((state) => ({
        activeTabId: tabId,
        tabs:
          focusId === undefined
            ? state.tabs
            : state.tabs.map((t) => (t.type === 'thread' && t.id === tabId ? { ...t, focusEmailId: focusId } : t)),
      }));
      return;
    }

    const newTab: EmailThreadTab = {
      type: 'thread',
      id: tabId,
      threadId: email.threadId,
      accountId: email.accountId,
      subject: email.subject,
      threadEmails: [],
      isLoading: true,
      focusEmailId: focusId ?? null,
    };
    set((state) => ({ tabs: [...state.tabs, newTab], activeTabId: tabId }));
    const loadId = ++threadRequestSeq;
    tabLoadIds.set(tabId, loadId);
    const isCurrentLoad = () => tabLoadIds.get(tabId) === loadId;

    try {
      const [threadEmails, selectedBody] = await Promise.all([
        api.getThread(email.accountId, email.threadId),
        api.getEmailBody(email.accountId, email.id),
      ]);
      if (!isCurrentLoad()) return;
      threadEmails.sort((a, b) => a.timestamp - b.timestamp);
      const withBody = threadEmails.map((e) => (e.id === email.id ? { ...e, body: selectedBody } : e));
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.type === 'thread' && t.id === tabId ? { ...t, threadEmails: withBody, isLoading: false } : t,
        ),
      }));
    } catch {
      if (!isCurrentLoad()) return;
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.type === 'thread' && t.id === tabId ? { ...t, threadEmails: [email], isLoading: false } : t,
        ),
      }));
    }
  },

  openAttachmentTab: async (meta, senderEmail) => {
    const existing = get().tabs.find((t) => t.id === meta.id);
    if (existing) {
      set({ activeTabId: meta.id });
      return;
    }

    // Sender-declared: normalized before it picks the viewer (and its
    // sandbox) or is interpolated into the data: URL.
    const mimeType = normalizeMimeType(meta.mimeType);
    const newTab: AttachmentViewTab = {
      type: 'attachment',
      id: meta.id,
      accountId: meta.accountId,
      emailId: meta.emailId,
      filename: meta.filename,
      mimeType,
      senderEmail,
      dataUrl: '',
      isLoading: true,
    };
    set((state) => ({ tabs: [...state.tabs, newTab], activeTabId: meta.id }));

    try {
      const base64 = await api.fetchEmailAttachmentBytes(meta.accountId, meta.id);
      const dataUrl = `data:${mimeType};base64,${base64}`;
      set((state) => ({
        tabs: state.tabs.map((t) =>
          t.type === 'attachment' && t.id === meta.id ? { ...t, dataUrl, isLoading: false } : t,
        ),
      }));
    } catch (error) {
      console.error(`Failed to load attachment "${meta.filename}":`, errorText(error));
      // Leave dataUrl empty so AttachmentTabView shows its "load failed" state.
      set((state) => ({
        tabs: state.tabs.map((t) => (t.type === 'attachment' && t.id === meta.id ? { ...t, isLoading: false } : t)),
      }));
    }
  },

  openComposeTab: (accountId, toAddresses = [], subject = '', bodyHtml = '', opts) => {
    const id = `compose-${crypto.randomUUID()}`;
    const newTab: ComposeTab = {
      type: 'compose',
      id,
      accountId,
      toAddresses,
      ccAddresses: opts?.ccAddresses,
      bccAddresses: opts?.bccAddresses,
      subject,
      bodyHtml,
      draftId: opts?.draftId,
      attachments: opts?.attachments,
      fileAttachments: opts?.fileAttachments,
      replyToEmailId: opts?.replyToEmailId,
      insertSignature: opts?.insertSignature,
    };
    set((state) => ({ tabs: [...state.tabs, newTab], activeTabId: id }));
  },

  updateComposeTab: (tabId, content) =>
    set((state) => ({
      tabs: state.tabs.map((t) => (t.type === 'compose' && t.id === tabId ? { ...t, ...content } : t)),
    })),

  closeTab: (tabId) => {
    const { tabs, activeTabId } = get();
    const idx = tabs.findIndex((t) => t.id === tabId);
    if (idx === -1) return;
    const newTabs = tabs.filter((t) => t.id !== tabId);
    let newActive = activeTabId;
    if (activeTabId === tabId) {
      const next = newTabs[idx] ?? newTabs[idx - 1] ?? null;
      newActive = next?.id ?? null;
    }
    set({ tabs: newTabs, activeTabId: newActive });
  },

  setActiveTab: (tabId) => set({ activeTabId: tabId ?? null }),

  fetchEmails: async (accountId, _filter, _selectedCategories, silent = false, mailbox, inboxFilter) => {
    // Skip while navigateToEmail is loading — it manages its own fetching.
    // Not on navigationMode: that flag outlives the navigation (it keeps the
    // category filter off the navigated list), and gating on it swallowed
    // every later search or filter until the account changed.
    if (get().navigationInFlight) return;

    const { searchQuery, unreadOnly, listSort, navigationMode } = get();
    const view = mailbox ?? 'inbox';
    const source = planListSource(searchQuery);
    // In navigationMode, a silent background refresh keeps the unfiltered list
    // built around the focused email (an explicit non-silent fetch exits navigationMode).
    const activeInboxFilter =
      source.kind === 'mailbox' && !(silent && navigationMode) ? activeInboxFilterFor(inboxFilter, view) : null;
    const inboxFilterChanged = JSON.stringify(activeInboxFilter) !== JSON.stringify(get().lastInboxFilter);

    // A refresh of a list with a query is the same list: it merges its first
    // rows in and leaves the list id alone, so a page in flight still lands.
    if (silent && source.kind === 'query') {
      await refreshQueryList(accountId, source.query, view, unreadOnly);
      return;
    }

    // Increment fetch ID to track this operation and cancel stale ones
    const fetchId = get().currentFetchId + 1;

    // Silent mode: background refresh after sync — never show loading or clear the list,
    // and leave what the user is looking at alone: the focused email, a navigated list
    // and an error they have not read yet are not this refresh's to clear.
    // Non-silent: show loading indicator. Clear the email list when a filter, search,
    // or inbox category/tag filter changed (because results will be completely different).
    if (!silent) {
      const shouldClear = source.kind !== 'mailbox' || inboxFilterChanged;
      set({
        isLoading: true,
        ...(shouldClear ? { emails: [] } : {}),
        paging: INITIAL_PAGING,
        error: null,
        listError: null,
        currentFetchId: fetchId,
        navigationMode: false,
        focusEmailId: null,
        lastInboxFilter: activeInboxFilter,
      });
    } else {
      set({ currentFetchId: fetchId, lastInboxFilter: activeInboxFilter });
    }

    set({ listScope: view });

    // The query itself stays out of the log: it can hold names and addresses.
    const reportsSearch = !silent && source.kind === 'query';
    if (reportsSearch) useLogStore.getState().addLog('info', 'search', 'Listing a search');

    // Opening a list (another mailbox, a filter, a search) may depend on an
    // archive/delete still in its undo window — e.g. the Archive view must
    // show what was just archived — so it commits first. The fetch id is taken
    // by now: a list opened during the wait replaces this one, not the reverse.
    if (!silent && pendingThreadActions.pendingCount() > 0) {
      await pendingThreadActions.flushAll();
      if (get().currentFetchId !== fetchId) return;
    }

    // A background refresh is meant to be transparent, so it has to come back
    // with everything the user had already paged in — see refetchLimit.
    const limit = silent ? refetchLimit(get().emails.length) : PAGE_SIZE;

    try {
      let emails: Email[];
      let totalCount: number;
      let loaded: ListPagingAction;

      if (source.kind === 'query') {
        // A typed search is a signal for the chat; a filter click is not.
        const recordSearch = !filterFromQuery(source.query);
        const page = await api.listThreads(accountId, source.query, view, unreadOnly, null, limit, recordSearch);
        emails = withThreadActivity(page.emails, page.threadLatestAt, page.matchRanks);
        totalCount = emails.length;
        loaded = { type: 'pageLoaded', cursor: page.nextCursor, offset: 0, hasMore: page.nextCursor !== null };
      } else if (activeInboxFilter) {
        // Request limit + 1 so `hasMore` is exact without running a separate COUNT(*)
        // over tag-filtered or category-filtered inbox threads.
        const raw = await api.getEmails(
          accountId,
          limit + 1,
          0,
          mailbox,
          unreadOnly,
          listSort,
          activeInboxFilter.category,
          activeInboxFilter.tagFilter,
        );
        const hasMore = raw.length > limit;
        emails = hasMore ? raw.slice(0, limit) : raw;
        totalCount = -1;
        loaded = {
          type: 'pageLoaded',
          cursor: null,
          offset: emails.length,
          hasMore,
        };
      } else {
        [emails, totalCount] = await Promise.all([
          api.getEmails(accountId, limit, 0, mailbox, unreadOnly, listSort),
          // Same mailbox and read filter as the list — counting the inbox
          // while listing Sent made hasMore compare two different sets.
          api.getEmailCount(accountId, mailbox, unreadOnly),
        ]);
        loaded = {
          type: 'pageLoaded',
          cursor: null,
          offset: emails.length,
          hasMore: computeHasMore(emails.length, totalCount),
        };
      }

      // The snooze records ride along: the rows' markers and the Snoozed
      // view's wake times read them.
      void get().fetchSnoozes(accountId);

      // A flagged row never paints without its warning (see EmailRow).
      await useJunkStore.getState().fetchVerdicts(emails.map((e) => e.id));

      // Only update state if this is still the current fetch operation
      if (get().currentFetchId === fetchId) {
        set((state) => ({
          emails: withoutPendingRemovals(emails, state.pendingRemovals),
          totalCount,
          isLoading: false,
          paging: listPagingReducer(state.paging, loaded),
        }));
        if (reportsSearch) useLogStore.getState().addLog('success', 'search', `Listed ${emails.length} rows`);
      }
    } catch (error) {
      // Only update state if this is still the current fetch operation
      if (get().currentFetchId !== fetchId) return;
      useLogStore.getState().addLog('error', 'search', `Could not load the list: ${errorText(error)}`);
      if (silent) {
        set({ isLoading: false });
        return;
      }
      // Rows of the list being left must not stand in for this one.
      set((state) => ({
        emails: [],
        listError: errorText(error),
        isLoading: false,
        paging: listPagingReducer(state.paging, { type: 'failed' }),
      }));
    }
  },

  loadMoreEmails: async (accountId, _filter, _selectedCategories, mailbox, inboxFilter) => {
    const { paging, totalCount, currentFetchId, searchQuery, unreadOnly, listSort, navigationMode } = get();
    if (paging.status !== 'idle') return;
    const view = mailbox ?? 'inbox';
    const source = planListSource(searchQuery);
    if (source.kind === 'query' && paging.cursor === null) return;
    // `navigateToEmail` loaded an unfiltered list with offset = emails.length;
    // subsequent pages must continue from that same unfiltered set.
    const activeInboxFilter =
      source.kind === 'mailbox' && !navigationMode ? activeInboxFilterFor(inboxFilter, view) : null;

    const dispatch = (action: ListPagingAction) =>
      set((state) => ({ paging: listPagingReducer(state.paging, action) }));
    dispatch({ type: 'requested' });

    try {
      let moreEmails: Email[];
      let nextCursor: ListPaging['cursor'] = null;
      let filteredHasMore: boolean | null = null;
      if (source.kind === 'query') {
        const page = await api.listThreads(accountId, source.query, view, unreadOnly, paging.cursor, PAGE_SIZE, false);
        moreEmails = withThreadActivity(page.emails, page.threadLatestAt, page.matchRanks);
        nextCursor = page.nextCursor;
      } else if (activeInboxFilter) {
        const raw = await api.getEmails(
          accountId,
          PAGE_SIZE + 1,
          paging.offset,
          mailbox,
          unreadOnly,
          listSort,
          activeInboxFilter.category,
          activeInboxFilter.tagFilter,
        );
        filteredHasMore = raw.length > PAGE_SIZE;
        moreEmails = filteredHasMore ? raw.slice(0, PAGE_SIZE) : raw;
      } else {
        moreEmails = await api.getEmails(accountId, PAGE_SIZE, paging.offset, mailbox, unreadOnly, listSort);
      }

      await useJunkStore.getState().fetchVerdicts(moreEmails.map((e) => e.id));

      // Check if fetch ID changed (account switched during load)
      if (get().currentFetchId !== currentFetchId) {
        dispatch({ type: 'cancelled' });
        return;
      }

      // The next row number counts what the backend delivered, not what was
      // new here: a page of repeats still has to move the list forward.
      const offset = paging.offset + moreEmails.length;
      set((state) => {
        const rows = withoutPendingRemovals(moreEmails, state.pendingRemovals);
        return source.kind === 'query'
          ? {
              emails: appendUniqueEmails(state.emails, rows, threadRowKey),
              paging: listPagingReducer(state.paging, {
                type: 'pageLoaded',
                cursor: lowerCursor(state.paging.cursor, nextCursor),
                offset: 0,
                hasMore: nextCursor !== null,
              }),
            }
          : {
              emails: appendUniqueEmails(state.emails, rows),
              paging: listPagingReducer(state.paging, {
                type: 'pageLoaded',
                cursor: null,
                offset,
                hasMore:
                  filteredHasMore !== null
                    ? filteredHasMore
                    : computeHasMoreAfterPage(offset, moreEmails.length, totalCount),
              }),
            };
      });
    } catch (error) {
      // A failure of the list before this one says nothing about this one.
      if (get().currentFetchId !== currentFetchId) {
        dispatch({ type: 'cancelled' });
        return;
      }
      useLogStore.getState().addLog('error', 'search', `Could not load more emails: ${errorText(error)}`);
      dispatch({ type: 'failed' });
    }
  },

  selectEmail: async (email, focusId, opts) => {
    const requestId = ++threadRequestSeq;
    if (!email) {
      set({ selectedEmail: null, threadEmails: [], focusEmailId: null });
      return;
    }

    if (!email.isRead && opts?.markRead !== false) void get().markAsRead(email.accountId, email.id);

    set({ selectedEmail: email, threadEmails: [], isLoadingThread: true, focusEmailId: focusId ?? null });

    try {
      // Fetch thread metadata and the selected email's body in parallel.
      // The selected email is always expanded first; pre-loading its body avoids
      // a visible spinner on the most important message.
      const [threadEmails, selectedBody] = await Promise.all([
        api.getThread(email.accountId, email.threadId),
        api.getEmailBody(email.accountId, email.id),
      ]);
      if (threadRequestSeq !== requestId) return;
      threadEmails.sort((a, b) => a.timestamp - b.timestamp);
      const withBody = threadEmails.map((e) => (e.id === email.id ? { ...e, body: selectedBody } : e));
      set({ threadEmails: withBody, isLoadingThread: false });
    } catch (error) {
      if (threadRequestSeq !== requestId) return;
      // Fall back to showing just the selected email, but surface the error
      set({ threadEmails: [email], isLoadingThread: false, error: errorText(error) });
    }
  },

  sentRefreshTick: 0,
  bumpSentRefresh: () => set((state) => ({ sentRefreshTick: state.sentRefreshTick + 1 })),
  filterStatsRevision: 0,
  bumpFilterStats: () => set((state) => ({ filterStatsRevision: state.filterStatsRevision + 1 })),

  refreshThread: async (accountId, threadId) => {
    try {
      const fetched = await api.getThread(accountId, threadId);

      set((state) => {
        const next: Partial<EmailStore> = {
          tabs: state.tabs.map((t) =>
            t.type === 'thread' && t.threadId === threadId && t.accountId === accountId
              ? { ...t, threadEmails: mergeThreadRefresh(t.threadEmails, fetched) }
              : t,
          ),
        };
        // Guard against the selection having moved while the fetch was in
        // flight: only replace the selected pane when it still shows this
        // thread.
        if (state.selectedEmail?.threadId === threadId && state.selectedEmail?.accountId === accountId) {
          next.threadEmails = mergeThreadRefresh(state.threadEmails, fetched);
        }
        return next;
      });
    } catch (error) {
      // Non-fatal: the thread simply keeps its current contents.
      console.error('Failed to refresh thread:', error);
    }
  },

  navigateToEmail: async (accountId, emailId) => {
    // The navigation replaces the selection: a thread still loading for the
    // previous one must not land.
    threadRequestSeq++;
    const fetchId = get().currentFetchId + 1;
    set({
      currentFetchId: fetchId,
      isLoading: true,
      isLoadingThread: true,
      emails: [],
      selectedEmail: null,
      threadEmails: [],
      searchQuery: null,
      focusEmailId: emailId,
      navigationMode: true,
      navigationInFlight: true,
      lastInboxFilter: null,
      // The message is placed by its date in the newest-first list.
      listSort: DEFAULT_LIST_SORT,
    });

    try {
      // `accountId` is the email's OWNING account (required by getEmailById /
      // getThread). The surrounding LIST is scoped to the current view: in
      // unified ("All accounts") mode the position and page span every
      // enabled account so the focused email lands in the merged list.
      const listAccountId = isUnifiedMode(useAccountStore.getState().activeAccountId) ? null : accountId;
      const [email, position, totalCount] = await Promise.all([
        api.getEmailById(accountId, emailId),
        api.getEmailInboxPosition(listAccountId, emailId),
        api.getEmailCount(listAccountId),
      ]);

      if (get().currentFetchId !== fetchId) return;

      // Load from offset 0 through the target email so the full list
      // is scrollable from the top. Add a page of buffer below.
      const limit = position + PAGE_SIZE;
      const emails = await api.getEmails(listAccountId, limit, 0);

      if (get().currentFetchId !== fetchId) return;

      if (!email.isRead) void get().markAsRead(email.accountId, email.id);

      const requestId = ++threadRequestSeq;
      set({
        emails,
        totalCount,
        isLoading: false,
        paging: listPagingReducer(INITIAL_PAGING, {
          type: 'pageLoaded',
          cursor: null,
          offset: emails.length,
          hasMore: emails.length < totalCount,
        }),
        navigationInFlight: false,
        selectedEmail: email,
        threadEmails: [],
        isLoadingThread: true,
      });

      // Load the thread (with body pre-fetched for the focused email)
      try {
        const [threadEmails, focusedBody] = await Promise.all([
          api.getThread(email.accountId, email.threadId),
          api.getEmailBody(email.accountId, email.id),
        ]);
        if (threadRequestSeq !== requestId) return;
        threadEmails.sort((a, b) => a.timestamp - b.timestamp);
        const withBody = threadEmails.map((e) => (e.id === email.id ? { ...e, body: focusedBody } : e));
        set({ threadEmails: withBody, isLoadingThread: false });
      } catch {
        if (threadRequestSeq !== requestId) return;
        set({ threadEmails: [email], isLoadingThread: false });
      }
    } catch (error) {
      if (get().currentFetchId === fetchId) {
        set({
          error: errorText(error),
          isLoading: false,
          isLoadingThread: false,
          navigationMode: false,
          navigationInFlight: false,
        });
      }
    }
  },

  markAsRead: async (accountId, emailId) => {
    try {
      await api.markAsRead(accountId, emailId);
      set((state) => ({
        emails: state.emails.map((e) => (e.id === emailId ? { ...e, isRead: true } : e)),
        threadEmails: state.threadEmails.map((e) => (e.id === emailId ? { ...e, isRead: true } : e)),
        selectedEmail:
          state.selectedEmail?.id === emailId ? { ...state.selectedEmail, isRead: true } : state.selectedEmail,
        tabs: state.tabs.map((t) =>
          t.type === 'thread'
            ? { ...t, threadEmails: t.threadEmails.map((e) => (e.id === emailId ? { ...e, isRead: true } : e)) }
            : t,
        ),
        threadActionTick: state.threadActionTick + 1,
      }));
    } catch (error) {
      console.error('Failed to mark as read:', error);
    }
  },

  setThreadsRead: (threads, read) =>
    runThreadAction(threads, read ? 'markRead' : 'markUnread', (state, keys) => {
      const patched = applyThreadFlag(state, keys, 'isRead', read);
      if (read || !patched.selectedEmail || !keys.has(keyOf(patched.selectedEmail))) return patched;
      // Leave the thread (as Gmail returns to the list): looking at it again
      // right away would mark it read.
      return { ...patched, selectedEmail: null, threadEmails: [] };
    }),

  setThreadsStarred: (threads, starred) =>
    runThreadAction(threads, starred ? 'star' : 'unstar', (state, keys) =>
      applyThreadFlag(state, keys, 'isStarred', starred),
    ),

  archiveThreads: (threads) =>
    runDeferredThreadAction(threads, 'archive', (state, keys) => ({
      ...state,
      emails: state.emails.map((e) => (keys.has(keyOf(e)) && e.mailbox === 'inbox' ? { ...e, mailbox: 'archive' } : e)),
    })),

  deleteThreads: (threads) => runDeferredThreadAction(threads, 'delete', (state) => state),

  moveEmailsToMailbox: async (accountId, emailIds, target) => {
    if (emailIds.length === 0) return;
    const ids = new Set(emailIds);
    const before = get();
    set((state) => {
      const emails = state.emails.filter((e) => !ids.has(e.id));
      const deselect = state.selectedEmail !== null && ids.has(state.selectedEmail.id);
      return {
        emails,
        totalCount: Math.max(0, state.totalCount - (state.emails.length - emails.length)),
        selectedEmail: deselect ? null : state.selectedEmail,
        threadEmails: deselect ? [] : state.threadEmails,
      };
    });
    let failed: string[];
    let detail = '';
    try {
      const report = await api.moveEmails(accountId, emailIds, target);
      failed = report.failed.map((f) => f.emailId);
      if (report.failed.length > 0) detail = errorText(report.failed[0]);
    } catch (error) {
      failed = emailIds;
      detail = errorText(error);
    }
    if (failed.length < emailIds.length) {
      get().bumpFilterStats();
    }
    if (failed.length === 0) {
      set((state) => ({ threadActionTick: state.threadActionTick + 1 }));
      return;
    }
    const back = new Set(failed);
    set((current) => ({ ...restoreEmails(current, before, back), threadActionTick: current.threadActionTick + 1 }));
    const message = i18n.t('inbox:bulk.moveFailed', { count: back.size, detail });
    useLogStore.getState().addLog('error', 'sync', message);
    useToastStore.getState().addToast({ message });
  },

  fetchSnoozes: async (accountId) => {
    try {
      const records = await api.listThreadSnoozes(accountId);
      set({ snoozes: snoozeMap(records) });
    } catch (error) {
      useLogStore.getState().addLog('error', 'system', i18n.t('inbox:snooze.loadFailed', { detail: errorText(error) }));
    }
  },

  snoozeThreads: async (threads, until) => {
    if (threads.length === 0) return;
    const keys = new Set(threads.map((t) => threadKey(t.accountId, t.threadId)));
    const before = get();
    const now = Math.floor(Date.now() / 1000);
    set((state) => {
      const patched = { ...state, snoozes: withSnoozes(state.snoozes, threads, until, now) };
      return snoozeLeavesList('snooze', state.listScope, Boolean(state.searchQuery?.trim()))
        ? removeThreads(patched, keys)
        : patched;
    });
    let failed: ReadonlySet<string>;
    let detail = '';
    try {
      const report = await api.snoozeThreads(threads, until);
      failed = new Set(report.failed.map((f) => threadKey(f.accountId, f.threadId)));
      if (report.failed.length > 0) detail = errorText(report.failed[0]);
    } catch (error) {
      failed = keys;
      detail = errorText(error);
    }
    if (failed.size > 0) {
      set((current) => ({
        ...restoreThreads(current, before, failed),
        snoozes: withoutSnoozes(current.snoozes, failed),
      }));
    }
    const snoozed = threads.filter((t) => !failed.has(threadKey(t.accountId, t.threadId)));
    const log = useLogStore.getState().addLog;
    const toasts = useToastStore.getState();
    if (snoozed.length > 0) {
      const done = new Set(snoozed.map((t) => threadKey(t.accountId, t.threadId)));
      const message = i18n.t('inbox:snooze.done', {
        count: snoozed.length,
        when: formatSnoozeTime(until),
      });
      log('success', 'system', message);
      const undo = () => {
        void (async () => {
          try {
            await api.unsnoozeThreads(snoozed);
          } catch (error) {
            const text = i18n.t('inbox:snooze.undoFailed', { detail: errorText(error) });
            log('error', 'system', text);
            useToastStore.getState().addToast({ message: text });
            return;
          }
          set((current) => ({
            ...restoreThreads(current, before, done),
            snoozes: withoutSnoozes(current.snoozes, done),
          }));
          log('info', 'system', i18n.t('inbox:snooze.undone', { count: snoozed.length }));
        })();
      };
      // The Undo lasts the archive/delete undo window; with it off, the
      // notice only says when the conversations come back.
      const windowMs = undoWindowMs();
      toasts.addToast(
        windowMs > 0
          ? { message, actionLabel: i18n.t('inbox:undo.action'), durationMs: windowMs, onAction: undo }
          : { message },
      );
    }
    if (failed.size > 0) {
      const message = i18n.t('inbox:snooze.failed', { count: failed.size, detail });
      log('error', 'system', message);
      toasts.addToast({ message });
    }
  },

  unsnoozeThreads: async (threads) => {
    if (threads.length === 0) return;
    const keys = new Set(threads.map((t) => threadKey(t.accountId, t.threadId)));
    const before = get();
    set((state) => {
      const patched = { ...state, snoozes: withoutSnoozes(state.snoozes, keys) };
      return snoozeLeavesList('unsnooze', state.listScope, Boolean(state.searchQuery?.trim()))
        ? removeThreads(patched, keys)
        : patched;
    });
    try {
      await api.unsnoozeThreads(threads);
      useLogStore.getState().addLog('success', 'system', i18n.t('inbox:snooze.unsnoozed', { count: threads.length }));
    } catch (error) {
      set((current) => ({ ...restoreThreads(current, before, keys), snoozes: before.snoozes }));
      const message = i18n.t('inbox:snooze.unsnoozeFailed', { count: threads.length, detail: errorText(error) });
      useLogStore.getState().addLog('error', 'system', message);
      useToastStore.getState().addToast({ message });
    }
  },

  moveThreadsToInbox: (threads) =>
    runThreadAction(threads, 'moveToInbox', (state, keys) => ({
      ...state,
      emails: state.emails.map((e) =>
        keys.has(keyOf(e)) && (e.mailbox === 'archive' || e.mailbox.startsWith('folder:'))
          ? { ...e, mailbox: 'inbox' }
          : e,
      ),
    })),

  markThreadsNotSpam: async (threads) => {
    if (threads.length === 0) return;
    // Gmail keeps a message's id when it leaves Spam, so the junk verdict and
    // chip cached for it would keep it hidden or faded in the inbox: clear
    // them for every message that moved. The open conversation moves too, or
    // its toolbar and banner keep offering an action that already happened.
    const keys = new Set(threads.map((t) => threadKey(t.accountId, t.threadId)));
    const { emails, threadEmails, selectedEmail } = useEmailStore.getState();
    const moved = [...emails, ...threadEmails, ...(selectedEmail ? [selectedEmail] : [])].filter(
      (e) => keys.has(keyOf(e)) && e.mailbox === 'spam',
    );
    const toInbox = (e: Email) => (keys.has(keyOf(e)) && e.mailbox === 'spam' ? { ...e, mailbox: 'inbox' } : e);
    const { before } = applyOptimistic(threads, 'notSpam', (state) => ({
      ...state,
      emails: state.emails.map(toInbox),
      threadEmails: state.threadEmails.map(toInbox),
      selectedEmail: state.selectedEmail ? toInbox(state.selectedEmail) : null,
    }));
    const failed = await commitThreadAction(threads, 'notSpam', before);
    const done = moved.filter((e) => !failed.has(keyOf(e))).map((e) => e.id);
    if (done.length > 0) useJunkStore.getState().markNotJunkLocally([...new Set(done)]);
  },

  deleteThreadMessage: async (email) => {
    const setPending = (pending: boolean) =>
      set((state) => {
        const next = new Set(state.pendingMessageRemovals);
        if (pending) next.add(email.id);
        else next.delete(email.id);
        return { pendingMessageRemovals: next };
      });
    const commit = async () => {
      try {
        await api.deleteEmail(email.accountId, email.id);
      } catch (error) {
        // Gone from the account already: as good as deleted.
        if (!(isAppErrorPayload(error) && error.code === 'not_found')) {
          setPending(false);
          const message = i18n.t('inbox:threadActions.failed.deleteMessage', { detail: errorText(error) });
          useLogStore.getState().addLog('error', 'sync', message);
          useToastStore.getState().addToast({ message });
          return;
        }
      }
      // It stays hidden: deleted now, though a snapshot taken before (an
      // Undo of the whole conversation) or a failed refresh still holds it.
      await get().refreshThread(email.accountId, email.threadId);
      // The list row may have been this message: refetch the list, and keep
      // the conversation selected through its latest remaining message.
      set((state) =>
        state.selectedEmail?.id === email.id
          ? {
              selectedEmail:
                withoutPendingMessages(state.threadEmails, state.pendingMessageRemovals).slice(-1)[0] ?? null,
            }
          : {},
      );
      get().bumpSentRefresh();
      get().bumpFilterStats();
    };
    setPending(true);
    const windowMs = undoWindowMs();
    if (windowMs === 0) return commit();
    await scheduleUndoable({
      windowMs,
      done: i18n.t('inbox:undo.done.deleteMessage'),
      undone: i18n.t('inbox:undo.undone.deleteMessage'),
      commit,
      undo: () => setPending(false),
    });
  },

  moveEmail: async (accountId, emailId, targetMailbox) => {
    await api.moveEmail(accountId, emailId, targetMailbox);
    // The email left its current mailbox — drop it from every visible slice;
    // the target folder view picks it up on its next fetch.
    set((state) => removeEmailFromSlices(state, emailId));
    get().bumpFilterStats();
  },

  updateEmail: (updated) => {
    set((state) => ({
      emails: state.emails.map((e) => (e.id === updated.id ? updated : e)),
      threadEmails: state.threadEmails.map((e) => (e.id === updated.id ? updated : e)),
      selectedEmail: state.selectedEmail?.id === updated.id ? updated : state.selectedEmail,
      tabs: state.tabs.map((t) =>
        t.type === 'thread'
          ? { ...t, threadEmails: t.threadEmails.map((e) => (e.id === updated.id ? updated : e)) }
          : t,
      ),
    }));
  },

  setSearchQuery: (query) => set({ searchQuery: query }),
  clearSearchQuery: () => set({ searchQuery: null }),

  clearError: () => set({ error: null }),

  resetForAccount: (accountKey) => {
    if (get().resetAccountKey === accountKey) return;
    get().reset();
    set({ resetAccountKey: accountKey });
  },

  reset: () => {
    // Invalidate the thread loads still in flight: none of them belongs to
    // what comes after the reset (typically another account). `currentFetchId`
    // is deliberately left alone — the list fetch for the new account is
    // usually already in flight when the account effect resets the store, and
    // any older list fetch is superseded by it.
    threadRequestSeq++;
    tabLoadIds.clear();
    set({
      resetAccountKey: null,
      emails: [],
      selectedEmail: null,
      threadEmails: [],
      isLoading: false,
      paging: INITIAL_PAGING,
      listError: null,
      isLoadingThread: false,
      totalCount: 0,
      error: null,
      searchQuery: null,
      focusEmailId: null,
      navigationMode: false,
      navigationInFlight: false,
      tabs: [],
      activeTabId: null,
      pendingChatDraft: null,
      sentRefreshTick: 0,
      filterStatsRevision: 0,
      listScope: 'inbox',
      snoozes: new Map<string, ThreadSnooze>(),
    });
  },
}));

/**
 * Merge a refresh into a list with a query. The newest refresh wins, and a
 * refresh that outlived its list lands nowhere; its failure is the log's, since
 * the rows on screen are still good.
 */
async function refreshQueryList(
  accountId: string | null,
  query: string,
  view: MailboxView,
  unreadOnly: boolean,
): Promise<void> {
  const { isLoading, emails, paging, currentFetchId } = useEmailStore.getState();
  // The first page is on its way, or it failed and waits for Retry.
  if (isLoading || (paging.status === 'failed' && emails.length === 0)) return;
  const requestId = ++refreshRequestSeq;
  try {
    const limit = refetchLimit(emails.length);
    const page = await api.listThreads(accountId, query, view, unreadOnly, null, limit, false);
    const head = withThreadActivity(page.emails, page.threadLatestAt, page.matchRanks);
    void useEmailStore.getState().fetchSnoozes(accountId);
    await useJunkStore.getState().fetchVerdicts(head.map((e) => e.id));
    if (refreshRequestSeq !== requestId || useEmailStore.getState().currentFetchId !== currentFetchId) return;
    useEmailStore.setState((state) => {
      const merged = mergeHead(state.emails, state.paging.cursor, {
        emails: withoutPendingRemovals(head, state.pendingRemovals),
        nextCursor: page.nextCursor,
      });
      return {
        emails: merged.emails,
        totalCount: merged.emails.length,
        paging: listPagingReducer(state.paging, { type: 'refreshed', cursor: merged.cursor }),
      };
    });
  } catch (error) {
    useLogStore.getState().addLog('error', 'system', `Could not refresh the list: ${errorText(error)}`);
  }
}

/** The archive/delete actions inside their undo window (see `archiveThreads`). */
export const pendingThreadActions = createPendingActionQueue({
  onError: (error) => useLogStore.getState().addLog('error', 'sync', errorText(error)),
});

/** Pure: drop the rows of conversations waiting out an undo window. */
export function withoutPendingRemovals(emails: Email[], pending: ReadonlySet<string>): Email[] {
  return pending.size === 0 ? emails : emails.filter((e) => !pending.has(keyOf(e)));
}

/** Pure: hide the messages deleted one by one (`pendingMessageRemovals`). */
export function withoutPendingMessages(emails: Email[], pending: ReadonlySet<string>): Email[] {
  return pending.size === 0 ? emails : emails.filter((e) => !pending.has(e.id));
}

/** Pure: put back the rows with ids in `ids` from `before`, in their old place
 *  (the per-message counterpart of `restoreThreads`). */
export function restoreEmails<S extends ThreadSlices>(current: S, before: S, ids: ReadonlySet<string>): S {
  const keys = new Set(before.emails.filter((e) => ids.has(e.id)).map(keyOf));
  const restored = restoreThreads(current, before, keys);
  // restoreThreads works per conversation; keep only the requested messages
  // of those conversations, plus whatever of them was still in the list.
  const now = new Set(current.emails.map((e) => e.id));
  const emails = restored.emails.filter((e) => ids.has(e.id) || now.has(e.id));
  return {
    ...restored,
    emails,
    totalCount: Math.max(0, current.totalCount + (emails.length - current.emails.length)),
  };
}

/**
 * Shared body of the thread actions: optimistic `patch` (plus removal from a
 * list the threads no longer belong to), the backend call, then rollback of
 * whatever failed, with a log line and one toast.
 */
async function runThreadAction(
  threads: ThreadRef[],
  action: ThreadAction,
  patch: (state: EmailStore, keys: ReadonlySet<string>) => EmailStore,
): Promise<void> {
  if (threads.length === 0) return;
  const { before } = applyOptimistic(threads, action, patch);
  await commitThreadAction(threads, action, before);
}

function applyOptimistic(
  threads: ThreadRef[],
  action: ThreadAction,
  patch: (state: EmailStore, keys: ReadonlySet<string>) => EmailStore,
): { keys: ReadonlySet<string>; before: EmailStore; leaves: boolean } {
  const keys = new Set(threads.map((t) => threadKey(t.accountId, t.threadId)));
  const before = useEmailStore.getState();
  const patched = patch(before, keys);
  const leaves = leavesList(action, before.listScope, Boolean(before.searchQuery?.trim()));
  useEmailStore.setState(leaves ? removeThreads(patched, keys) : patched);
  return { keys, before, leaves };
}

/** Returns the conversations that could not be changed (rolled back). */
async function commitThreadAction(
  threads: ThreadRef[],
  action: ThreadAction,
  before: EmailStore,
): Promise<ReadonlySet<string>> {
  const keys = new Set(threads.map((t) => threadKey(t.accountId, t.threadId)));
  let failed: ReadonlySet<string>;
  let detail: string;
  try {
    const report = await api.applyThreadAction(threads, action);
    failed = new Set(report.failed.map((f) => threadKey(f.accountId, f.threadId)));
    detail = report.failed.length > 0 ? errorText(report.failed[0]) : '';
  } catch (error) {
    failed = keys;
    detail = errorText(error);
  }
  if (failed.size < threads.length && (action === 'delete' || action === 'notSpam' || action === 'moveToInbox')) {
    useEmailStore.getState().bumpFilterStats();
  }
  if (failed.size === 0) {
    useEmailStore.setState((state) => ({ threadActionTick: state.threadActionTick + 1 }));
    return failed;
  }

  useEmailStore.setState((current) => ({
    ...restoreThreads(current, before, failed),
    threadActionTick: current.threadActionTick + 1,
  }));
  const message = i18n.t(`inbox:threadActions.failed.${action}`, { count: failed.size, detail });
  useLogStore.getState().addLog('error', 'sync', message);
  useToastStore.getState().addToast({ message });
  return failed;
}

function setPendingRemovals(keys: ReadonlySet<string>, pending: boolean): void {
  useEmailStore.setState((state) => {
    const next = new Set(state.pendingRemovals);
    for (const k of keys) {
      if (pending) next.add(k);
      else next.delete(k);
    }
    return { pendingRemovals: next };
  });
}

/**
 * Archive/delete: the optimistic change now, the backend call when the undo
 * window closes, and a toast — lasting the window — whose Undo restores the
 * rows without a provider round trip. With the window off (Settings), the
 * backend call at once and no toast. Resolves once the action committed or
 * was undone.
 */
async function runDeferredThreadAction(
  threads: ThreadRef[],
  action: 'archive' | 'delete',
  patch: (state: EmailStore, keys: ReadonlySet<string>) => EmailStore,
): Promise<void> {
  if (threads.length === 0) return;
  const windowMs = undoWindowMs();
  if (windowMs === 0) return runThreadAction(threads, action, patch);
  // Scheduling commits whatever was pending (one undo at a time). Snapshots
  // stay independent: a rollback or undo only restores its own threads.
  const { keys, before, leaves } = applyOptimistic(threads, action, patch);
  if (leaves) setPendingRemovals(keys, true);
  await scheduleUndoable({
    windowMs,
    done: i18n.t(`inbox:undo.done.${action}`, { count: threads.length }),
    undone: i18n.t(`inbox:undo.undone.${action}`, { count: threads.length }),
    commit: async () => {
      try {
        await commitThreadAction(threads, action, before);
      } finally {
        if (leaves) setPendingRemovals(keys, false);
      }
    },
    undo: () => {
      if (leaves) setPendingRemovals(keys, false);
      useEmailStore.setState((current) => restoreThreads(current, before, keys));
    },
  });
}

/**
 * Put an action in the undo queue (one at a time: scheduling commits whatever
 * was pending) with a toast lasting the window. `commit` runs when the window
 * closes and dismisses the toast; the toast's Undo runs `undo` instead and
 * logs `undone`. Resolves once the action committed or was undone.
 */
async function scheduleUndoable(action: {
  windowMs: number;
  done: string;
  undone: string;
  commit: () => Promise<void>;
  undo: () => void;
}): Promise<void> {
  const toasts = useToastStore.getState();
  let toastId: number | null = null;
  const id = pendingThreadActions.schedule(
    {
      commit: async () => {
        if (toastId !== null) toasts.dismissToast(toastId);
        await action.commit();
      },
      undo: () => {
        action.undo();
        useLogStore.getState().addLog('info', 'sync', action.undone);
      },
    },
    action.windowMs,
  );
  toastId = toasts.addToast({
    message: action.done,
    actionLabel: i18n.t('inbox:undo.action'),
    onAction: () => pendingThreadActions.undo(id),
    durationMs: action.windowMs,
  });
  await pendingThreadActions.settled(id);
}
