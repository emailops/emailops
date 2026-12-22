import { getVersion } from '@tauri-apps/api/app';
import { invoke } from '@tauri-apps/api/core';
import { arch as osArch, platform as osPlatform, version as osVersion } from '@tauri-apps/plugin-os';
import type { CalendarDeleteScope, CalendarRecurrence } from '@/lib/calendarEvent';
import type { ListSort } from '@/lib/listColumns';
import type {
  Account,
  AccountColor,
  AccountDashboard,
  AccountSentCount,
  AccountSettings,
  AccountSignature,
  AiConfig,
  AiModelInfo,
  AiProviderActivity,
  AiUsageSummary,
  AiWorkKind,
  AllQueuesState,
  Attachment,
  AttachmentRule,
  AttachmentRuleSuggestion,
  BackfillStatus,
  BlockedSender,
  BulkDownloadSummary,
  Calendar,
  CalendarEvent,
  CalendarFeed,
  CalendarInvite,
  CatalogModel,
  ChatConversation,
  ChatDraftContext,
  ChatMessage,
  ChatModelStatus,
  ChatStarter,
  ClassificationConfig,
  ClassificationRule,
  CompanyContactsGroup,
  Contact,
  ContactDetail,
  ContactsPage,
  ContactsQuery,
  CreateLensInput,
  CreatePendingTaskRequest,
  DocFolder,
  DocKind,
  DocVersion,
  Draft,
  DraftAttachment,
  Email,
  EmailAttachmentMeta,
  EmailCategory,
  EmailTag,
  EmailWindow,
  EmbeddingsConfig,
  FilteredEmailsResult,
  FilterSuggestion,
  IcsImportPreview,
  IcsImportSummary,
  InboxTabCountQuery,
  InboxTagFilter,
  InviteResponseOutcome,
  JunkConfig,
  JunkStats,
  JunkVerdict,
  Lens,
  LensChart,
  LensChartBucket,
  LensColumnFilter,
  LensColumnValueCount,
  LensPreviewRow,
  LensRowsPage,
  LensRunFailure,
  LensRunHandle,
  LensRunHistoryEntry,
  LensRunKind,
  LensSchema,
  LensScope,
  LensScopeSample,
  LensSortSpec,
  LensStatus,
  LensSummary,
  LensTemplate,
  LocalModel,
  MemoryConfig,
  MemoryCountsSummary,
  MemoryFact,
  PendingTask,
  QuickFilterStats,
  RefreshServerTotalResponse,
  ResearchEstimate,
  RsvpChoice,
  SendChatResponse,
  SenderMoveReport,
  SenderStatus,
  SharedDoc,
  SignatureInput,
  SignatureInspection,
  SmartFilterPref,
  SmartFilterSuggestion,
  StorageStats,
  SyncStatus,
  TagFilterType,
  TagPriority,
  TagStat,
  TaskConfig,
  TaskCountsSummary,
  ThreadCursor,
  ThreadMessageText,
  ThreadParticipants,
  ThreadState,
  UnsubscribeKind,
  UpdateLensInput,
  VirtualCategory,
} from '@/types';

// Window management
export async function showMainWindow(): Promise<void> {
  return invoke('show_main_window');
}

// Account commands
export async function addAccount(provider: 'gmail' | 'outlook', syncFromTimestamp?: number | null): Promise<Account> {
  return invoke('add_account', { provider, syncFromTimestamp });
}

/** How an IMAP account's SMTP connection is secured (`SmtpSecurity` in
 *  `src-tauri/src/sync/imap.rs`). `auto` is the port rule: 465 = SSL/TLS,
 *  any other port = STARTTLS. Every TLS mode verifies the server's name. */
export type SmtpSecurity = 'auto' | 'tls' | 'starttls' | 'unencrypted';

export interface ImapAccountConfig {
  /** The account's own address: the `From` on outgoing mail, and what every
   *  "is this me?" comparison keys on. Not necessarily the server login. */
  email: string;
  host: string;
  port: number;
  username: string;
  password: string;
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: SmtpSecurity;
  /** Whether SMTP logs in with the username and password. Never with `unencrypted`. */
  smtpAuth: boolean;
  displayName?: string;
  syncFromTimestamp?: number | null;
}

export async function testImapConnection(
  config: Omit<ImapAccountConfig, 'displayName' | 'syncFromTimestamp' | 'email'>,
): Promise<void> {
  return invoke('test_imap_connection', {
    host: config.host,
    port: config.port,
    username: config.username,
    password: config.password,
    smtpHost: config.smtpHost,
    smtpPort: config.smtpPort,
    smtpSecurity: config.smtpSecurity,
    smtpAuth: config.smtpAuth,
  });
}

export async function addImapAccount(config: ImapAccountConfig): Promise<Account> {
  return invoke('add_imap_account', {
    email: config.email,
    host: config.host,
    port: config.port,
    username: config.username,
    password: config.password,
    smtpHost: config.smtpHost,
    smtpPort: config.smtpPort,
    smtpSecurity: config.smtpSecurity,
    smtpAuth: config.smtpAuth,
    displayName: config.displayName ?? null,
    syncFromTimestamp: config.syncFromTimestamp ?? null,
  });
}

export interface ImapCredentialsView {
  host: string;
  port: number;
  username: string;
  password: string;
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: SmtpSecurity;
  smtpAuth: boolean;
}

/** Server settings for the re-auth dialog.
 *
 *  Deliberately carries NO password — only `hasPassword`. The stored secret is
 *  never sent to the webview (it would sit in the same renderer that displays
 *  untrusted email HTML); saving with an empty password reuses it instead.
 *
 *  The server fields come back populated from the DB mirror even when the
 *  keychain entry is missing *or* unreadable. `keychainError` is set only in the
 *  unreadable case, so the dialog can explain why rather than implying the user
 *  never saved a password. */
export interface ImapSettingsForEdit extends Omit<ImapCredentialsView, 'password'> {
  hasPassword: boolean;
  keychainError: string | null;
}

export async function getImapSettings(accountId: string): Promise<ImapSettingsForEdit> {
  return invoke('get_imap_settings', { accountId });
}

/** Cached connectivity probe result. The frontend uses this to seed its
 *  initial online state; live updates arrive via the `app-connectivity-changed`
 *  Tauri event. */
export async function isOnline(): Promise<boolean> {
  return invoke('is_online');
}

/** Ask the backend to check the connection now; the result arrives as an
 *  `app-connectivity-changed` event. */
export async function recheckConnectivity(): Promise<void> {
  return invoke('recheck_connectivity');
}

/** Save IMAP settings. An empty `password` means "keep the stored one" — the
 *  dialog never receives the current password, so it cannot echo it back. */
export async function updateImapCredentials(accountId: string, credentials: ImapCredentialsView): Promise<void> {
  return invoke('update_imap_credentials', {
    accountId,
    host: credentials.host,
    port: credentials.port,
    username: credentials.username,
    password: credentials.password,
    smtpHost: credentials.smtpHost,
    smtpPort: credentials.smtpPort,
    smtpSecurity: credentials.smtpSecurity,
    smtpAuth: credentials.smtpAuth,
  });
}

export async function listAccounts(): Promise<Account[]> {
  return invoke('list_accounts');
}

export async function removeAccount(accountId: string): Promise<void> {
  return invoke('remove_account', { accountId });
}

export async function reauthenticateAccount(accountId: string): Promise<void> {
  return invoke('reauthenticate_account', { accountId });
}

export async function reorderAccounts(accountIds: string[]): Promise<void> {
  return invoke('reorder_accounts', { accountIds });
}

/** Sent mail stored per account; Compose orders its From list by it. */
export async function getSentCounts(): Promise<AccountSentCount[]> {
  return invoke('get_sent_counts');
}

export async function setAccountEnabled(accountId: string, enabled: boolean): Promise<void> {
  return invoke('set_account_enabled', { accountId, enabled });
}

export async function updateAccountSyncFrom(accountId: string, syncFromTimestamp?: number | null): Promise<Account> {
  return invoke('update_account_sync_from', { accountId, syncFromTimestamp });
}

/** Rename an account. The name is the sender name on mail sent from it; a
 *  blank name falls back to the address. */
export async function updateAccountName(accountId: string, name: string): Promise<Account> {
  return invoke('update_account_name', { accountId, name });
}

export async function setAccountColor(accountId: string, color: AccountColor): Promise<Account> {
  return invoke('set_account_color', { accountId, color });
}

export async function getAccountSettings(accountId: string): Promise<AccountSettings> {
  return invoke('get_account_settings', { accountId });
}

export async function setAccountSettings(accountId: string, settings: AccountSettings): Promise<void> {
  return invoke('set_account_settings', { accountId, settings });
}

/** The account's email signature (defaults when it never saved one). */
export async function getAccountSignature(accountId: string): Promise<AccountSignature> {
  return invoke('get_account_signature', { accountId });
}

/** Save the account's signature; the backend sanitizes the HTML and returns what it stored. */
export async function saveAccountSignature(accountId: string, signature: SignatureInput): Promise<AccountSignature> {
  return invoke('save_account_signature', { accountId, signature });
}

export async function inspectSignatureHtml(html: string): Promise<SignatureInspection> {
  return invoke('inspect_signature_html', { html });
}

/** The signature Gmail's own client uses for this account, sanitized and not
 *  saved. `null` when the provider keeps none (Outlook, IMAP) or none is set. */
export async function importProviderSignature(accountId: string): Promise<string | null> {
  return invoke('import_provider_signature', { accountId });
}

/** Inbox category tabs to show for the given account. Provider-aware:
 *  Gmail returns the user's opt-in list, Outlook returns the fixed
 *  focused/other pair, IMAP returns []. */
export async function getAvailableCategories(accountId: string): Promise<string[]> {
  return invoke('get_available_categories', { accountId });
}

// Email commands
/** `folder:<serverPath>` addresses one custom IMAP folder. `archive` is mail
 *  taken out of the inbox (Gmail/Outlook; IMAP files it in its archive
 *  folder, a `folder:` view); `starred` lists starred mail wherever it is;
 *  `snoozed` lists snoozed conversations, soonest wake first. */
export type MailboxView =
  | 'inbox'
  | 'sent'
  | 'spam'
  | 'deleted'
  | 'archive'
  | 'starred'
  | 'snoozed'
  | `folder:${string}`;

/** A custom IMAP folder discovered on the server, as stored by sync. */
export interface Folder {
  id: string;
  accountId: string;
  /** Raw IMAP wire name — build the MailboxView as `folder:${serverPath}`. */
  serverPath: string;
  /** Decoded UTF-8 path for display. */
  displayName: string;
  role: string;
  delimiter: string | null;
}

/** `accountId: null` selects the unified ("All accounts") view — emails
 *  merged across every enabled account. `unreadOnly` lists only unread rows
 *  (in a thread view, conversations with any unread message). `sort` orders
 *  the whole list (omitted: newest first); the Snoozed view ignores it. */
export async function getEmails(
  accountId: string | null,
  limit?: number,
  offset?: number,
  mailbox?: MailboxView,
  unreadOnly?: boolean,
  sort?: ListSort,
  category?: EmailCategory | null,
  tagFilter?: InboxTagFilter | null,
): Promise<Email[]> {
  return invoke('get_emails', {
    accountId,
    limit,
    offset,
    mailbox,
    category: category ?? undefined,
    tagFilter: tagFilter ?? undefined,
    unreadOnly,
    sortBy: sort?.key,
    sortDir: sort?.dir,
  });
}

/** Load user-configured virtual inbox categories (returns built-in defaults when not yet saved). */
export async function getVirtualCategories(): Promise<VirtualCategory[]> {
  return invoke('get_virtual_categories');
}

/** Validate and persist the list of virtual inbox categories. */
export async function saveVirtualCategories(categories: VirtualCategory[]): Promise<VirtualCategory[]> {
  return invoke('save_virtual_categories', { categories });
}

/** Restore the built-in default virtual inbox categories (explicit recovery from corrupt config). */
export async function resetVirtualCategories(): Promise<VirtualCategory[]> {
  return invoke('reset_virtual_categories');
}

/** Autocomplete observed tag values (e.g. `company`) matching `prefix`, optionally scoped to `accountIds`. */
export async function autocompleteTagValues(
  tagType: TagFilterType,
  prefix: string,
  accountIds?: string[],
  limit?: number,
): Promise<string[]> {
  return invoke('autocomplete_tag_values', {
    tagType,
    prefix,
    accountIds: accountIds && accountIds.length > 0 ? accountIds : undefined,
    limit,
  });
}

/** Compute capped (`99+` -> `100`) unread thread counts per visible inbox tab in one DB call. */
export async function getInboxTabUnreadCounts(
  accountId: string | null,
  tabs: InboxTabCountQuery[],
): Promise<Record<string, number>> {
  return invoke('get_inbox_tab_unread_counts', { accountId, tabs });
}

/** Custom folders of one account, sorted by display name. Empty for
 *  Gmail/Outlook accounts (folder sync is IMAP-only). */
export async function getFolders(accountId: string): Promise<Folder[]> {
  return invoke('get_folders', { accountId });
}

/** Create a custom folder on the mail server (IMAP accounts only). `name` is
 *  a single path segment; placement and wire encoding are backend concerns. */
export async function createFolder(accountId: string, name: string): Promise<Folder> {
  return invoke('create_folder', { accountId, name });
}

/** Rename a custom folder on the mail server (IMAP accounts only). Local
 *  emails, tags and sync state migrate with it — nothing re-downloads. */
export async function renameFolder(accountId: string, folderId: string, newName: string): Promise<Folder> {
  return invoke('rename_folder', { accountId, folderId, newName });
}

/** Delete a custom folder on the mail server (IMAP accounts only). Its
 *  messages are removed on the server and locally — irreversible. */
export async function deleteFolder(accountId: string, folderId: string): Promise<void> {
  return invoke('delete_folder', { accountId, folderId });
}

/** Move an email between the inbox and a custom folder (IMAP accounts only).
 *  `targetMailbox` is `'inbox'` or `` `folder:${serverPath}` ``. */
export async function moveEmail(accountId: string, emailId: string, targetMailbox: MailboxView): Promise<void> {
  return invoke('move_email', { accountId, emailId, targetMailbox });
}

/** A message a bulk move could not move (`AppError` wire shape). Mirrors the
 *  Rust `MoveFailure` in `services/emails/folders.rs`. */
export interface MoveFailure {
  emailId: string;
  code: string;
  params: Record<string, string>;
  message: string;
}

/** Every id not listed in `failed` was moved. */
export interface MoveReport {
  failed: MoveFailure[];
}

/** Move several messages of one IMAP account to the inbox or a custom folder
 *  in one call. Never rejects for a per-message failure. */
export async function moveEmails(
  accountId: string,
  emailIds: string[],
  targetMailbox: MailboxView,
): Promise<MoveReport> {
  return invoke('move_emails', { accountId, emailIds, targetMailbox });
}

export async function getThread(accountId: string, threadId: string): Promise<Email[]> {
  return invoke('get_thread', { accountId, threadId });
}

/** Email id → the `Reply-To` addresses a reply to that message goes to
 *  instead of its sender; messages without one are left out. */
export async function getThreadReplyTo(accountId: string, threadId: string): Promise<Record<string, string[]>> {
  return invoke('get_thread_reply_to', { accountId, threadId });
}

/** Each message of a thread with what it adds to it, oldest first. */
export async function getThreadNewContent(accountId: string, threadId: string): Promise<ThreadMessageText[]> {
  return invoke('get_thread_new_content', { accountId, threadId });
}

/** A whole thread as Markdown, never cut: what "Copy to Markdown" puts on the clipboard. */
export async function getThreadMarkdown(accountId: string, threadId: string, nameless: boolean): Promise<string> {
  return invoke('get_thread_markdown', { accountId, threadId, nameless });
}

/** One message's whole body as plain text, quotes included: what forwarding it alone carries. */
export async function getEmailText(accountId: string, emailId: string): Promise<string> {
  return invoke('get_email_text', { accountId, emailId });
}

export async function getEmailBody(accountId: string, emailId: string): Promise<string> {
  return invoke('get_email_body', { accountId, emailId });
}

export async function markAsRead(accountId: string, emailId: string): Promise<void> {
  return invoke('mark_as_read', { accountId, emailId });
}

/** One conversation of one account — thread ids are only unique per account.
 *  Mirrors `ThreadRef` in `src-tauri/src/services/emails/thread_actions.rs`. */
export interface ThreadRef {
  accountId: string;
  threadId: string;
}

/** Thread-level mailbox actions, pushed to the provider (Gmail labels, Graph,
 *  IMAP flags/moves). Mirrors the Rust `ThreadAction`. */
export type ThreadAction =
  | 'markRead'
  | 'markUnread'
  | 'star'
  | 'unstar'
  | 'archive'
  | 'moveToInbox'
  | 'notSpam'
  | 'delete';

/** A thread an action could not be applied to; `code`/`params`/`message` are
 *  the `AppError` wire shape, so `errorText(failure)` renders it. */
export interface ThreadActionFailure {
  accountId: string;
  threadId: string;
  code: string;
  params: Record<string, string>;
  message: string;
}

/** Every thread not listed in `failed` was applied. */
export interface ThreadActionReport {
  failed: ThreadActionFailure[];
}

/** Apply `action` to one or many threads. Never rejects for a per-thread
 *  failure — those come back in the report so the caller can roll back
 *  exactly the threads that failed. */
export async function applyThreadAction(threads: ThreadRef[], action: ThreadAction): Promise<ThreadActionReport> {
  return invoke('apply_thread_action', { threads, action });
}

/** A snoozed conversation (local state). `wokeAt` is null while it is hidden
 *  from the inbox, and the wake time once it came back (the inbox then sorts
 *  it by that time). Times are unix seconds. Mirrors the Rust `ThreadSnooze`. */
export interface ThreadSnooze {
  accountId: string;
  threadId: string;
  snoozedUntil: number;
  createdAt: number;
  wokeAt: number | null;
}

/** Hide conversations from the inbox until `until` (unix seconds, in the
 *  future). The report lists conversations that no longer exist. */
export async function snoozeThreads(threads: ThreadRef[], until: number): Promise<ThreadActionReport> {
  return invoke('snooze_threads', { threads, until });
}

/** Bring snoozed conversations back to the inbox now. */
export async function unsnoozeThreads(threads: ThreadRef[]): Promise<void> {
  return invoke('unsnooze_threads', { threads });
}

/** Snooze records of one account, or of every enabled account (`null`). */
export async function listThreadSnoozes(accountId: string | null): Promise<ThreadSnooze[]> {
  return invoke('list_thread_snoozes', { accountId: accountId ?? undefined });
}

// ── Outbox: undo send and scheduled send ────────────────────────────────────

/** A composed message as the outbox stores it (mirrors Rust `OutgoingMessage`).
 *  `replyToEmailId` set = a reply (threaded on that message); unset = a new
 *  message, forwards included. */
export interface OutgoingMessage {
  accountId: string;
  replyToEmailId?: string | null;
  to: string[];
  cc: string[];
  bcc?: string[];
  /** For a reply, empty = the parent's subject ("Re: …"). */
  subject: string;
  /** Plain-text body. */
  body: string;
  bodyHtml?: string | null;
  inlineImages: EmailAttachment[];
  attachments: EmailAttachment[];
}

/** When a queued message goes out: after the undo window, or at `sendAt`
 *  (unix seconds). */
export type OutboxSchedule = { type: 'undo'; delaySecs: number } | { type: 'at'; sendAt: number };

export type OutboxStatus = 'scheduled' | 'sending' | 'sent' | 'failed' | 'cancelled';

/** One outbox row (mirrors Rust `OutboxEntry`); times are unix seconds. */
export interface OutboxEntry {
  id: string;
  accountId: string;
  kind: 'new' | 'reply';
  replyToEmailId: string | null;
  origin: 'undo' | 'scheduled';
  toAddresses: string[];
  ccAddresses: string[];
  subject: string;
  attachmentCount: number;
  sendAt: number;
  status: OutboxStatus;
  attempts: number;
  lastError: string | null;
  /** `interrupted`: the app stopped mid-send — it may or may not have gone out. */
  failureKind: 'error' | 'interrupted' | null;
  createdAt: number;
}

/** Payload of the `outbox-updated` event. */
export interface OutboxUpdated {
  sent: { id: string; accountId: string; threadId: string | null }[];
  failed: { id: string; accountId: string; interrupted: boolean; message: string }[];
}

/** Queue a message for undo send or scheduled send. `draftId` is the
 *  composer's saved draft: it leaves Drafts once the message is queued. */
export async function queueOutgoingEmail(
  message: OutgoingMessage,
  schedule: OutboxSchedule,
  draftId?: string,
): Promise<OutboxEntry> {
  return invoke('queue_outgoing_email', { message, schedule, draftId });
}

/** Take a waiting or failed message of `accountId` back (undo / edit /
 *  delete). Fails with code `outbox_not_pending` once it is being sent, and
 *  `not_found` for a message of another account. */
export async function cancelOutboxMessage(accountId: string, id: string): Promise<OutgoingMessage> {
  return invoke('cancel_outbox_message', { accountId, id });
}

/** Send a waiting message of `accountId` now, or retry a failed one. */
export async function sendOutboxMessageNow(accountId: string, id: string): Promise<void> {
  return invoke('send_outbox_message_now', { accountId, id });
}

/** Waiting and failed messages of one account, or every enabled one (`null`). */
export async function listOutbox(accountId: string | null): Promise<OutboxEntry[]> {
  return invoke('list_outbox', { accountId: accountId ?? undefined });
}

export async function sendReply(
  emailId: string,
  body: string,
  fromAccountId?: string,
  toEmails?: string[],
  ccEmails?: string[],
  bodyHtml?: string,
  inlineImages?: EmailAttachment[],
  attachments?: EmailAttachment[],
  bccEmails?: string[],
  /** Unset replies to the parent's subject. */
  subject?: string,
): Promise<void> {
  return invoke('send_reply', {
    emailId,
    body,
    fromAccountId,
    toEmails,
    ccEmails,
    bccEmails,
    subject,
    bodyHtml,
    inlineImages,
    attachments,
  });
}

export interface EmailAttachment {
  filename: string;
  mimeType: string;
  /** Base64-encoded file content */
  data: string;
  /** Required for inline images so the HTML body can reference them via cid:<contentId>. */
  contentId?: string;
  /** Marks the attachment as `Content-Disposition: inline` rather than `attachment`. */
  isInline?: boolean;
}

export async function sendNewEmail(
  accountId: string,
  toEmails: string[],
  ccEmails: string[],
  subject: string,
  body: string,
  attachments?: EmailAttachment[],
  bodyHtml?: string,
  inlineImages?: EmailAttachment[],
  bccEmails?: string[],
): Promise<void> {
  return invoke('send_new_email', {
    accountId,
    toEmails,
    ccEmails,
    bccEmails,
    subject,
    body,
    attachments,
    bodyHtml,
    inlineImages,
  });
}

export interface RecipientSuggestion {
  email: string;
  name: string;
  domainMatch: boolean;
}

export async function autocompleteRecipients(
  accountId: string,
  prefix: string,
  contextDomain?: string,
  limit?: number,
): Promise<RecipientSuggestion[]> {
  return invoke('autocomplete_recipients', { accountId, prefix, contextDomain, limit });
}

export async function deleteEmail(accountId: string, emailId: string): Promise<void> {
  return invoke('delete_email', { accountId, emailId });
}

/**
 * Delete messages of one account's Trash or Spam forever, in the background;
 * `emailIds: null` empties the whole folder. Resolves once the run is queued:
 * progress and the outcome arrive as `delete-forever-progress` and
 * `delete-forever-finished`, tagged with `runId`.
 */
export async function deleteForever(
  accountId: string,
  folder: 'trash' | 'spam',
  emailIds: string[] | null,
  runId: string,
): Promise<void> {
  return invoke('delete_forever', { accountId, folder, emailIds, runId });
}

/** Stop a `deleteForever` run before its next batch. */
export async function cancelDeleteForever(runId: string): Promise<void> {
  return invoke('cancel_delete_forever', { runId });
}

/**
 * Past thread used as precedent in an AI-generated draft. Surfaced in the
 * reply panel so the user can audit what the model was grounded on.
 */
export interface DraftSource {
  emailId: string;
  threadId: string;
  subject: string;
  sender: string;
  senderEmail: string;
  timestamp: number;
  score: number;
  snippet: string;
  sentByUser: boolean;
}

export interface DraftGeneratedEvent {
  requestId: string;
  emailId: string;
  body: string;
  sources: DraftSource[];
}

export interface DraftFailedEvent {
  requestId: string;
  emailId: string;
  error: string;
}

/**
 * Kick off AI draft generation for `emailId`. Returns a `requestId` *immediately*
 * — the actual draft is delivered asynchronously via the `draft-generated`
 * (success) or `draft-failed` (error) Tauri event, both keyed by `requestId`.
 *
 * Heavy AI work runs on the backend's `ai_queue`; the frontend should listen
 * for the matching event rather than awaiting the draft inline.
 */
export async function generateDraft(accountId: string, emailId: string, instructions?: string | null): Promise<string> {
  return invoke('generate_draft', { accountId, emailId, instructions });
}

/**
 * Kick off AI draft generation for a brand-new email (no thread to reply to).
 * Drives the compose window's recipients + subject, the user's
 * `instructions` (the Instructions for AI box, never sent) and, as
 * background, the `draft` already in the body.
 *
 * Same async contract as `generateDraft`: returns a `requestId` immediately;
 * the draft arrives via the `draft-generated` / `draft-failed` events keyed by
 * that id (with an empty `emailId`, since there is no inbound message).
 */
export async function generateNewDraft(
  accountId: string,
  to: string[],
  subject: string,
  instructions?: string | null,
  draft?: string | null,
): Promise<string> {
  return invoke('generate_new_draft', { accountId, to, subject, instructions, draft });
}

/**
 * Kick off an AI polish of the draft being written (`draft`, plain text with
 * the signature left out): the same facts and meaning, edited as
 * `instructions` say. `kind` decides who signs, as for a generated draft.
 *
 * Same async contract as `generateNewDraft`: a `requestId` now, the polished
 * body on `draft-generated` or the error on `draft-failed`.
 */
export async function polishDraft(
  accountId: string,
  kind: 'new' | 'reply',
  draft: string,
  instructions?: string | null,
): Promise<string> {
  return invoke('polish_draft', { accountId, kind, draft, instructions });
}

// ── AI translation ───────────────────────────────────────────────────────────

export interface LanguageDetectedEvent {
  requestId: string;
  emailId: string;
  /** ISO 639-1 code, or "und" when detection failed (fail-closed: no button). */
  language: string;
  /** The user's preferred AI language code the detection was compared against. */
  preferredLanguage: string;
  needsTranslation: boolean;
}

export interface EmailTranslatedEvent {
  requestId: string;
  emailId: string;
  /** English name of the language translated into (e.g. "Spanish"). */
  targetLanguage: string;
  text: string;
  /** True when the email was longer than the model's input budget and only
   *  the beginning was translated. */
  truncated: boolean;
}

export interface ComposeTranslatedEvent {
  requestId: string;
  targetLanguage: string;
  text: string;
  truncated: boolean;
}

export interface TranslationFailedEvent {
  requestId: string;
  /** Empty for compose translations (no inbound email). */
  emailId: string;
  error: string;
}

/**
 * Lazily detect an email's language. Returns a `requestId` immediately; the
 * result arrives via the `language-detected` event. Detection failures are
 * logged backend-side only — no failure event, the Translate button simply
 * never appears.
 */
export async function detectEmailLanguage(accountId: string, emailId: string): Promise<string> {
  return invoke('detect_email_language', { accountId, emailId });
}

/**
 * Translate an email's body. `targetLanguage` omitted → the user's preferred
 * AI language. Returns a `requestId`; result on `email-translated`, failure
 * on `translation-failed`.
 */
export async function translateEmail(
  accountId: string,
  emailId: string,
  targetLanguage?: string | null,
): Promise<string> {
  return invoke('translate_email', { accountId, emailId, targetLanguage });
}

/**
 * Translate compose-draft plain text into `targetLanguage` (ISO code or a
 * typed language name, max 40 chars). Returns a `requestId`; result on
 * `compose-translated`, failure on `translation-failed` (empty `emailId`).
 */
export async function translateComposeText(text: string, targetLanguage: string): Promise<string> {
  return invoke('translate_compose_text', { text, targetLanguage });
}

export async function redownloadEmail(accountId: string, emailId: string): Promise<Email> {
  return invoke('redownload_email', { accountId, emailId });
}

/**
 * `accountId: null` counts across every enabled account. `mailbox` and
 * `unreadOnly` must match the ones passed to `getEmails` — the store compares
 * list length against this count to decide whether more pages remain.
 */
export async function getEmailCount(
  accountId: string | null,
  mailbox?: MailboxView,
  unreadOnly?: boolean,
): Promise<number> {
  return invoke('get_email_count', { accountId, mailbox, unreadOnly });
}

// Sync commands
export async function syncAccount(accountId: string): Promise<void> {
  return invoke('start_sync_account', { accountId });
}

export async function syncAccountBlocking(accountId: string): Promise<void> {
  return invoke('sync_account', { accountId });
}

export async function getSyncStatus(accountId: string): Promise<SyncStatus> {
  return invoke('get_sync_status', { accountId });
}

// Search commands
export interface ParsedSearchQuery {
  keywords: string[];
  /** The free text as typed: phrases, brackets and AND / OR / NOT kept. */
  text: string;
  fromFilter: string | null;
  toFilter: string | null;
  ccFilter: string | null;
  subjectFilter: string | null;
  hasAttachment: boolean | null;
  isUnread: boolean | null;
  afterTimestamp: number | null;
  beforeTimestamp: number | null;
}

export interface ThreadPage {
  emails: Email[];
  /** Email id → when that row's thread last had activity. */
  threadLatestAt: Record<string, number>;
  /** Email id → match-quality tier for ranked text searches. */
  matchRanks?: Record<string, number>;
  nextCursor: ThreadCursor | null;
  parsedQuery: ParsedSearchQuery | null;
}

/** One page of a search or filter. `accountId: null` lists every enabled
 *  account; `cursor: null` starts at the top, and a null `nextCursor` is the end
 *  of the list. `recordSearch` logs a typed search for the chat's context. */
export async function listThreads(
  accountId: string | null,
  query: string,
  view: MailboxView,
  unreadOnly: boolean,
  cursor: ThreadCursor | null,
  limit: number,
  recordSearch: boolean,
): Promise<ThreadPage> {
  return invoke('list_threads', { accountId, query, view, unreadOnly, cursor, limit, recordSearch });
}

export async function checkAiAvailable(): Promise<boolean> {
  return invoke('check_ai_available');
}

export async function listOllamaModels(): Promise<string[]> {
  return invoke('list_ollama_models');
}

export async function getAiModel(): Promise<string> {
  return invoke('get_ai_model');
}

export async function setAiModel(model: string): Promise<void> {
  return invoke('set_ai_model', { model });
}

export async function generateEmbeddings(accountId?: string): Promise<void> {
  return invoke('start_generate_embeddings', { accountId });
}

export async function generateEmbeddingsBlocking(accountId?: string): Promise<number> {
  return invoke('generate_embeddings', { accountId });
}

export async function regenerateEmbeddings(accountId?: string): Promise<void> {
  return invoke('start_regenerate_embeddings', { accountId });
}

export async function regenerateEmbeddingsBlocking(accountId?: string): Promise<number> {
  return invoke('regenerate_embeddings', { accountId });
}

export async function rebuildFtsIndex(): Promise<number> {
  return invoke('rebuild_fts_index');
}

export async function getPendingEmbeddingsCount(accountId?: string): Promise<number> {
  return invoke('get_pending_embeddings_count', { accountId });
}

/** The email index's backlog and recent pace (`services::embeddings::IndexingStatus`). */
export interface IndexingStatus {
  /** Emails still to be indexed, in every account. */
  backlog: number;
  /** Emails indexed per minute lately; null when nothing was indexed in the last two minutes. */
  messagesPerMinute: number | null;
}

export async function getIndexingStatus(): Promise<IndexingStatus> {
  return invoke('get_indexing_status');
}

// Smart filter commands
export async function refreshFilterStats(accountId: string | null): Promise<QuickFilterStats> {
  return invoke('refresh_filter_stats', { accountId });
}

export async function getSavedSuggestions(accountId: string | null): Promise<SmartFilterSuggestion[]> {
  return invoke('get_saved_suggestions', { accountId });
}

/** One tag's conversations, for the Tag Board. `accountId: null` lists every
 *  enabled account (unified view). */
export async function getFilteredEmails(
  accountId: string | null,
  tagType: string,
  tagValue: string,
  limit?: number,
  offset?: number,
  /** Category / time-range narrowing. Omitted = every category, all of time. */
  window?: EmailWindow,
): Promise<FilteredEmailsResult> {
  return invoke('get_filtered_emails', { accountId, tagType, tagValue, window, limit, offset });
}

/** Live thread counts per tag value for one classified tag type — the tag
 *  board's column source. `accountId: null` aggregates every enabled account.
 *  Unlike `getSavedSuggestions` this never serves a stale cache. */
export async function getTagStats(accountId: string | null, tagType: string, limit?: number): Promise<TagStat[]> {
  return invoke('get_tag_stats', { accountId, tagType, limit });
}

/** Per-(account, tag) thread counts — one row per block the tag board renders.
 *  `accountId: null` spans every enabled account, splitting a shared tag into
 *  one block per mailbox rather than merging them. */
export async function getTagBoardStats(
  accountId: string | null,
  tagType: string,
  window?: EmailWindow,
  limit?: number,
): Promise<TagStat[]> {
  return invoke('get_tag_board_stats', { accountId, tagType, window, limit });
}

/** Everyone other than you in each thread. Batched: one call per page of
 *  cards, not one per card. */
export async function getThreadParticipants(accountId: string, threadIds: string[]): Promise<ThreadParticipants[]> {
  return invoke('get_thread_participants', { accountId, threadIds });
}

export async function getFilterPrefs(accountId: string | null): Promise<SmartFilterPref[]> {
  return invoke('get_filter_prefs', { accountId });
}

export async function pinFilter(accountId: string | null, filterType: string, filterValue: string): Promise<void> {
  return invoke('pin_filter', { accountId, filterType, filterValue });
}

export async function removeFilter(accountId: string | null, filterType: string, filterValue: string): Promise<void> {
  return invoke('remove_filter', { accountId, filterType, filterValue });
}

export async function deleteFilterPref(
  accountId: string | null,
  filterType: string,
  filterValue: string,
): Promise<void> {
  return invoke('delete_filter_pref', { accountId, filterType, filterValue });
}

export async function getEmailInboxPosition(accountId: string | null, emailId: string): Promise<number> {
  return invoke('get_email_inbox_position', { accountId, emailId });
}

export interface SenderSuggestion {
  email: string;
  name: string;
}

export async function autocompleteSenders(
  accountId: string,
  prefix: string,
  limit?: number,
): Promise<SenderSuggestion[]> {
  return invoke('autocomplete_senders', { accountId, prefix, limit });
}

export async function getEmailById(accountId: string, emailId: string): Promise<Email> {
  return invoke('get_email_by_id', { accountId, emailId });
}

// Attachment rule commands

export async function createAttachmentRule(
  accountId: string,
  name: string,
  senderEmailPattern?: string | null,
  subjectPattern?: string | null,
  filenamePattern?: string | null,
  tags?: string[],
  keepLatestPerThread = true,
): Promise<AttachmentRule> {
  return invoke('create_attachment_rule', {
    accountId,
    name,
    senderEmailPattern,
    subjectPattern,
    filenamePattern,
    tags: tags ?? [],
    keepLatestPerThread,
  });
}

export async function updateAttachmentRule(
  accountId: string,
  ruleId: string,
  name: string,
  senderEmailPattern?: string | null,
  subjectPattern?: string | null,
  filenamePattern?: string | null,
  tags?: string[],
  enabled?: boolean,
  keepLatestPerThread = true,
): Promise<AttachmentRule> {
  return invoke('update_attachment_rule', {
    accountId,
    ruleId,
    name,
    senderEmailPattern,
    subjectPattern,
    filenamePattern,
    tags: tags ?? [],
    enabled: enabled ?? true,
    keepLatestPerThread,
  });
}

export async function deleteAttachmentRule(ruleId: string, accountId: string): Promise<void> {
  return invoke('delete_attachment_rule', { ruleId, accountId });
}

/** `accountId` null = every enabled account ("All accounts"). */
export async function listAttachmentRules(accountId: string | null): Promise<AttachmentRule[]> {
  return invoke('list_attachment_rules', { accountId: accountId ?? undefined });
}

export async function countAttachmentsForRule(accountId: string, ruleId: string): Promise<number> {
  return invoke('count_attachments_for_rule', { accountId, ruleId });
}

/** `accountId` null = every enabled account ("All accounts"). */
export async function listAttachmentRuleSuggestions(accountId: string | null): Promise<AttachmentRuleSuggestion[]> {
  return invoke('list_attachment_rule_suggestions', { accountId: accountId ?? undefined });
}

/** `accountId` null = every enabled account ("All accounts"). */
export async function refreshAttachmentRuleSuggestions(accountId: string | null): Promise<AttachmentRuleSuggestion[]> {
  return invoke('refresh_attachment_rule_suggestions', { accountId: accountId ?? undefined });
}

export async function dismissAttachmentRuleSuggestion(accountId: string, suggestionId: string): Promise<void> {
  return invoke('dismiss_attachment_rule_suggestion', { accountId, suggestionId });
}

/** `accountId` null = every enabled account ("All accounts"). */
export async function listDismissedAttachmentRuleSuggestions(
  accountId: string | null,
): Promise<AttachmentRuleSuggestion[]> {
  return invoke('list_dismissed_attachment_rule_suggestions', { accountId: accountId ?? undefined });
}

/** Undo a dismissal; resolves to the pending suggestions after re-mining. */
export async function restoreAttachmentRuleSuggestion(
  accountId: string,
  suggestionId: string,
): Promise<AttachmentRuleSuggestion[]> {
  return invoke('restore_attachment_rule_suggestion', { accountId, suggestionId });
}

export async function acceptAttachmentRuleSuggestion(accountId: string, suggestionId: string): Promise<void> {
  return invoke('accept_attachment_rule_suggestion', { accountId, suggestionId });
}

/** `accountId` null = every enabled account ("All accounts"). */
export async function getAttachments(
  accountId: string | null,
  tag?: string | null,
  limit?: number,
  offset?: number,
): Promise<Attachment[]> {
  return invoke('get_attachments', { accountId: accountId ?? undefined, tag, limit, offset });
}

export async function getAttachmentsForEmail(accountId: string, emailId: string): Promise<Attachment[]> {
  return invoke('get_attachments_for_email', { accountId, emailId });
}

export async function countAttachments(accountId: string | null, tag?: string | null): Promise<number> {
  return invoke('count_attachments', { accountId: accountId ?? undefined, tag });
}

/** Every attachment id the list shows for the account (null = all enabled) and tag, in list order. */
export async function listAttachmentIds(accountId: string | null, tag?: string | null): Promise<string[]> {
  return invoke('list_attachment_ids', { accountId: accountId ?? undefined, tag });
}

export async function getAttachment(accountId: string, attachmentId: string): Promise<Attachment> {
  return invoke('get_attachment', { accountId, attachmentId });
}

export async function getAttachmentTags(accountId: string | null): Promise<string[]> {
  return invoke('get_attachment_tags', { accountId: accountId ?? undefined });
}

/** The tags of every account's rules and attachments, offered when picking a rule's tags. */
export async function getAttachmentTagVocabulary(): Promise<string[]> {
  return invoke('get_attachment_tag_vocabulary');
}

export async function getAttachmentFilePath(accountId: string, attachmentId: string): Promise<string> {
  return invoke('get_attachment_file_path', { accountId, attachmentId });
}

export async function getAttachmentData(accountId: string, attachmentId: string): Promise<string> {
  return invoke('get_attachment_data', { accountId, attachmentId });
}

/** Copies to Downloads; `accountId` null accepts ids of every enabled account. */
export async function bulkDownloadAttachments(
  accountId: string | null,
  attachmentIds: string[],
): Promise<BulkDownloadSummary> {
  return invoke('bulk_download_attachments', { accountId: accountId ?? undefined, attachmentIds });
}

/**
 * Queue applying a rule to the mail already stored; resolves once queued.
 * Progress and the outcome arrive as `attachment-rule-apply-progress` /
 * `attachment-rule-apply-finished` events tagged with `runId`.
 */
export async function applyRuleRetroactively(ruleId: string, accountId: string, runId: string): Promise<void> {
  return invoke('apply_rule_retroactively', { ruleId, accountId, runId });
}

/**
 * Open a collected attachment with the OS default app. A type that can run
 * code is refused with `attachment_confirmation_required` until `confirmed`,
 * which only `useOpenAttachment` sets, after its dialog.
 */
export async function openAttachmentExternally(
  accountId: string,
  attachmentId: string,
  confirmed: boolean,
): Promise<void> {
  return invoke('open_attachment_externally', { accountId, attachmentId, confirmed });
}

export async function getEmailAttachmentMetas(accountId: string, emailId: string): Promise<EmailAttachmentMeta[]> {
  return invoke('get_email_attachment_metas', { accountId, emailId });
}

/** The metadata of one attachment, by its row id. */
export async function getEmailAttachmentMeta(accountId: string, metaId: string): Promise<EmailAttachmentMeta> {
  return invoke('get_email_attachment_meta', { accountId, metaId });
}

/** The bytes of an attachment, by its row id, as standard base64: from its
 *  downloaded file, its stored bytes or the provider. */
export async function fetchEmailAttachmentBytes(accountId: string, metaId: string): Promise<string> {
  return invoke('fetch_email_attachment_bytes', { accountId, metaId });
}

/** Open a locally-cached email attachment with the OS default app; `confirmed` as in `openAttachmentExternally`. */
export async function openEmailAttachmentMeta(accountId: string, metaId: string, confirmed: boolean): Promise<void> {
  return invoke('open_email_attachment_meta', { accountId, metaId, confirmed });
}

/** Save base64 attachment bytes into ~/Downloads; returns the saved file path. */
export async function saveAttachmentToDownloads(filename: string, dataBase64: string): Promise<string> {
  return invoke('save_attachment_to_downloads', { filename, dataBase64 });
}

/** Reveal a downloaded file (or the Downloads folder) in the OS file manager. */
export async function revealInFinder(path: string): Promise<void> {
  return invoke('reveal_in_finder', { path });
}

// AI provider commands
export async function getAiConfig(): Promise<AiConfig> {
  return invoke('get_ai_config');
}

/** App + OS facts for the feedback email's "technical info" line. */
export interface AppDiagnostics {
  appVersion: string;
  osPlatform: string;
  osVersion: string;
  arch: string;
  /** True when running Rosetta-translated on Apple Silicon. */
  translated: boolean;
}

/**
 * Gather app version (from the bundle) and OS platform/version/arch (from the
 * `os` plugin). The `os` plugin functions read values injected at startup, so
 * they are synchronous; only `getVersion()` is async.
 *
 * `arch` is the *compile-time* architecture of the running binary, so on macOS
 * `x86_64` alone cannot distinguish a real Intel Mac from a translated process
 * on Apple Silicon — a distinction that decides whether the embedded AI runtime
 * can work at all. `translated` resolves it; a failed probe reports false
 * rather than blocking the feedback form.
 */
export async function getAppDiagnostics(): Promise<AppDiagnostics> {
  return {
    appVersion: await getVersion(),
    osPlatform: osPlatform(),
    osVersion: osVersion(),
    arch: osArch(),
    translated: await invoke<boolean>('is_rosetta_translated').catch(() => false),
  };
}

/** The AI background work that uses the configured provider right now. */
export async function getAiProviderActivity(): Promise<AiProviderActivity> {
  return invoke('get_ai_provider_activity');
}

/** Ask the running and queued work of these kinds to stop; each ends at its
 *  next email. Returns how many tasks were asked. */
export async function cancelAiProviderWork(kinds: AiWorkKind[]): Promise<number> {
  return invoke('cancel_ai_provider_work', { kinds });
}

export async function setAiConfig(
  provider: string,
  model: string,
  embeddingModel?: string | null,
  apiKey?: string | null,
  monthlyBudgetUsd?: number,
  thinkingEnabled?: boolean,
  // Omitted keeps the stored choice (the backend treats a missing value as "unchanged").
  zeroDataRetention?: boolean,
  /** Required when `provider` is the OpenAI-compatible server. */
  server?: ServerSettingsInput,
): Promise<void> {
  return invoke('set_ai_config', {
    provider,
    model,
    embeddingModel,
    apiKey,
    monthlyBudgetUsd: monthlyBudgetUsd ?? 0,
    thinkingEnabled: thinkingEnabled ?? false,
    zeroDataRetention,
    server,
  });
}

/** What Settings sends for the OpenAI-compatible server
 *  (`services::ai_server::ServerSettingsInput`). */
export interface ServerSettingsInput {
  baseUrl: string;
  /** A new key; null keeps the stored one. */
  apiKey: string | null;
  /** Delete the stored key. */
  clearApiKey: boolean;
  embeddingSource: 'server' | 'inapp' | 'openrouter';
  /** Tokens; 0 reads it from the server. */
  contextWindow: number;
  /** Chunks per embeddings request, 1 to 64 (the backend refuses others);
   *  omitted is 1, the backend default. */
  embeddingBatchSize?: number;
  /** The remote host whose disclosure the user just confirmed. */
  disclosureAcceptedHost: string | null;
}

/** Models an OpenAI-compatible server lists at `GET {baseUrl}/models`. The
 *  server may not be saved yet; `apiKey` is the key typed with it. The
 *  returned `baseUrl` is the one that answered: the URL typed, or that URL
 *  with `/v1` when the API was only there. */
export async function listOpenAiCompatibleModels(
  baseUrl: string,
  apiKey?: string | null,
): Promise<{ baseUrl: string; models: { id: string; name: string }[] }> {
  return invoke('list_openai_compatible_models', { baseUrl, apiKey });
}

/** The context window chat uses with a server (`services::ai_server::ContextReport`). */
export interface ServerContextReport {
  window: number;
  /** Reported by the server, set in Settings, or the default assumed. */
  source: 'server' | 'configured' | 'assumed';
  /** What the server reported; null when it did not say. */
  served: number | null;
  /** What Settings holds; 0 reads it from the server. */
  configured: number;
  recommended: number;
  belowRecommended: boolean;
}

export async function checkOpenAiCompatibleContext(
  baseUrl: string,
  apiKey: string | null,
  model: string,
  contextWindow: number,
): Promise<ServerContextReport> {
  return invoke('check_openai_compatible_context', { baseUrl, apiKey, model, contextWindow });
}

export async function getAiUsage(): Promise<AiUsageSummary> {
  return invoke('get_ai_usage');
}

export async function resetAiUsage(): Promise<void> {
  return invoke('reset_ai_usage');
}

export async function listAiModels(): Promise<AiModelInfo[]> {
  return invoke('list_ai_models');
}

/** Embedding models of `provider` (the saved provider when omitted). */
export async function listAiEmbeddingModels(provider?: string): Promise<AiModelInfo[]> {
  return invoke('list_ai_embedding_models', { provider });
}

/**
 * Check that an OpenRouter embedding model produces vectors the email index
 * can hold; rejects with the reason when it does not. `apiKey` and
 * `zeroDataRetention` carry values typed in Settings but not saved yet.
 */
export async function validateOpenRouterEmbeddingModel(
  model: string,
  apiKey?: string | null,
  zeroDataRetention?: boolean,
): Promise<void> {
  return invoke('validate_openrouter_embedding_model', { model, apiKey, zeroDataRetention });
}

/** `baseUrl` is the OpenAI-compatible server to test, which may not be saved yet. */
export async function testAiProvider(
  provider: string,
  model: string,
  apiKey?: string | null,
  baseUrl?: string,
): Promise<string> {
  return invoke('test_ai_provider', { provider, model, apiKey, baseUrl });
}

export async function getEmbeddingsConfig(accountId: string): Promise<EmbeddingsConfig> {
  return invoke('get_embeddings_config', { accountId });
}

export async function setEmbeddingsConfig(accountId: string, config: EmbeddingsConfig): Promise<void> {
  return invoke('set_embeddings_config', { accountId, config });
}

// Embedded llama.cpp model catalog & download commands

export async function listCatalogModels(): Promise<CatalogModel[]> {
  return invoke('list_catalog_models');
}

export async function listLocalModels(): Promise<LocalModel[]> {
  return invoke('list_local_models');
}

export async function deleteLocalModel(modelId: string, kind: 'chat' | 'embedding'): Promise<void> {
  return invoke('delete_local_model', { modelId, kind });
}

export async function startModelDownload(modelId: string): Promise<void> {
  return invoke('start_model_download', { modelId });
}

export async function linkLocalModel(modelId: string, sourcePath: string): Promise<void> {
  return invoke('link_local_model', { modelId, sourcePath });
}

export async function cancelModelDownload(modelId: string): Promise<void> {
  return invoke('cancel_model_download', { modelId });
}

export async function getChatModelStatus(): Promise<ChatModelStatus> {
  return invoke('get_chat_model_status');
}

// ── Prompts (user-editable LLM prompt templates) ─────────────────────────

export interface PromptVariableInfo {
  name: string;
  description: string;
}

export interface PromptInfo {
  id: string;
  label: string;
  description: string;
  category: 'chat' | 'classification' | 'memory';
  advanced: boolean;
  defaultTemplate: string;
  currentTemplate: string;
  isOverridden: boolean;
  variables: PromptVariableInfo[];
}

/** One skill in `<data dir>/skills/` (mirrors `services::skills::SkillInfo`). */
export interface SkillInfo {
  name: string;
  description: string;
  path: string;
  /** False when the user switched this skill off in the Skills view. */
  enabled: boolean;
}

/** A skill that ships with the app (mirrors `services::skills::BundledSkillInfo`). */
export interface BundledSkillInfo {
  name: string;
  description: string;
  /** The bundled skill's own switch, off by default. */
  enabled: boolean;
  /** A skill of the user's has this name, so that one is used instead. */
  shadowed: boolean;
}

/** Mirrors `services::skills::SkillsOverview`. */
export interface SkillsOverview {
  enabled: boolean;
  dir: string | null;
  skills: SkillInfo[];
  bundled: BundledSkillInfo[];
  /** Skills that failed to load. `code`/`params` translate like an `AppError`. */
  errors: { path: string; message: string; code: string; params: Record<string, string> }[];
}

export async function listSkills(): Promise<SkillsOverview> {
  return invoke('list_skills');
}

/** Create the skills folder if needed and open it in the OS file manager. */
export async function openSkillsFolder(): Promise<void> {
  return invoke('open_skills_folder');
}

/** Switch one skill on or off for the chat. */
export async function setSkillEnabled(name: string, enabled: boolean): Promise<void> {
  return invoke('set_skill_enabled', { name, enabled });
}

/** The raw `SKILL.md` text of one skill, for the editor. */
export async function readSkill(name: string): Promise<string> {
  return invoke('read_skill', { name });
}

/**
 * Save an edited `SKILL.md` and get the skill's name back: the file wins on
 * the name, so a save that declares another `name:` renames the skill.
 * Rejected, with nothing written, if the text would not load or the file
 * changed on disk since `base` (the text the editor opened) was read.
 */
export async function saveSkill(name: string, content: string, base: string): Promise<string> {
  return invoke('save_skill', { name, content, base });
}

/** Delete a skill: its folder moves to `skills/.deleted/`, restorable by hand. */
export async function deleteSkill(name: string): Promise<void> {
  return invoke('delete_skill', { name });
}

/** Create a new skill from the template. */
export async function createSkill(name: string): Promise<void> {
  return invoke('create_skill', { name });
}

/** Switch one bundled skill on or off for the chat. */
export async function setBundledSkillEnabled(name: string, enabled: boolean): Promise<void> {
  return invoke('set_bundled_skill_enabled', { name, enabled });
}

/** The full text of a bundled skill. */
export async function readBundledSkill(name: string): Promise<string> {
  return invoke('read_bundled_skill', { name });
}

/** Create an editable user skill from a bundled one. */
export async function copyBundledSkill(name: string): Promise<void> {
  return invoke('copy_bundled_skill', { name });
}

export async function listPrompts(): Promise<PromptInfo[]> {
  return invoke('list_prompts');
}

export async function setPrompt(id: string, template: string): Promise<void> {
  return invoke('set_prompt', { id, template });
}

export async function resetPrompt(id: string): Promise<void> {
  return invoke('reset_prompt', { id });
}

// Classification commands
export async function getClassificationConfig(): Promise<ClassificationConfig> {
  return invoke('get_classification_config');
}

export async function setClassificationConfig(config: ClassificationConfig): Promise<void> {
  return invoke('set_classification_config', { config });
}

export async function classifyPreviousEmails(accountId: string): Promise<void> {
  return invoke('classify_previous_emails', { accountId });
}

export async function getEmailTags(accountId: string, emailId: string): Promise<EmailTag[]> {
  return invoke('get_email_tags', { accountId, emailId });
}

export async function getEmailTagsBatch(emailIds: string[]): Promise<EmailTag[]> {
  return invoke('get_email_tags_batch', { emailIds });
}

// ── Junk detection ──────────────────────────────────────────────────────────

/** Verdicts keyed by email id. A missing key means "not scored yet". */
export async function getJunkVerdicts(emailIds: string[]): Promise<Record<string, JunkVerdict>> {
  return invoke('get_junk_verdicts', { emailIds });
}

/** Whether the message carries text addressed to the AI assistant. Works with junk detection off. */
export async function hasAiControlMarkup(accountId: string, emailId: string): Promise<boolean> {
  return invoke('has_ai_control_markup', { accountId, emailId });
}

/**
 * Record the user's correction. `isJunk: false` is permanent — it survives
 * re-scoring, model bumps and backfills.
 */
export async function setJunkFeedback(accountId: string, emailId: string, isJunk: boolean): Promise<void> {
  return invoke('set_junk_feedback', { accountId, emailId, isJunk });
}

/** Fire-and-forget: scores previously-synced mail on the background queue. */
export async function backfillJunkScores(accountId: string): Promise<void> {
  return invoke('backfill_junk_scores', { accountId });
}

export async function countUnclassifiedEmails(accountId: string): Promise<number> {
  return invoke('count_unclassified_emails', { accountId });
}

export async function reclassifyAllEmails(accountId: string): Promise<void> {
  return invoke('reclassify_all_emails', { accountId });
}

export async function getTagPriorities(accountId: string | null, tagType: string, limit = 50): Promise<TagPriority[]> {
  return invoke('get_tag_priorities', { accountId, tagType, limit });
}

// Classification rules
export async function listClassificationRules(accountId: string): Promise<ClassificationRule[]> {
  return invoke('list_classification_rules', { accountId });
}

export async function createClassificationRule(
  accountId: string,
  name: string,
  senderPattern: string | null,
  subjectPattern: string | null,
  priority: string,
  intent: string,
  topic: string,
): Promise<ClassificationRule> {
  return invoke('create_classification_rule', {
    accountId,
    name,
    senderPattern,
    subjectPattern,
    priority,
    intent,
    topic,
  });
}

export async function updateClassificationRule(rule: ClassificationRule): Promise<void> {
  return invoke('update_classification_rule', { rule });
}

export async function deleteClassificationRule(ruleId: string, accountId: string): Promise<void> {
  return invoke('delete_classification_rule', { ruleId, accountId });
}

// Trusted senders — per-account allowlist for auto-loading remote images.
// Populated only via explicit user action on the blocked-images banner.
export async function addTrustedSender(accountId: string, senderEmail: string): Promise<void> {
  return invoke('add_trusted_sender', { accountId, senderEmail });
}

export async function removeTrustedSender(accountId: string, senderEmail: string): Promise<void> {
  return invoke('remove_trusted_sender', { accountId, senderEmail });
}

export async function listTrustedSenders(accountId: string): Promise<string[]> {
  return invoke('list_trusted_senders', { accountId });
}

export async function isSenderTrusted(accountId: string, senderEmail: string): Promise<boolean> {
  return invoke('is_sender_trusted', { accountId, senderEmail });
}

// App preferences
export async function getPref(key: string): Promise<string | null> {
  return invoke('get_pref', { key });
}

export async function setPref(key: string, value: string): Promise<void> {
  return invoke('set_pref', { key, value });
}

/**
 * The context window the embedded model uses on this machine when the
 * `chat.n_ctx` preference is unset (RAM-tiered: 8192 / 16384 / 32768).
 * Settings shows it as the auto default so saving without touching the field
 * never downgrades the machine's automatic choice.
 */
export async function getAutoNCtx(): Promise<number> {
  return invoke('get_auto_n_ctx');
}

// Returns the OS locale mapped to a supported UI language code
// ("en"/"es"/"fr"/"de"). Falls back to "en" when the OS locale is unset or
// names an unsupported language. Called by main.tsx during i18n bootstrap.
export async function getSystemLocale(): Promise<string> {
  return invoke('get_system_locale');
}

// Returns the region of the OS locale ("US", "GB", "419"), or null when it
// names none. main.tsx reads it once at startup; dates pair it with the UI
// language (`formattingLocale` in lib/intl.ts).
export async function getSystemRegion(): Promise<string | null> {
  return invoke('get_system_region');
}

// Host capability probe — used by the onboarding wizard to recommend "Use AI"
// or "Plain email client". Keyed on RAM rather than on being a Mac, so a
// well-specced Linux or Windows machine is recommended AI too.
export interface AiCapability {
  /** True on Apple Silicon. Retained for Metal-specific copy only — branch on
   *  `localAiCapable` to decide whether local AI is viable. */
  appleSilicon: boolean;
  /** Enough RAM (and a 64-bit target) to run the smallest catalog chat model,
   *  AND this build actually contains the embedded runtime. */
  localAiCapable: boolean;
  /** Whether this binary was compiled with the embedded llama.cpp runtime.
   *  Builds without it cannot run local AI at any RAM size, so offering the
   *  option yields confusing Ollama connection errors. */
  embeddedAiAvailable: boolean;
  /** Physical RAM in whole GiB; 0 when the probe failed. */
  totalRamGb: number;
  /** RAM the smallest catalog chat model needs, so the UI can say why. */
  minRamGbForLocalAi: number;
  /** Download size of that same model, for the wizard's disk figure. */
  minDownloadBytesForLocalAi: number;
  os: string;
  arch: string;
}

export async function detectAiCapability(): Promise<AiCapability> {
  return invoke('detect_ai_capability');
}

// Raw Tauri platform code (`macos` | `windows` | `linux` | …) for the host.
//
// Centralized here alongside the other OS-plugin reads. Falls back to an empty
// string outside a Tauri runtime (unit tests, a plain browser), which callers
// in src/lib/platform.ts treat as "not macOS" — the safe default.
export function currentPlatform(): string {
  try {
    return osPlatform();
  } catch {
    return '';
  }
}

// Build identity for the sidebar version label. `commit` is null when the
// binary was built outside a git checkout; `isRelease` is true when the built
// commit is tagged v{version} (i.e. a published release).
export interface BuildInfo {
  version: string;
  commit: string | null;
  isRelease: boolean;
}

export async function getBuildInfo(): Promise<BuildInfo> {
  return invoke('get_build_info');
}

// Latest-known newer release (mirrors `services::updates::UpdateAvailableEvent`).
// Derived from prefs the daily update check persists, so it survives restarts;
// null when the running build is up to date or no check has completed yet.
export interface AvailableUpdate {
  version: string;
  url: string;
}

export async function getAvailableUpdate(): Promise<AvailableUpdate | null> {
  return invoke('get_available_update');
}

// GPU-runtime problem found at startup that only the user can fix (mirrors
// `util::dll_search::GpuRuntimeNotice`); null when there is none.
export type GpuRuntimeNotice = 'cudaRuntimeNotFound';

export async function getGpuRuntimeNotice(): Promise<GpuRuntimeNotice | null> {
  return invoke('get_gpu_runtime_notice');
}

// Security
export async function hasMainPassword(): Promise<boolean> {
  return invoke('has_main_password');
}

export async function setMainPassword(currentPassword: string | null, newPassword: string): Promise<void> {
  return invoke('set_main_password', { currentPassword, newPassword });
}

export async function verifyMainPassword(password: string): Promise<boolean> {
  return invoke('verify_main_password', { password });
}

export async function removeMainPassword(password: string): Promise<void> {
  return invoke('remove_main_password', { password });
}

// Contacts
export async function getContacts(accountId: string): Promise<Contact[]> {
  return invoke('get_contacts', { accountId });
}

export async function listContacts(accountId: string, query: ContactsQuery): Promise<ContactsPage> {
  return invoke('list_contacts', { accountId, query });
}

export async function getContactDetail(accountId: string, address: string): Promise<ContactDetail | null> {
  return invoke('get_contact_detail', { accountId, address });
}

export async function listContactsByCompany(accountId: string): Promise<CompanyContactsGroup[]> {
  return invoke('list_contacts_by_company', { accountId });
}

/** Lowercased address → the name it uses when it writes to the account. */
export async function getSenderNames(accountId: string): Promise<Record<string, string>> {
  return invoke('get_sender_names', { accountId });
}

/** The account's organization domain ("Mi organización"); `null` for a free
 *  personal provider such as gmail.com. */
export async function getOrganizationDomain(accountId: string): Promise<string | null> {
  return invoke('get_organization_domain', { accountId });
}

// Drafts
export async function listDrafts(accountId: string): Promise<Draft[]> {
  return invoke('list_drafts', { accountId });
}

export async function getDraft(accountId: string, draftId: string): Promise<Draft | null> {
  return invoke('get_draft', { accountId, draftId });
}

/**
 * Pull the provider's Drafts folder on demand, so a draft edited in Gmail is
 * visible without waiting for the next account sync. Resolves to the number of
 * drafts re-read; throttled per account in the backend, and never rejects for
 * an unreachable provider (it resolves 0).
 */
export async function refreshDrafts(accountId: string): Promise<number> {
  return invoke('refresh_drafts', { accountId });
}

export async function listDraftAttachments(accountId: string, draftId: string): Promise<DraftAttachment[]> {
  return invoke('list_draft_attachments', { accountId, draftId });
}

export interface DraftAttachmentInput {
  filePath: string;
  filename?: string | null;
  mimeType?: string | null;
}

/** Store a file attached in a composer so its draft keeps it; the result goes
 *  into the draft's next save. */
export async function storeDraftFile(accountId: string, file: EmailAttachment): Promise<DraftAttachmentInput> {
  return invoke('store_draft_file', { accountId, file });
}

export interface SaveDraftRequest {
  id?: string;
  emailId?: string | null;
  accountId: string;
  toAddresses: string[];
  ccAddresses?: string[];
  bccAddresses?: string[];
  subject: string;
  body: string;
  bodyHtml?: string | null;
  providerDraftId?: string | null;
  attachments?: DraftAttachmentInput[];
}

/**
 * Save (create or upsert) a draft. When the account's provider supports
 * server-side drafts (Gmail/Outlook), the backend also pushes it to the
 * provider's Drafts folder — best-effort, never blocking the local save.
 */
export async function saveDraft(req: SaveDraftRequest): Promise<Draft> {
  return invoke('save_draft', { req });
}

/** Send a saved draft, then remove it locally and from the provider. */
export async function sendDraft(draftId: string, accountId: string): Promise<void> {
  return invoke('send_draft', { draftId, accountId });
}

export async function deleteDraft(draftId: string, accountId: string): Promise<void> {
  return invoke('delete_draft', { draftId, accountId });
}

// Attachment extension stats
export async function getAttachmentExtStats(accountId: string): Promise<FilterSuggestion[]> {
  return invoke('get_attachment_ext_stats', { accountId });
}

// Chat-with-your-emails
export async function listChatConversations(accountId: string): Promise<ChatConversation[]> {
  return invoke('list_chat_conversations', { accountId });
}

export async function createChatConversation(accountId: string, title?: string): Promise<ChatConversation> {
  return invoke('create_chat_conversation', { accountId, title });
}

/**
 * Create a new chat session seeded with the cleaned content of an email
 * thread. The backend stores the cleaned thread as a role='system' message
 * and the chat is then constrained to that thread (no RAG retrieval, no
 * tools). Used by the "Chat about this thread" entry point in the inbox row
 * context menu.
 */
export async function createChatConversationWithThread(accountId: string, threadId: string): Promise<ChatConversation> {
  return invoke('create_chat_conversation_with_thread', { accountId, threadId });
}

export async function renameChatConversation(accountId: string, id: string, title: string): Promise<void> {
  return invoke('rename_chat_conversation', { accountId, id, title });
}

export async function deleteChatConversation(accountId: string, id: string): Promise<void> {
  return invoke('delete_chat_conversation', { accountId, id });
}

export async function getChatMessages(accountId: string, conversationId: string): Promise<ChatMessage[]> {
  return invoke('get_chat_messages', { accountId, conversationId });
}

export async function sendChatMessage(
  conversationId: string,
  content: string,
  categories?: EmailCategory[],
  /**
   * Thread the user has open in the main view. When set, the backend answers
   * from that thread instead of running retrieval (see `plan_turn_mode`), for
   * this turn only — it is never persisted onto the conversation.
   */
  contextThreadId?: string | null,
  /**
   * Account that owns `contextThreadId`. Sent separately because it need not be
   * the account the chat runs on — in unified ("All accounts") mode the panel
   * runs on the first enabled account while the open thread can belong to any
   * of them, and looking it up under the wrong account silently drops the
   * context.
   */
  contextAccountId?: string | null,
  /**
   * What the user has on screen this turn: `view/<mode>`, `settings/<tab>`, or
   * `form/<form id>` plus that form's current values. Lets "esto"/"aquí"
   * resolve, and lets "añade una columna de IVA" edit the form in front of the
   * user. The backend re-validates the token against its own allowlists, so an
   * unknown one is dropped rather than prompted.
   */
  contextView?: ChatViewContext | null,
  /**
   * Set when the user pressed "this answer is wrong" and said why. The backend
   * runs an ordinary new turn with a short correction instruction prepended to
   * the user message, so the wrong answer stays visible in the history and the
   * retry is steered by what the user actually objected to.
   */
  correction?: ChatCorrection | null,
  /**
   * Research mode for this message: the backend reads many more emails in
   * batches (map-reduce) and writes a detailed report. Takes minutes.
   */
  research = false,
  /** The estimate the user confirmed: the run reads exactly what it counted. */
  researchEstimateId?: string | null,
  /**
   * PDF attachment the user has open in the viewer, owned by
   * `contextAccountId`. The backend grounds the turn in its text in place of
   * the thread, for this turn only.
   */
  contextAttachmentId?: string | null,
  /**
   * The draft the user is writing in a compose tab or an inline reply, as
   * read-only context for this turn: subject, To, Cc and their own text. The
   * backend never cuts it, never saves it with the message and never logs it.
   */
  contextDraft?: ChatDraftContext | null,
  /**
   * A composer is open, whether or not its draft is sent (the chip may be
   * off): the backend then refuses `generate_email_draft`, which would replace
   * that draft's body.
   */
  composerOpen = false,
): Promise<SendChatResponse> {
  return invoke('send_chat_message', {
    conversationId,
    content,
    categories,
    contextThreadId: contextThreadId ?? null,
    contextAccountId: contextAccountId ?? null,
    contextView: contextView ?? null,
    correction: correction ?? null,
    research,
    researchEstimateId: researchEstimateId ?? null,
    contextAttachmentId: contextAttachmentId ?? null,
    contextDraft: contextDraft ?? null,
    composerOpen,
  });
}

/** Plan and gather a research question without reading it: how many emails
 *  it covers and how long reading them would take, for the user to confirm. */
export async function estimateResearch(
  conversationId: string,
  content: string,
  categories?: EmailCategory[],
  /** Set when the research retries a rejected answer: the estimate covers the
   *  original question plus the correction, as the run will. */
  correction?: ChatCorrection | null,
): Promise<ResearchEstimate> {
  return invoke('estimate_research', { conversationId, content, categories, correction: correction ?? null });
}

/** Cancel the running chat turn answering `messageId`: a normal turn keeps
 *  what it showed so far; a research run stops at its next batch. Resolves
 *  false when no turn is running for that message. */
export async function cancelChatTurn(messageId: string): Promise<boolean> {
  return invoke('cancel_chat_turn', { messageId });
}

/** Payload of `chat-tool-approval`: an external tool call waiting for the
 *  user's answer, with exactly the arguments that would be sent. */
export interface ChatToolApprovalEvent {
  conversationId: string;
  messageId: string;
  requestId: string;
  tool: string;
  arguments: unknown;
}

/** Payload of `chat-tool-approval-closed`: the request was answered, timed
 *  out, or its turn was cancelled. */
export interface ChatToolApprovalClosedEvent {
  messageId: string;
  requestId: string;
}

/** Answer the approval card of an external tool call. Resolves false when
 *  the request is already gone. `always` also stops asking for that tool. */
export async function answerToolApproval(requestId: string, approved: boolean, always = false): Promise<boolean> {
  return invoke('answer_tool_approval', { requestId, approved, always });
}

/** Quit even though a research run is reading (it is lost). Called from the
 *  confirmation the backend asks for when a close or Cmd+Q arrives mid-run. */
export async function confirmExit(): Promise<void> {
  return invoke('confirm_exit');
}

/** Mirrors `models::ChatCorrection` on the Rust side. */
export interface ChatCorrection {
  /** The assistant message the user marked wrong. */
  rejectedMessageId: string;
  /** What the user said was wrong with it, in their own words. */
  reason: string;
}

/** Mirrors `models::ChatViewContext` on the Rust side. */
export interface ChatViewContext {
  /** `view/<mode>`, `settings/<tab>`, or `form/<form id>`. */
  token: string;
  /** The values already in the open form. Only meaningful for a `form/` token. */
  formValues?: Record<string, unknown> | null;
}

/**
 * Fire-and-forget: seed the local model's chat prompt-prefix cache for this
 * account so the first turn skips most of its prefill. Called when the chat
 * panel opens or the selected account changes; the backend queues it and
 * returns immediately.
 */
export async function prewarmChat(accountId: string): Promise<void> {
  return invoke('prewarm_chat', { accountId });
}

/** Suggested requests for an empty conversation on this account (no model call). */
export async function getChatStarters(accountId: string): Promise<ChatStarter[]> {
  return invoke('get_chat_starters', { accountId });
}

// ── Memory subsystem ─────────────────────────────────────────────────────────

export async function listPendingTasks(
  accountId: string,
  opts: { status?: string; dueBefore?: number | null; limit?: number } = {},
): Promise<PendingTask[]> {
  return invoke('list_pending_tasks', {
    accountId,
    status: opts.status ?? null,
    dueBefore: opts.dueBefore ?? null,
    limit: opts.limit ?? null,
  });
}

export async function getTaskCounts(accountId: string): Promise<TaskCountsSummary> {
  return invoke('get_task_counts', { accountId });
}

export async function createPendingTask(req: CreatePendingTaskRequest): Promise<PendingTask> {
  return invoke('create_pending_task', { req });
}

export async function updatePendingTaskStatus(accountId: string, taskId: string, status: string): Promise<void> {
  return invoke('update_pending_task_status', { accountId, taskId, status });
}

export async function listOpenThreads(
  accountId: string,
  opts: { awaiting?: string; limit?: number } = {},
): Promise<ThreadState[]> {
  return invoke('list_open_threads', {
    accountId,
    awaiting: opts.awaiting ?? null,
    limit: opts.limit ?? null,
  });
}

export async function listMemoryFacts(
  accountId: string,
  opts: { status?: string; limit?: number } = {},
): Promise<MemoryFact[]> {
  return invoke('list_memory_facts', {
    accountId,
    status: opts.status ?? null,
    limit: opts.limit ?? null,
  });
}

export async function promoteMemoryFact(accountId: string, factId: string): Promise<void> {
  return invoke('promote_memory_fact', { accountId, factId });
}

export async function retireMemoryFact(accountId: string, factId: string): Promise<void> {
  return invoke('retire_memory_fact', { accountId, factId });
}

export async function updateMemoryFact(accountId: string, factId: string, fact: string): Promise<void> {
  return invoke('update_memory_fact', { accountId, factId, fact });
}

export async function deleteMemoryFact(accountId: string, factId: string): Promise<void> {
  return invoke('delete_memory_fact', { accountId, factId });
}

export async function getMemoryCounts(accountId: string): Promise<MemoryCountsSummary> {
  return invoke('get_memory_counts', { accountId });
}

// ── Memory configuration & backfill ──────────────────────────────────────────

export async function getMemoryConfig(): Promise<MemoryConfig> {
  return invoke('get_memory_config');
}

export async function setMemoryConfig(config: MemoryConfig): Promise<void> {
  return invoke('set_memory_config', { config });
}

export async function getTaskConfig(): Promise<TaskConfig> {
  return invoke('get_task_config');
}

export async function setTaskConfig(config: TaskConfig): Promise<void> {
  return invoke('set_task_config', { config });
}

export async function getMemoryBackfillStatus(accountId: string): Promise<BackfillStatus> {
  return invoke('get_memory_backfill_status', { accountId });
}

export async function startMemoryBackfill(accountId: string): Promise<void> {
  return invoke('start_memory_backfill', { accountId });
}

export async function cancelMemoryBackfill(): Promise<void> {
  return invoke('cancel_memory_backfill');
}

export async function resetMemoryExtraction(accountId: string): Promise<number> {
  return invoke('reset_memory_extraction', { accountId });
}

export async function getTaskBackfillStatus(accountId: string): Promise<BackfillStatus> {
  return invoke('get_task_backfill_status', { accountId });
}

export async function startTaskBackfill(accountId: string): Promise<void> {
  return invoke('start_task_backfill', { accountId });
}

export async function cancelTaskBackfill(): Promise<void> {
  return invoke('cancel_task_backfill');
}

export async function resetTaskExtraction(accountId: string): Promise<number> {
  return invoke('reset_task_extraction', { accountId });
}

export async function runMemoryConsolidation(accountId: string): Promise<void> {
  return invoke('run_memory_consolidation', { accountId });
}

// ── Calendar ─────────────────────────────────────────────────────────────────

/** Events overlapping `[rangeStart, rangeEnd)` (unix seconds) for one account.
 *  The calendar surface is per-account only — no unified variant exists. */
export async function getCalendarEvents(
  accountId: string,
  rangeStart: number,
  rangeEnd: number,
): Promise<CalendarEvent[]> {
  return invoke('get_calendar_events', { accountId, rangeStart, rangeEnd });
}

/** Every calendar the account can see (its own, shared with it, subscribed),
 *  primary first. Drives per-calendar colours and the show/hide filter. */
export async function getCalendars(accountId: string): Promise<Calendar[]> {
  return invoke('get_calendars', { accountId });
}

/** Show or hide one calendar in the calendar view. Hidden calendars keep
 *  syncing in the background, so toggling one back on is instant. */
export async function setCalendarVisible(accountId: string, calendarId: string, visible: boolean): Promise<void> {
  return invoke('set_calendar_visible', { accountId, calendarId, visible });
}

/** Create a calendar event on the provider (double-click "New event" flow).
 *  Times are unix seconds; the backend validates (non-empty title, end >
 *  start, attendee shape — max 100) and returns the stored event — for Gmail
 *  with `meetingLink` / `meetingPlatform` already populated from the
 *  auto-added Google Meet. For `recurrence !== 'none'` the returned event is
 *  the recurrence *master*; the next calendar sync expands it into
 *  per-occurrence instances. `timeZone` is the user's IANA zone
 *  (`Intl.DateTimeFormat().resolvedOptions().timeZone`). */
export async function createCalendarEvent(
  accountId: string,
  title: string,
  description: string,
  attendees: string[],
  startTime: number,
  endTime: number,
  recurrence: CalendarRecurrence,
  timeZone: string,
): Promise<CalendarEvent> {
  return invoke('create_calendar_event', {
    accountId,
    title,
    description,
    attendees,
    startTime,
    endTime,
    recurrence,
    timeZone,
  });
}

/** Delete a calendar event on the provider (event-detail dialog). When
 *  `notifyAttendees` is set, Outlook accepts an optional cancellation
 *  `message`; Google always sends its standard cancellation email. For
 *  recurring-series instances `scope` widens the delete to the following
 *  occurrences or the whole series; the default only removes the clicked
 *  occurrence. */
export async function deleteCalendarEvent(
  accountId: string,
  calendarId: string,
  providerEventId: string,
  notifyAttendees: boolean,
  message: string,
  scope: CalendarDeleteScope = 'instance',
): Promise<void> {
  return invoke('delete_calendar_event', {
    accountId,
    calendarId,
    providerEventId,
    notifyAttendees,
    message,
    scope,
  });
}

/** The calendar invite (.ics) carried by an email, or null when the email
 *  has none. */
export async function getCalendarInvite(accountId: string, emailId: string): Promise<CalendarInvite | null> {
  return invoke('get_calendar_invite', { accountId, emailId });
}

/** RSVP to a calendar invite (invite card in the email view). The outcome
 *  says what happened: answered on the provider, imported into the calendar
 *  (with the reply to the organizer), removed, or not possible yet.
 *  Auth-class errors are possible — classify with `isAuthError`. */
export async function rsvpCalendarInvite(
  accountId: string,
  emailId: string,
  response: RsvpChoice,
  timeZone: string,
): Promise<InviteResponseOutcome> {
  return invoke('rsvp_calendar_invite', { accountId, emailId, response, timeZone });
}

/** Import the invite of an email into the primary calendar without answering it. */
export async function addInviteToCalendar(
  accountId: string,
  emailId: string,
  timeZone: string,
): Promise<InviteResponseOutcome> {
  return invoke('add_invite_to_calendar', { accountId, emailId, timeZone });
}

/** Change my answer to an event already in the calendar (event-detail dialog). */
export async function respondToCalendarEvent(
  accountId: string,
  calendarId: string,
  providerEventId: string,
  response: RsvpChoice,
  scope: 'instance' | 'series',
): Promise<void> {
  return invoke('respond_to_calendar_event', { accountId, calendarId, providerEventId, response, scope });
}

/** Open the native `.ics` file picker in Rust and remember the chosen path in
 *  backend state; returns only the display filename (`null` if cancelled). */
export async function pickIcsFile(): Promise<string | null> {
  return invoke('pick_ics_file');
}

/** What importing the last picked `.ics` file into the account's primary
 *  calendar would do, item by item. Nothing is written. */
export async function previewIcsImport(accountId: string, timeZone: string): Promise<IcsImportPreview> {
  return invoke('preview_ics_import', { accountId, timeZone });
}

/** Import the last picked `.ics` file into the account's primary calendar. */
export async function importIcs(accountId: string, timeZone: string): Promise<IcsImportSummary> {
  return invoke('import_ics', { accountId, timeZone });
}

/** Run one calendar sync cycle for the account right now (view open / manual
 *  refresh). Hits the network — can take a few seconds. Returns the number of
 *  events stored. Errors are meaningful (e.g. auth needs re-consent). */
export async function syncCalendarNow(accountId: string): Promise<number> {
  return invoke('sync_calendar_now', { accountId });
}

/** Subscribed ICS feeds of an IMAP account (label + host only; the URL stays
 *  in the secrets vault). */
export async function listCalendarFeeds(accountId: string): Promise<CalendarFeed[]> {
  return invoke('list_calendar_feeds', { accountId });
}

/** Subscribe an IMAP account to a read-only ICS feed. The backend validates
 *  and fetches the URL once, then syncs the new calendar right away. A blank
 *  label takes the feed's own name. */
export async function addCalendarFeed(accountId: string, label: string, url: string): Promise<CalendarFeed> {
  return invoke('add_calendar_feed', { accountId, label, url });
}

/** Unsubscribe from a feed: its calendar, events and stored URL go with it. */
export async function removeCalendarFeed(accountId: string, feedId: string): Promise<void> {
  return invoke('remove_calendar_feed', { accountId, feedId });
}

// Dashboard
export async function getDashboardStats(): Promise<AccountDashboard[]> {
  return invoke('get_dashboard_stats');
}

export async function refreshServerTotal(accountId: string): Promise<RefreshServerTotalResponse> {
  return invoke('refresh_server_total', { accountId });
}

export async function getQueueState(): Promise<AllQueuesState> {
  return invoke('get_queue_state');
}

export async function getStorageStats(): Promise<StorageStats> {
  return invoke('get_storage_stats');
}

// ── Data location ────────────────────────────────────────────────────────────

/** Where EmailOps keeps its data folder (`commands/data_location.rs`). */
export interface DataLocationInfo {
  /** False on mobile, whose sandbox decides where app data lives. */
  supported: boolean;
  path: string;
  defaultPath: string;
  isDefault: boolean;
  /** `EMAILOPS_DATA_DIR` decides the folder; it cannot be moved from the app. */
  setByEnv: boolean;
  /** The folder the data was moved from, until the user dismisses the note. */
  previousPath: string | null;
  sizeBytes: number;
}

/** The folder the data would move to, checked and remembered by the backend. */
export interface PickedDataFolder {
  path: string;
  neededBytes: number;
}

/** Payload of the `data-move-progress` event. */
export interface DataMoveProgress {
  copiedBytes: number;
  totalBytes: number;
}

/** Settings → System. `null` marks what this system or package cannot do. */
export interface SystemIntegration {
  keepRunning: boolean | null;
  openAtLogin: boolean;
  defaultMailApp: boolean | null;
}

export async function getSystemIntegration(): Promise<SystemIntegration> {
  return invoke('get_system_integration');
}

export async function setOpenAtLogin(enabled: boolean): Promise<void> {
  return invoke('set_open_at_login', { enabled });
}

export async function requestDefaultMailApp(): Promise<void> {
  return invoke('request_default_mail_app');
}

/** Lock the app now that unsaved work is saved (see `app-locking`). */
export async function finishLocking(): Promise<void> {
  return invoke('finish_locking');
}

/** The `mailto:` links waiting to be opened, each handed out once. */
export async function takeMailtoRequests(): Promise<string[]> {
  return invoke('take_mailto_requests');
}

export async function getDataLocation(): Promise<DataLocationInfo> {
  return invoke('get_data_location');
}

export async function dismissPreviousDataLocation(): Promise<void> {
  return invoke('dismiss_previous_data_location');
}

/** Open the native folder dialog; `null` when cancelled. */
export async function pickDataFolder(): Promise<PickedDataFolder | null> {
  return invoke('pick_data_folder');
}

/**
 * Move the data to the folder last picked (or back to the default) and
 * restart the app. Only returns on failure, which rejects.
 */
export async function moveDataLocation(toDefault: boolean): Promise<void> {
  return invoke('move_data_location', { toDefault });
}

// ── Backups ──────────────────────────────────────────────────────────────────

/** How often a backup is made, at the chosen hour. */
export type BackupFrequency = 'off' | 'daily' | 'weekly';

/** One backup file on disk. */
export interface BackupCopy {
  name: string;
  /** When the copy was taken, in unix seconds. */
  takenAt: number;
  bytes: number;
}

/** The backup settings and the copies on disk, newest first (`services/backup/mod.rs`). */
export interface BackupStatus {
  /** Local hour, 0 to 23, from which a due copy is made. */
  hour: number;
  /** The local data copy: settings, rules, memory, chats and the rest that exists only here. */
  local: BackupFrequency;
  /** The full database copy. */
  full: BackupFrequency;
  /** Full copies kept, 1 to 3. */
  keep: number;
  localCopies: BackupCopy[];
  fullCopies: BackupCopy[];
}

export interface BackupSettings {
  hour: number;
  local: BackupFrequency;
  full: BackupFrequency;
  keep: number;
}

export async function getBackups(): Promise<BackupStatus> {
  return invoke('get_backups');
}

/** Store the settings; full copies beyond `keep` are deleted right away. */
export async function setBackupSettings({ hour, local, full, keep }: BackupSettings): Promise<BackupStatus> {
  return invoke('set_backup_settings', { hour, local, full, keep });
}

export async function deleteFullBackups(): Promise<BackupStatus> {
  return invoke('delete_full_backups');
}

/** Restore the local data copy `name` (one of `localCopies`); the app restarts when it is done. */
export async function restoreLocalBackup(name: string): Promise<void> {
  return invoke('restore_local_backup', { name });
}

// ── Lenses ───────────────────────────────────────────────────────────────────

export async function listLenses(): Promise<LensSummary[]> {
  return invoke('list_lenses');
}

export async function getLens(lensId: string): Promise<Lens> {
  return invoke('get_lens', { lensId });
}

export async function createLens(input: CreateLensInput): Promise<Lens> {
  return invoke('create_lens', { input });
}

export async function updateLens(lensId: string, input: UpdateLensInput): Promise<Lens> {
  return invoke('update_lens', { lensId, input });
}

export async function deleteLens(lensId: string): Promise<void> {
  return invoke('delete_lens', { lensId });
}

export async function duplicateLens(lensId: string, newName: string): Promise<Lens> {
  return invoke('duplicate_lens', { lensId, newName });
}

export async function listLensTemplates(): Promise<LensTemplate[]> {
  return invoke('list_lens_templates');
}

export async function createLensFromTemplate(templateKey: string, name?: string, accountId?: string): Promise<Lens> {
  return invoke('create_lens_from_template', {
    templateKey,
    name: name ?? null,
    accountId: accountId ?? null,
  });
}

export async function getLensRows(
  lensId: string,
  opts: { sort?: LensSortSpec; filters?: LensColumnFilter[]; limit?: number; offset?: number } = {},
): Promise<LensRowsPage> {
  // Backend SortSpec is `{ key, desc }` — translate from the UI shape.
  const sortPayload = opts.sort ? { key: opts.sort.columnKey, desc: opts.sort.direction === 'desc' } : null;
  return invoke('get_lens_rows', {
    lensId,
    sort: sortPayload,
    filters: opts.filters?.length ? opts.filters : null,
    limit: opts.limit ?? null,
    offset: opts.offset ?? null,
  });
}

/** Rows that failed extraction while one run ran, for the run history. */
export async function listLensRunFailures(lensId: string, runId: string): Promise<LensRunFailure[]> {
  return invoke('list_lens_run_failures', { lensId, runId });
}

/** Distinct values of one Lens column with their row counts (empty cells
 *  first), for the Excel-style column filter. */
export async function getLensColumnValues(lensId: string, key: string): Promise<LensColumnValueCount[]> {
  return invoke('get_lens_column_values', { lensId, key });
}

/** Saves the bar chart drawn above the Lens's table; `null` removes it. */
export async function setLensChart(lensId: string, chart: LensChart | null): Promise<Lens> {
  return invoke('set_lens_chart', { lensId, chart });
}

/** The bars of the Lens's saved chart, over every visible row (none without a chart). */
export async function getLensChartData(lensId: string, filters: LensColumnFilter[]): Promise<LensChartBucket[]> {
  return invoke('get_lens_chart_data', { lensId, filters: filters.length ? filters : null });
}

export async function updateLensRowOverride(
  lensId: string,
  emailId: string,
  overrides: Record<string, unknown>,
): Promise<void> {
  return invoke('update_lens_row_override', { lensId, emailId, overrides });
}

export async function excludeLensRow(lensId: string, emailId: string): Promise<void> {
  return invoke('exclude_lens_row', { lensId, emailId });
}

export async function getExcludedLensRows(
  lensId: string,
  opts?: { limit?: number; offset?: number },
): Promise<LensRowsPage> {
  return invoke('get_excluded_lens_rows', { lensId, limit: opts?.limit, offset: opts?.offset });
}

export async function includeLensRow(lensId: string, emailId: string): Promise<void> {
  return invoke('include_lens_row', { lensId, emailId });
}

export async function runLens(lensId: string, kind?: LensRunKind): Promise<LensRunHandle> {
  return invoke('run_lens', { lensId, kind: kind ?? null });
}

export async function cancelLensRun(lensId: string): Promise<boolean> {
  return invoke('cancel_lens_run', { lensId });
}

export async function getLensStatus(lensId: string): Promise<LensStatus> {
  return invoke('get_lens_status', { lensId });
}

export async function listLensRuns(lensId: string, limit?: number): Promise<LensRunHistoryEntry[]> {
  return invoke('list_lens_runs', { lensId, limit: limit ?? null });
}

export async function reextractLensRow(lensId: string, emailId: string): Promise<void> {
  return invoke('reextract_lens_row', { lensId, emailId });
}

export async function sampleLensScope(scope: LensScope): Promise<LensScopeSample> {
  return invoke('sample_lens_scope', { scope });
}

export async function previewLensExtraction(
  scope: LensScope,
  schema: LensSchema,
  prompt: string,
  sampleSize?: number,
): Promise<LensPreviewRow[]> {
  return invoke('preview_lens_extraction', {
    scope,
    schema,
    prompt,
    sampleSize: sampleSize ?? null,
  });
}

/**
 * Confirm a message is junk and file it in the server's Spam/Junk folder
 * (Gmail `SPAM` label, Outlook Junk Email, the IMAP Junk folder). Resolves to
 * `false` when the account has no server-side Junk folder — the local override
 * is recorded either way.
 */
export async function reportJunkToProvider(accountId: string, emailId: string): Promise<boolean> {
  return invoke('report_junk_to_provider', { accountId, emailId });
}

/** Sender facts for the reading pane: blocked, unsubscribe option (derived
 *  from the headers, which stay in the backend), already unsubscribed. */
export async function getSenderStatus(accountId: string, emailId: string): Promise<SenderStatus> {
  return invoke('get_sender_status', { accountId, emailId });
}

/**
 * Unsubscribe from the list a message came from: a one-click POST to the
 * list's server, or an email from the receiving account. For a `link` option
 * the caller opens the page itself first; this only records it. Contacts a
 * third party — call only after the user confirmed.
 */
export async function unsubscribeFromSender(accountId: string, emailId: string): Promise<UnsubscribeKind> {
  return invoke('unsubscribe_from_sender', { accountId, emailId });
}

/** Block a sender in one account; with `moveExisting` their inbox and archived
 *  mail is filed in Spam too. */
export async function blockSender(
  accountId: string,
  address: string,
  moveExisting: boolean,
): Promise<SenderMoveReport> {
  return invoke('block_sender', { accountId, address, moveExisting });
}

/** Unblock a sender; with `restore` their mail in Spam comes back to the inbox. */
export async function unblockSender(accountId: string, address: string, restore: boolean): Promise<SenderMoveReport> {
  return invoke('unblock_sender', { accountId, address, restore });
}

/** Every blocked sender, or one account's. */
export async function listBlockedSenders(accountId: string | null): Promise<BlockedSender[]> {
  return invoke('list_blocked_senders', { accountId });
}

// ── Shared documents ─────────────────────────────────────────────────────────
// Content crosses as base64 Yjs v1 updates.

export async function listSharedDocs(accountId: string | null): Promise<SharedDoc[]> {
  return invoke('list_shared_docs', { accountId });
}

export async function createSharedDoc(accountId: string, kind: DocKind, title: string): Promise<SharedDoc> {
  return invoke('create_shared_doc', { accountId, kind, title });
}

export async function getSharedDocState(accountId: string, docId: string): Promise<string> {
  return invoke('get_shared_doc_state', { accountId, docId });
}

export async function getSharedDocDiff(accountId: string, docId: string, stateVector: string): Promise<string> {
  return invoke('get_shared_doc_diff', { accountId, docId, stateVector });
}

export async function applySharedDocUpdate(accountId: string, docId: string, update: string): Promise<void> {
  return invoke('apply_shared_doc_update', { accountId, docId, update });
}

/** Share and mail the invitation. Only call after the user confirmed that the
 *  document's changes will be mailed to these addresses automatically. */
export async function shareSharedDoc(
  accountId: string,
  docId: string,
  recipients: string[],
  snapshotHtml: string | null,
): Promise<SharedDoc> {
  return invoke('share_shared_doc', { accountId, docId, recipients, snapshotHtml });
}

export async function acceptSharedDoc(accountId: string, docId: string): Promise<SharedDoc> {
  return invoke('accept_shared_doc', { accountId, docId });
}

export async function leaveSharedDoc(accountId: string, docId: string): Promise<SharedDoc> {
  return invoke('leave_shared_doc', { accountId, docId });
}

/** Delete a document from this install; other participants keep their copies. */
export async function deleteSharedDoc(accountId: string, docId: string): Promise<void> {
  return invoke('delete_shared_doc', { accountId, docId });
}

/** Mail pending changes now. Resolves to whether a message went out. */
export async function flushSharedDoc(accountId: string, docId: string): Promise<boolean> {
  return invoke('flush_shared_doc', { accountId, docId });
}

export async function searchSharedDocs(accountId: string, query: string): Promise<SharedDoc[]> {
  return invoke('search_shared_docs', { accountId, query });
}

export async function listDocFolders(accountId: string): Promise<DocFolder[]> {
  return invoke('list_doc_folders', { accountId });
}

export async function createDocFolder(accountId: string, name: string, parentId: string | null): Promise<DocFolder> {
  return invoke('create_doc_folder', { accountId, name, parentId });
}

export async function renameDocFolder(accountId: string, folderId: string, name: string): Promise<DocFolder> {
  return invoke('rename_doc_folder', { accountId, folderId, name });
}

/** Deletes the folder only: its documents and subfolders move up one level. */
export async function deleteDocFolder(accountId: string, folderId: string): Promise<void> {
  return invoke('delete_doc_folder', { accountId, folderId });
}

export async function moveSharedDoc(accountId: string, docId: string, folderId: string | null): Promise<SharedDoc> {
  return invoke('move_shared_doc', { accountId, docId, folderId });
}

export async function listSharedDocVersions(accountId: string, docId: string): Promise<DocVersion[]> {
  return invoke('list_shared_doc_versions', { accountId, docId });
}

export async function getSharedDocVersion(accountId: string, docId: string, versionId: number): Promise<string> {
  return invoke('get_shared_doc_version', { accountId, docId, versionId });
}

/** A file picked in the native dialog for import into EO Docs. */
export interface PickedImportFile {
  filename: string;
  /** Standard base64. */
  data: string;
}

/** Open the native file dialog for a Word or spreadsheet file; `null` when cancelled. */
export async function pickImportFile(): Promise<PickedImportFile | null> {
  return invoke('pick_import_file');
}

/** Import a spreadsheet file (standard base64) as one EO Docs sheet per tab. */
export async function importSpreadsheet(
  accountId: string,
  filename: string,
  data: string,
  folderId: string | null,
): Promise<SharedDoc[]> {
  return invoke('import_spreadsheet', { accountId, filename, data, folderId });
}

export async function getJunkConfig(): Promise<JunkConfig> {
  return invoke('get_junk_config');
}

export async function setJunkConfig(config: JunkConfig): Promise<void> {
  return invoke('set_junk_config', { config });
}

export async function getJunkStats(accountId: string): Promise<JunkStats> {
  return invoke('get_junk_stats', { accountId });
}

/** A stored tool of an external server (mirrors `services::mcp::McpToolInfo`). */
export interface McpToolInfo {
  name: string;
  /** Sanitized: exactly what the chat model reads. */
  description: string;
  /** Sanitized JSON Schema, serialized. */
  inputSchema: string;
  enabled: boolean;
  /** A refresh found new text or a new schema while the tool was on. */
  changed: boolean;
  /** The chat calls it without asking. */
  alwaysAllow: boolean;
  /** Why the tool cannot be switched on, if it cannot. */
  notOfferable: string | null;
  /** Characters it adds to the chat's system prompt. */
  cost: number;
}

/** An external tool server (mirrors `services::mcp::McpServerInfo`). The list never carries the URL or token. */
export interface McpServerInfo {
  id: string;
  name: string;
  host: string;
  hasUrl: boolean;
  hasToken: boolean;
  /** Whether its tools have been fetched at least once. */
  refreshed: boolean;
  tools: McpToolInfo[];
}

/** Mirrors `services::mcp::McpOverview`. */
export interface McpOverview {
  servers: McpServerInfo[];
  catalogUsed: number;
  catalogLimit: number;
}

/** Mirrors `services::mcp::NewServerInput`. */
export interface NewMcpServerInput {
  name: string;
  url: string;
  token?: string | null;
  /** The host the user confirmed in the privacy notice. */
  disclosureAcceptedHost?: string | null;
}

/** Mirrors `services::mcp::EditServerInput`. A blank URL or token keeps the stored one. */
export interface EditMcpServerInput {
  id: string;
  name: string;
  url?: string | null;
  token?: string | null;
  /** Forget the stored token. */
  clearToken?: boolean;
  disclosureAcceptedHost?: string | null;
}

export async function mcpOverview(): Promise<McpOverview> {
  return invoke('mcp_overview');
}

/** Rejects with `mcp_disclosure_required` until a remote host is confirmed. */
export async function mcpAddServer(input: NewMcpServerInput): Promise<McpServerInfo> {
  return invoke('mcp_add_server', { input });
}

/** Rejects with `mcp_disclosure_required` until a new remote host is confirmed. */
export async function mcpEditServer(input: EditMcpServerInput): Promise<McpServerInfo> {
  return invoke('mcp_edit_server', { input });
}

/** The stored address of a server, for the edit form. `null` when it is gone. */
export async function mcpServerUrl(id: string): Promise<string | null> {
  return invoke('mcp_server_url', { id });
}

export async function mcpRemoveServer(id: string): Promise<void> {
  return invoke('mcp_remove_server', { id });
}

/** Fetch the server's tool list and store it as the new snapshot. */
export async function mcpRefreshTools(id: string): Promise<McpServerInfo> {
  return invoke('mcp_refresh_tools', { id });
}

export async function mcpSetToolEnabled(serverId: string, name: string, enabled: boolean): Promise<void> {
  return invoke('mcp_set_tool_enabled', { serverId, name, enabled });
}

/** Let the chat call one tool without asking, or go back to asking. */
export async function mcpSetToolAlwaysAllow(serverId: string, name: string, always: boolean): Promise<void> {
  return invoke('mcp_set_tool_always_allow', { serverId, name, always });
}
