export type InboxLayout = 'split' | 'full-width';

export interface Account {
  id: string;
  provider: 'gmail' | 'outlook' | 'imap';
  email: string;
  name: string;
  createdAt: number;
  sortOrder: number;
  enabled: boolean;
  syncFromTimestamp: number | null;
  /** Identifies the account wherever accounts are mixed (sidebar, unified inbox, calendar). */
  color: AccountColor;
}

export type AccountColor = 'blue' | 'emerald' | 'amber' | 'purple' | 'rose' | 'cyan' | 'indigo' | 'orange';

/** Sent messages the local DB holds for an account (Rust `AccountSentCount`);
 *  accounts without sent mail are absent. */
export interface AccountSentCount {
  accountId: string;
  sentCount: number;
}

export interface AccountSettings {
  gmailCategories: string[];
  /** Categories for which attachments are downloaded to disk during sync. Empty = on-demand only. */
  autoDownloadAttachmentCategories: string[];
}

/** An account's email signature (Rust `AccountSignature`). `html` is the
 *  sanitized signature; empty means none. `updatedAt` is null until saved. */
export interface AccountSignature {
  accountId: string;
  html: string;
  /** Insert it when composing a new message. */
  useForNew: boolean;
  /** Insert it when replying to or forwarding a message. */
  useForReplies: boolean;
  updatedAt: number | null;
}

/** What the signature editor saves (Rust `SignatureInput`). */
export interface SignatureInput {
  html: string;
  useForNew: boolean;
  useForReplies: boolean;
}

/** Structured reason an embedded (`data:`) image in a signature is refused
 *  (Rust `SignatureImageIssue`). */
export type SignatureImageIssue =
  | { code: 'unsupportedType'; mime: string }
  | { code: 'badEncoding' }
  | { code: 'tooLarge'; bytes: number; maxBytes: number }
  | { code: 'tooWide'; width: number; maxWidth: number }
  | { code: 'unreadable' };

/** Read-only inspection of candidate signature HTML (Rust `SignatureInspection`). */
export interface SignatureInspection {
  sanitizedHtml: string;
  byteLength: number;
  maxBytes: number;
  oversized: boolean;
  emptiedBySanitizer: boolean;
  strippedTags: string[];
  strippedAttributes: string[];
  strippedStyles: string[];
  strippedUrls: string[];
  unresolvedCidImages: boolean;
  remoteImageUrls: string[];
  imageIssue: SignatureImageIssue | null;
}

export interface EmailAttachmentMeta {
  id: string;
  emailId: string;
  accountId: string;
  providerAttachmentId: string;
  filename: string;
  mimeType: string;
  fileSize: number;
  /** Set when the file has been saved to disk (auto-download or previously downloaded). */
  filePath: string | null;
}

export interface Email {
  id: string;
  accountId: string;
  threadId: string;
  messageId: string | null;
  subject: string;
  sender: string;
  senderEmail: string;
  recipients: string[];
  cc: string[];
  body: string;
  snippet: string;
  timestamp: number;
  isRead: boolean;
  triageStatus: TriageStatus | null;
  category: EmailCategory;
  /** 'inbox' | 'sent' | 'spam' | 'trash' | 'archive' | `folder:<serverPath>` — which
   *  mailbox this email lives in (drives move-to-folder eligibility). */
  mailbox: string;
  /** The provider filed this under Sent. Independent of `mailbox`: Gmail
   *  labels self-sent mail INBOX *and* SENT, so `mailbox` reads 'inbox'. */
  isSent: boolean;
  /** Starred (Gmail STARRED, Outlook flag, IMAP \Flagged). Per message; in
   *  the thread-deduped inbox list it means "any message of the thread". */
  isStarred: boolean;
  /** The whole message in bytes, attachments included, as the provider
   *  reported it at sync. `null` when unknown: Outlook reports none, and mail
   *  synced before sizes were stored keeps none. */
  sizeBytes?: number | null;
  /** List rows only: the message has attachments (the `has:attachment`
   *  definition). Absent outside the list. */
  hasAttachments?: boolean;
  /** Search and smart-filter rows: when the row's thread last had activity.
   *  On chronological lists the row is the thread's newest matching email; on
   *  ranked text searches it is the thread's highest-ranking matching email
   *  (ties broken newest first), while dates and within-tier ordering still
   *  follow the thread's latest activity. */
  threadLatestAt?: number;
  /** Ranked text-search rows: match-quality tier (higher sorts first). */
  matchRank?: number;
}

/** What one message adds to its thread: its body minus the history an
 *  earlier message of the thread already holds, as plain text. */
export interface ThreadMessageText {
  emailId: string;
  text: string;
}

export type TriageStatus = 'action_needed' | 'fyi' | 'low_priority';

/** One attendee of a calendar event with their RSVP state. `response` is an
 *  open set — normalize through `attendeeStatusMeta` before mapping to UI. */
export interface CalendarAttendee {
  email: string;
  /** 'accepted' | 'declined' | 'tentative' | 'needsAction' | 'organizer' | provider-specific. */
  response: string;
}

/** One calendar an account can see — its own, shared with it, or subscribed.
 *  Mirrors the Rust `Calendar` struct in `src-tauri/src/models/mod.rs`.
 *  Refreshed from the provider on every sync except `isVisible`, which is the
 *  local show/hide toggle. */
export interface Calendar {
  id: string;
  accountId: string;
  /** Provider calendar id: an address on Google, an opaque id on Graph. */
  providerCalendarId: string;
  name: string;
  /** Provider colour as "#rrggbb", or '' when the provider reported none —
   *  resolve through `calendarColor()` rather than reading this directly. */
  color: string;
  isPrimary: boolean;
  /** 'owner' | 'writer' | 'reader' | 'freeBusyReader' */
  accessRole: string;
  isVisible: boolean;
  sortOrder: number;
  /** The calendar's owner as the provider reports it (Google `dataOwner`,
   *  Graph `owner.address`), or null for a Google primary calendar and ICS
   *  feeds. Meeting reminders skip calendars someone else owns. */
  ownerEmail: string | null;
  /** Host of the ICS feed behind this calendar (IMAP accounts), or null for a
   *  provider-API calendar. Never the URL: that is a credential. */
  feedHost: string | null;
  createdAt: number;
  updatedAt: number;
}

/** A subscribed read-only ICS feed on an IMAP account (Proton Calendar
 *  "share via link", or any published iCalendar URL). Mirrors the Rust
 *  `CalendarFeed` struct; the URL itself stays in the secrets vault. */
export interface CalendarFeed {
  id: string;
  accountId: string;
  label: string;
  host: string;
  createdAt: number;
}

/** A calendar event synced from Gmail / Outlook or expanded from an ICS feed. Mirrors the Rust
 *  `CalendarEvent` struct in `src-tauri/src/models/mod.rs` (camelCase serde).
 *  `description` may contain raw provider HTML (Graph) — treat as UNTRUSTED
 *  and render as plain text only, never via dangerouslySetInnerHTML. */
export interface CalendarEvent {
  id: string;
  accountId: string;
  providerEventId: string;
  calendarId: string;
  title: string;
  description: string;
  location: string;
  /** UTC epoch seconds. */
  startTime: number;
  /** UTC epoch seconds (exclusive end). */
  endTime: number;
  isAllDay: boolean;
  /** Provider's original IANA timezone (e.g. "Europe/Madrid"); empty when unknown. */
  timezone: string;
  organizer: string;
  attendees: CalendarAttendee[];
  /** Extracted join URL (https only, validated backend-side). */
  meetingLink: string | null;
  /** "meet" | "teams" | "webex" | "zoom" | "gotomeeting" | "jitsi" | "other" */
  meetingPlatform: string | null;
  /** "confirmed" | "tentative" */
  status: string;
  /** Provider web link to open the event in the provider's own calendar UI. */
  htmlLink: string | null;
  /** Set when the upcoming-meeting notification fired for this event. */
  notifiedAt: number | null;
  /** Non-null when the event is an instance of a recurring series (the
   *  provider id of the series master). */
  recurringEventId: string | null;
  createdAt: number;
  updatedAt: number;
}

/** A calendar invite (.ics) attached to an email, as parsed by
 *  `get_calendar_invite`. Times are UTC epoch seconds. */
export interface CalendarInvite {
  uid: string;
  summary: string;
  location: string;
  organizer: string;
  startTime: number;
  endTime: number;
  isAllDay: boolean;
  /** Raw RRULE value, e.g. "FREQ=WEEKLY;BYDAY=TU"; null when one-off. */
  recurrence: string | null;
  /** iCalendar METHOD — "REQUEST" | "CANCEL" | … */
  method: string;
  /** A broadcast (`METHOD:PUBLISH`) or an event without ORGANIZER: nobody to answer. */
  isPublish: boolean;
  /** Where an answer goes: the organizer, unless this is a publish or I am the organizer. */
  replyTo: string | null;
  /** The organizer sent this very email. */
  organizerIsSender: boolean;
}

/** An answer to a calendar invite. */
export type RsvpChoice = 'accepted' | 'declined' | 'tentative';

/** What `rsvp_calendar_invite` / `add_invite_to_calendar` did. */
export type InviteResponseOutcome =
  | { kind: 'responded'; replySentTo: string | null }
  | { kind: 'imported'; replySentTo: string | null; replyError: string | null }
  | { kind: 'removed'; replySentTo: string | null; replyError: string | null }
  | { kind: 'alreadyInCalendar' }
  | { kind: 'notYetInCalendar' }
  | { kind: 'cannotImport'; reason: string; reasonDetail: string | null };

export type IcsImportItemStatus = 'importable' | 'alreadyInCalendar' | 'unsupported';

export interface IcsImportPreviewItem {
  uid: string;
  title: string;
  /** UTC epoch seconds. */
  startTime: number;
  endTime: number;
  isAllDay: boolean;
  /** Raw RRULE value; null when one-off. */
  recurrence: string | null;
  status: IcsImportItemStatus;
  /** Code of why the item is unsupported (`calendar:import.reason.*`). */
  reason: string | null;
  reasonDetail: string | null;
}

/** What importing an .ics file would do, without doing it. */
export interface IcsImportPreview {
  fileName: string;
  items: IcsImportPreviewItem[];
}

export interface IcsImportFailure {
  title: string;
  reason: string;
}

export interface IcsImportSummary {
  imported: number;
  alreadyPresent: number;
  unsupported: number;
  failed: IcsImportFailure[];
}
export type EmailCategory = 'primary' | 'social' | 'updates' | 'forums' | 'promotions';

export interface DraftAttachment {
  id: string;
  draftId: string;
  filePath: string;
  filename: string;
  mimeType: string;
}

export interface Draft {
  id: string;
  emailId: string | null;
  accountId: string;
  toAddresses: string[];
  ccAddresses: string[];
  /** Empty for drafts saved before blind copies were kept. */
  bccAddresses: string[];
  subject: string;
  body: string;
  bodyHtml: string | null;
  aiGenerated: boolean;
  status: 'draft' | 'sent';
  /** Id of the matching draft in the provider's Drafts folder, or null when local-only. */
  providerDraftId: string | null;
  attachments: DraftAttachment[];
  createdAt: number;
  updatedAt: number;
}

export interface EmailThread {
  threadId: string;
  emails: Email[];
  subject: string;
  participants: string[];
  lastTimestamp: number;
}

export interface SyncStatus {
  accountId: string;
  status: 'idle' | 'syncing' | 'error';
  lastSyncAt: number | null;
  error: string | null;
}

// Smart filters

export interface FilterSuggestion {
  value: string;
  count: number;
}

export interface QuickFilterStats {
  topDomains: FilterSuggestion[];
  topSenders: FilterSuggestion[];
}

export type FilterType = 'domain' | 'sender' | 'priority' | 'intent' | 'topic' | 'company' | 'attachment_ext';

export type ContactKind = 'person' | 'automated';

export type ContactSort = 'last' | 'total' | 'received' | 'sent' | 'name' | 'score';

export interface Contact {
  email: string;
  name: string;
  /** Total emails (received + sent). */
  emailCount: number;
  /** Unix timestamp (seconds) of the most recent inbound or outbound email. */
  lastTimestamp?: number | null;
  /** Inbound count (emails from this contact to the user). */
  receivedCount?: number;
  /** Outbound count (emails the user sent including this contact in to/cc). */
  sentCount?: number;
  firstTimestamp?: number | null;
  /** Most-frequent company tag (TLD-stripped). */
  company?: string | null;
  /** "person" | "automated". */
  kind?: ContactKind | string;
  /** Email domain (lowercased). */
  domain?: string;
  /** Relationship strength 0-100. */
  relationshipScore?: number;
}

export interface ContactsQuery {
  search?: string;
  kind?: ContactKind | 'all';
  company?: string;
  domain?: string;
  sort?: ContactSort;
  offset?: number;
  limit?: number;
}

export interface ContactsPage {
  items: Contact[];
  total: number;
  hasMore: boolean;
}

export interface ContactDetail {
  contact: Contact;
  aliases: string[];
}

export interface CompanyContactsGroup {
  company: string | null;
  contacts: Contact[];
  totalEmails: number;
  lastTimestamp: number | null;
}

export interface SmartFilter {
  type: FilterType;
  value: string;
  count: number;
}

export interface SmartFilterPref {
  id: string;
  filterType: string;
  filterValue: string;
  status: 'pinned' | 'removed';
  accountId: string;
}

export interface SmartFilterSuggestion {
  filterType: string;
  filterValue: string;
  count: number;
}

export interface ActiveFilter {
  type: FilterType;
  value: string;
}

export type TagFilterType = 'priority' | 'intent' | 'topic' | 'company';

export interface TagCriterion {
  tagType: TagFilterType;
  tagValue: string;
}

export type VirtualCategoryColor = 'blue' | 'emerald' | 'amber' | 'purple' | 'rose' | 'cyan' | 'indigo' | 'orange';

export interface VirtualCategory {
  id: string;
  name: string;
  tags: TagCriterion[];
  hideFromPrimary: boolean;
  color: VirtualCategoryColor;
  enabled: boolean;
  /** Account IDs this virtual category applies to. Empty (`[]`) means All accounts;
   *  non-empty means exclusive to those accounts. */
  accountIds: string[];
  /** When `accountIds` is non-empty, whether this virtual category also appears in the
   *  unified "All accounts" view (scoped to `accountIds`, with a top banner naming them).
   *  Defaults to `true`. */
  showInAllAccounts: boolean;
}

export interface ScopedTagExclude {
  accountIds: string[];
  tags: TagCriterion[];
}

export interface InboxTagFilter {
  includeGroups: TagCriterion[][];
  excludeTags: TagCriterion[];
  accountIds?: string[];
  scopedExcludes?: ScopedTagExclude[];
}

export interface InboxTabCountQuery {
  key: string;
  category: EmailCategory | null;
  tagFilter: InboxTagFilter | null;
}

export type InboxTabKey =
  | { kind: 'all' }
  | { kind: 'category'; category: EmailCategory }
  | { kind: 'virtual'; id: string };

/** Where a page of a list with a query continues. Opaque to the UI: it comes
 *  from one page and goes back with the next. */
export interface ThreadCursor {
  rank?: number;
  threadTs: number;
  timestamp: number;
  id: string;
}

export interface FilteredEmailsResult {
  emails: Email[];
  totalCount: number;
  /** Email id → when that row's thread last had activity (see `Email.threadLatestAt`). */
  threadLatestAt?: Record<string, number>;
  /** Email id → match-quality tier for ranked text searches (see `Email.matchRank`). */
  matchRanks?: Record<string, number>;
}

// Attachment types

export interface AttachmentRule {
  id: string;
  accountId: string;
  name: string;
  senderEmailPattern: string | null;
  subjectPattern: string | null;
  filenamePattern: string | null;
  tags: string[];
  enabled: boolean;
  /** Hold only the newest copy of each file name in a thread. */
  keepLatestPerThread: boolean;
  createdAt: number;
  updatedAt: number;
}

/** A candidate attachment rule mined from recurring document attachments. */
export interface AttachmentRuleSuggestion {
  id: string;
  accountId: string;
  name: string;
  senderEmailPattern: string;
  filenamePattern: string | null;
  tags: string[];
  emailCount: number;
  firstSeen: number;
  lastSeen: number;
  sampleFilenames: string[];
  status: 'pending' | 'accepted' | 'dismissed';
  createdAt: number;
  updatedAt: number;
}

export interface Attachment {
  id: string;
  accountId: string;
  emailId: string;
  ruleId: string;
  /** Name of the rule that saved it; null only if the rule row is gone. */
  ruleName: string | null;
  gmailAttachmentId: string;
  filename: string;
  mimeType: string;
  fileSize: number;
  filePath: string;
  tags: string[];
  senderEmail: string;
  subject: string;
  emailTimestamp: number;
  createdAt: number;
}

/** Why one attachment of a bulk download was not copied. */
export type DownloadSkipReason = 'not_found' | 'file_missing' | 'unreadable' | 'copy_failed';

export interface SkippedDownload {
  attachmentId: string;
  reason: DownloadSkipReason;
}

/** What a bulk download copied into `dest`, and what it skipped and why. */
export interface BulkDownloadSummary {
  dest: string;
  copied: number;
  skipped: SkippedDownload[];
}

export interface AiConfig {
  provider: 'ollama' | 'openrouter' | 'llamacpp' | 'openai_compatible';
  model: string;
  embeddingModel: string;
  /** The OpenRouter embedding model that passed the dimension check, if any. */
  openRouterValidatedEmbeddingModel: string | null;
  /** The models to offer when switching to each provider: the ones it was
   *  last saved with (for the saved provider, the ones in use). Null when
   *  nothing usable is known; an empty embedding model is OpenRouter's "none". */
  remembered: Record<AiConfig['provider'], { model: string | null; embeddingModel: string | null }>;
  monthlyBudgetUsd: number;
  periodStart: number;
  hasApiKey: boolean;
  thinkingEnabled: boolean;
  zeroDataRetention: boolean;
  /** The OpenAI-compatible server's saved settings. */
  server: {
    baseUrl: string | null;
    hasApiKey: boolean;
    embeddingSource: 'server' | 'inapp' | 'openrouter';
    contextWindow: number;
    /** Chunks per embeddings request to the server, 1 to 64. */
    embeddingBatchSize: number;
    disclosedHost: string | null;
  };
}

/** A kind of AI background work that uses the configured provider
 *  (`services::ai_activity::AiWorkKind`, minus the kinds that do not). */
export type AiWorkKind =
  | 'embeddingsRebuild'
  | 'embeddingsGeneration'
  | 'classification'
  | 'memoryExtraction'
  | 'taskExtraction'
  | 'lensExtraction';

/** One running or queued task that uses the AI provider. */
export interface AiWorkItem {
  kind: AiWorkKind;
  /** False while the task waits in the queue. */
  running: boolean;
  /** Asked to stop and not finished yet. */
  stopping: boolean;
  /** Emails done out of the batch in hand, for the kinds that report it. */
  progress: { current: number; total: number } | null;
}

/** What `get_ai_provider_activity` answers. */
export interface AiProviderActivity {
  /** The provider in use (the saved one). */
  provider: string;
  /** Where embedding work sends mail: `provider`, or the OpenAI-compatible
   *  server's embedding source. */
  embeddingProvider: string;
  items: AiWorkItem[];
}

/** A model entry in the curated llama.cpp download catalog. */
export interface CatalogModel {
  id: string;
  displayName: string;
  kind: 'chat' | 'embedding';
  sizeBytes: number;
  contextWindow: number;
  license: string;
  minRamGb: number;
  recommended: boolean;
  supportsTools: boolean;
  /** True when this model's GGUF is already on disk. */
  isLocal: boolean;
  /** True when the local file is a symlink to a file elsewhere on disk
   * (via linkLocalModel) rather than a downloaded copy. Only meaningful
   * when isLocal is true. */
  isLinked: boolean;
}

/** A GGUF file that is already downloaded locally. */
export interface LocalModel {
  id: string;
  displayName: string;
  kind: 'chat' | 'embedding';
  path: string;
  sizeBytes: number;
  isLinked: boolean;
}

/** Progress event payload emitted during a model download. */
export interface ModelDownloadProgress {
  modelId: string;
  downloadedBytes: number;
  totalBytes: number;
  /** "downloading" | "verifying" | "complete" | "error" | "cancelled" */
  status: string;
  error?: string;
}

/** What the configured chat model of the embedded runtime is doing
 *  (`get_chat_model_status`). `notApplicable`: another provider, or no
 *  embedded runtime on this machine. `downloading` covers the checksum step. */
export type ChatModelStatus =
  | { kind: 'notApplicable' }
  | { kind: 'ready'; modelId: string }
  | { kind: 'downloading'; modelId: string; displayName: string }
  | {
      kind: 'notDownloaded';
      modelId: string;
      displayName: string;
      /** What a stopped download left on disk; 0 when none was started. */
      partialBytes: number;
      totalBytes: number;
      /** False for a model outside the catalog. */
      downloadable: boolean;
    };

export interface AiUsageSummary {
  totalCostUsd: number;
  totalPromptTokens: number;
  totalCompletionTokens: number;
  totalCalls: number;
  periodStart: number;
  budgetUsd: number;
}

export interface AiModelInfo {
  id: string;
  name: string;
  pricing: {
    prompt: number;
    completion: number;
    request: number;
  };
}

export interface EmailTag {
  emailId: string;
  tagType: string;
  tagValue: string;
  confidence: number | null;
  createdAt: number;
}

/** Priority scoring for a tag (per account). `priorityScore` is computed by
 *  the backend at query time from `sentCount`, `receivedCount`, and
 *  `lastActivityAt` — so the formula can be tuned without a migration. */
export interface TagPriority {
  tagType: string;
  tagValue: string;
  sentCount: number;
  receivedCount: number;
  lastActivityAt: number | null;
  priorityScore: number;
}

/** One tag value plus the number of threads carrying it, for a single
 *  `tagType`. Computed live from `email_tags` by `get_tag_stats` — unlike
 *  `SmartFilter`, which serves the cached `smart_filter_suggestions` table. */
export interface TagStat {
  /** Account whose threads this count covers. Null when the caller asked for
   *  values aggregated across the whole scope. */
  accountId: string | null;
  tagValue: string;
  count: number;
  /** Share of this tag's messages the user sent — the strongest signal that
   *  the tag matters to them. */
  sentShare: number;
  /** Share the user has read. Weaker than replying, but it separates mail
   *  they consume from mail they ignore. */
  readShare: number;
  /** Newest message carrying this tag, unix seconds. */
  lastActivityAt: number | null;
  /** Engagement decayed by recency, 0..1. Drives the board's block order. */
  score: number;
}

/** Everyone other than the account owner in a thread, most recently active
 *  first. Display names where the mail carried one, addresses otherwise. */
export interface ThreadParticipants {
  threadId: string;
  names: string[];
}

/** Slice of the mailbox a board query looks at. Both fields are optional
 *  narrowings — omitted means "every category, all of time". */
export interface EmailWindow {
  /** Categories to include. Empty means every category. */
  categories?: string[];
  /** Case-insensitive substring the tag value must contain. Blank means no
   *  filter — it reaches values that ranking would never surface. */
  search?: string | null;
  /** Inclusive lower bound, unix seconds. */
  since?: number | null;
  /** Exclusive upper bound, unix seconds. */
  until?: number | null;
  /** Also drop mail the detector called graymail. Spam and phishing are always
   *  excluded; bulk mail is the user's call. */
  hideGraymail?: boolean;
  /** Count and list a thread under the tag of its newest classified message
   *  only, so it lands in one board block. Off, a thread matches every tag any
   *  of its messages carries (the inbox filter rule). */
  latestTagOnly?: boolean;
  /** Count by the list's rules, for the sidebar: folders in, flagged mail in. */
  matchList?: boolean;
}

export interface ClassificationConfig {
  enabled: boolean;
  classifyPrevious: boolean;
  intents: string[];
  topics: string[];
  /** Gmail inbox categories to classify. Empty = all. Default: ["primary"]. */
  categories: string[];
}

export interface ClassificationRule {
  id: string;
  accountId: string;
  name: string;
  senderPattern: string | null;
  subjectPattern: string | null;
  priority: string;
  intent: string;
  topic: string;
  enabled: boolean;
  createdAt: number;
  updatedAt: number;
}

export interface AiLogEntry {
  provider: string;
  model: string;
  operation: string;
  promptTokens: number;
  completionTokens: number;
  costUsd: number;
  status: string;
  timestamp: number;
}

// Chat-with-your-emails

export interface ChatConversation {
  id: string;
  accountId: string;
  title: string;
  createdAt: number;
  updatedAt: number;
}

export interface ChatMessageSource {
  citationNumber: number;
  emailId: string;
  relevanceScore: number | null;
  subject: string;
  sender: string;
  senderEmail: string;
  timestamp: number;
  /** The chunk of body text that was actually fed to the LLM for this citation. */
  bodyExcerpt?: string | null;
}

export type ChatRole = 'user' | 'assistant' | 'system';

/** A suggested request for an empty conversation (`get_chat_starters`). The
 * frontend words it from `kind` + the parameters in the UI language. */
export interface ChatStarter {
  kind: 'today' | 'reply' | 'sender' | 'thread' | 'thisWeek' | 'draft';
  /** `send` sends it on click; `prefill` puts a sentence stem in the input. */
  action: 'send' | 'prefill';
  senderName?: string;
  subject?: string;
  /** The thread a `reply` starter is about; the turn is grounded in it. */
  threadId?: string;
}

export interface ChatMessage {
  id: string;
  conversationId: string;
  role: ChatRole;
  content: string;
  model: string | null;
  tokenCount: number | null;
  latencyMs: number | null;
  createdAt: number;
  sources: ChatMessageSource[];
  /** Reasoning trace attached after streaming completes (null for older rows). */
  trace?: ChatTrace | null;
  /** Structural allowlist: email IDs every tool in this turn handed to the
   *  LLM. The MarkdownContent renderer validates `email://EMAIL_ID` links
   *  against it — ids the tools never produced are dropped (and a warning
   *  logged) so hallucinated references can't open arbitrary emails.
   *  Empty on user / system messages and on pre-migration assistant rows. */
  referencedEmailIds?: string[];
  /** Same shape as `referencedEmailIds` but for draft IDs — the allowlist
   *  for `draft://DRAFT_ID` re-open-the-draft chips. */
  referencedDraftIds?: string[];
}

export interface ChatStreamEvent {
  messageId: string;
  conversationId: string;
  token: string;
  done: boolean;
  error?: string | null;
  tokenCount?: number | null;
  latencyMs?: number | null;
  /** When true, `token` REPLACES the bubble content instead of appending.
   *  Used by the backend's contradiction-guard retry, whose corrected answer
   *  must overwrite the wrong answer that already streamed live. */
  replace?: boolean | null;
}

export interface ChatSourcesEvent {
  messageId: string;
  conversationId: string;
  sources: ChatMessageSource[];
}

/** Coarse processing stage of an in-flight chat turn. Drives the LM Studio-style
 *  "Processing…" status the bubble shows before any answer tokens arrive.
 *  Mirrors the Rust `ChatPhase` enum (camelCase serde). */
export type ChatPhase =
  | 'queued'
  | 'routing'
  | 'retrieving'
  | 'searchingContacts'
  | 'searchingEmails'
  | 'retrievingEmail'
  | 'generatingDraft'
  | 'runningTools'
  | 'researching'
  | 'readingDocument'
  | 'generating';

/** Progress of a research-mode turn, fired on `chat-research-progress`.
 *  Mirrors `ChatResearchProgressEvent` in Rust. */
export interface ChatResearchProgressEvent {
  messageId: string;
  conversationId: string;
  stage: 'gathering' | 'reading' | 'condensing' | 'writing';
  batch: number;
  batches: number;
  emailsRead: number;
  emailsTotal: number;
  /** Matches found so far. */
  matches?: number;
  /** The latest few matches, newest last. */
  recent?: ResearchMatchPreview[];
}

/** One match as the research progress shows it. Mirrors `ResearchMatchPreview`. */
export interface ResearchMatchPreview {
  emailId: string;
  date: string;
  subject: string;
  finding: string;
  /** Emails of this conversation that matched. */
  emails: number;
}

/** How a research answer is delivered. Mirrors `ReportMode` in Rust. */
export type ResearchMode = 'list' | 'count' | 'analysis';

/** What a research-mode turn read. Mirrors `ResearchTrace` in Rust. */
export interface ResearchTrace {
  /** How the answer was delivered; absent on older traces (a report). */
  mode?: ResearchMode;
  nCtx: number;
  /** Emails gathered for reading (what the estimate counted). */
  plannedEmails: number;
  searchHits: number;
  semanticHits: number;
  /** Emails read — fewer than `plannedEmails` when the user stopped it. */
  emailsAnalyzed: number;
  batches: number;
  failedBatches: number;
  findings: number;
  relevantEmails: number;
  condenseCalls: number;
  stopped: boolean;
  gatherMs: number;
  mapMs: number;
  condenseMs: number;
  reduceMs: number;
}

/** What a research run would read, for the user to confirm. Mirrors
 *  `ResearchEstimate` in Rust. */
export interface ResearchEstimate {
  estimateId: string;
  emails: number;
  batches: number;
  seconds: number;
  /** How the answer will be delivered: a list or a count written from the
   *  matches (no report call), or a written report. */
  mode: ResearchMode;
  /** The filter the gather ran, as `search_emails` arguments; null when the
   *  question is gathered by meaning. */
  filter: Record<string, unknown> | null;
}

export interface ChatPhaseEvent {
  messageId: string;
  conversationId: string;
  phase: ChatPhase;
}

/** Trace + email-ref allowlist payload, fired on `chat-trace` once the
 *  turn finalizes. Mirrors `ChatTraceEvent` in Rust. The email refs
 *  piggyback on this event because both are computed at the same end-of-turn
 *  point — see the note in `ChatTraceEvent`'s Rust doc-comment. */

export interface SendChatResponse {
  userMessage: ChatMessage;
  assistantMessage: ChatMessage;
}

// Chat reasoning trace — mirrors the Rust `ChatTrace` and related structs in
// `src-tauri/src/models/mod.rs`. Rendered as a collapsible block in the UI so
// the user can see how an answer was produced.

export type RouteMode = 'rag_first' | 'tools_first';

export interface RouteDecision {
  mode: RouteMode;
  reason: string;
  matchedKeywords: string[];
  /** "heuristic" | "llm" | "forced" */
  classifier: string;
}

export interface RetrievalTrace {
  vectorHits: number;
  ftsHits: number;
  fusedTopK: number;
  elapsedMs: number;
  vectorFallback: boolean;
  /** Gmail categories searched for this turn. Empty = all categories. */
  categories?: string[];
  /** Candidates collapsed away by thread-dedup. */
  threadDedupCollapsed?: number;
  /** Sub-step timings (ms). Undefined when the step didn't run. */
  queryRewriteMs?: number | null;
  embeddingMs?: number | null;
  vecSearchMs?: number | null;
  ftsSearchMs?: number;
  fetchMs?: number;
  rerankMs?: number | null;
  rerankTimedOut?: boolean;
  expansionMs?: number;
}

export interface ToolCallTrace {
  name: string;
  /** Tool-loop round that issued this call (0-based). -1 for preseeded
   * shortcut tools that run before the LLM loop. Lets the UI render tool and
   * LLM calls in true execution order. */
  round: number;
  arguments: unknown;
  resultPreview: string;
  resultChars: number;
  elapsedMs: number;
}

/** One LLM round-trip — either a tool-call round or the final streaming call. */
export interface LlmCallTrace {
  /** "tool_round" | "final_stream" */
  kind: string;
  /** Round index within the tool loop (0-based). -1 for the final stream. */
  round: number;
  latencyMs: number;
  /** Number of tool calls the model requested in this round (0 for final stream). */
  toolCallsRequested?: number;
  /** True if this call errored (timed out, parser failed, etc.). */
  failed?: boolean;
  /** Prompt tokens evaluated for this call (prefill size). Absent when the
   * provider doesn't report token counts. */
  promptTokens?: number | null;
  /** Wall-clock ms spent in prompt prefill before the first sampled token.
   * Only the embedded llama.cpp backend reports this. */
  prefillMs?: number | null;
  /** Prompt tokens served from a reused KV-cache prefix instead of being
   * re-evaluated. Absent when the provider doesn't report cache reuse. */
  cachedPromptTokens?: number | null;
  /** Which `PrefixPlan` the actor took for this call: `"Extend"` (within-
   *  conversation suffix-append), `"RestartFromAnchor"` (different prompt
   *  but the system anchor matched — the cross-conversation good case), or
   *  `"ColdPrefill"` (anchor stale / route flip / first call). Embedded
   *  llama.cpp only; HTTP providers and old persisted traces leave it null. */
  prefixPlan?: string | null;
  /** Token length of the system anchor (seq 2) BEFORE this call. When this
   *  is > 0 and the plan is `ColdPrefill`, the anchor was wiped mid-call —
   *  the route-flip failure mode the UI surfaces with a 🔥 badge. */
  sysCachedBefore?: number | null;
  /** Token length of the system anchor AFTER this call. */
  sysCachedAfter?: number | null;
  /** Length of the invariant system prefix the actor used (the `sys_tok`
   *  boundary from `system_prefix_bytes`). 0 when no anchor info was passed. */
  systemPrefixTokens?: number | null;
  /** Token boundary up to which seq 0 holds the stable prompt prefix.
   *  Everything past it is the volatile generation header on seq 1. */
  stableTokens?: number | null;
  /** Tokens dropped from the FRONT of the prompt to fit n_ctx. Non-zero
   *  when the prompt grew past `n_ctx − generation reserve` and had to be
   *  truncated. When this is > 0, the cold prefill is caused by running
   *  out of context, not by anchor / sys_prefix_bytes failures. */
  droppedFrontTokens?: number | null;
  /** Dev-only: full formatted prompt sent to the model for this call.
   * Populated only in debug builds (cfg(debug_assertions)). */
  input?: string | null;
  /** Dev-only: model's response (content + tool_calls, or streamed answer). */
  output?: string | null;
}

/** Mirrors `HelpTrace` on the Rust side: the guides lookup of one turn. */
export interface HelpTrace {
  /** Language the sections were served in. */
  lang: string;
  /** Distinct sections FTS + vector search returned before the gate. */
  candidates: number;
  /** Sections that passed the similarity gate and rode in the prompt. */
  included: number;
  topSimilarity?: number | null;
  vectorAvailable: boolean;
  elapsedMs: number;
  chunkIds?: string[];
}

export interface ChatTrace {
  route: RouteDecision;
  retrieval?: RetrievalTrace | null;
  toolCalls: ToolCallTrace[];
  model: string;
  totalElapsedMs: number;
  /** Time spent in the full tool-call loop (all rounds combined). */
  toolLoopMs?: number;
  /** Time spent streaming the final assistant answer. Undefined when the
   * answer came directly from the tool loop. */
  llmStreamingMs?: number | null;
  /** Per-LLM-call latency breakdown — each tool round + the final stream. */
  llmCalls?: LlmCallTrace[];
  /** What the EmailOps-help lookup (bundled guides) did this turn. */
  help?: HelpTrace | null;
  /** Research-mode stats; absent on an ordinary turn. */
  research?: ResearchTrace | null;
  /** The turn in execution order, built by the backend
   *  (`services::chat::trace_steps`) — the one ordering the reasoning panel,
   *  the CLI and the eval report all walk. */
  steps: TraceStep[];
  /** User skills applied before the model ran (mirrors `AppliedSkill`). */
  appliedSkills?: { name: string; via: 'slash' | 'planner' }[];
  /** What was cut from the prompt to fit the context window; absent when
   *  nothing was. */
  budget?: BudgetTrace | null;
  /** The answer stopped at the model's token limit, so it ends mid-way. */
  answerTruncated?: boolean;
  /** The user's draft rode in this turn: its size, never its text. */
  draft?: DraftTrace | null;
  /** Attachment `ns/id` keys handed to the LLM by `get_attachments` this turn. */
  referencedAttachmentIds?: string[];
}

/** Mirrors `DraftKind`: which composer a draft in the chat's context comes from. */
export type DraftKind = 'new' | 'reply' | 'replyAll';

/** Mirrors `ChatDraftContext`: the draft the user is writing, sent with a chat
 *  turn as read-only context. `body` is the user's own text, without the
 *  EmailOps signature. */
export interface ChatDraftContext {
  kind: DraftKind;
  subject: string;
  to: string[];
  cc: string[];
  body: string;
  /** The email a reply answers; absent on a new email and on a reply from
   *  another account than the chat's. */
  replyToEmailId?: string | null;
}

/** Mirrors `DraftTrace`. */
export interface DraftTrace {
  kind: DraftKind;
  chars: number;
  tooLong: boolean;
}

/** Mirrors `BudgetCut`: one thing cut from a chat prompt, in the order applied. */
export type BudgetCut =
  | { kind: 'historySources'; messages: number }
  | { kind: 'historyTurns'; messages: number }
  | { kind: 'openThread'; chars: number }
  | { kind: 'sourceExcerpts'; charsPerEmail: number }
  | { kind: 'sourcesDropped'; emails: number }
  | { kind: 'toolResults'; results: number; charsDropped: number; keptChars?: number };

/** Mirrors `BudgetTrace`: how a turn's prompt was fitted to the window. */
export interface BudgetTrace {
  nCtx: number;
  replyReserve: number;
  estimatedPromptTokens: number;
  cuts: BudgetCut[];
  /** False when the prompt exceeded the window even after every cut. */
  fits: boolean;
}

/** Mirrors `KvCacheStats`: prompt tokens served from the KV cache. */
export interface KvCacheStats {
  cached: number;
  total: number;
  /** Whole-number percentage served from cache. */
  pct: number;
}

/** Mirrors `CacheAction`: what one LLM call did to the prompt cache. */
export interface CacheAction {
  kind: 'extend' | 'anchor-hit' | 'wiped' | 'cold-fresh';
  /** One-line explanation (English, from the backend). */
  detail: string;
}

/** Mirrors `TraceStep`. `llm` / `tool` index into `llmCalls` / `toolCalls`. */
export type TraceStep =
  | { type: 'route' }
  | { type: 'research' }
  | { type: 'retrieval' }
  | { type: 'help' }
  | { type: 'skill' }
  | { type: 'budget' }
  | { type: 'llm'; index: number; kvCache: KvCacheStats | null; cacheAction: CacheAction | null }
  | { type: 'tool'; index: number };

export interface ChatRenamedEvent {
  conversationId: string;
  title: string;
}

export interface ChatTraceEvent {
  messageId: string;
  conversationId: string;
  trace: ChatTrace;
  /** Email IDs aggregated across every tool call this turn. Frontend uses
   *  it as the `email://EMAIL_ID` validation allowlist. Empty on the
   *  RagFirst route (no tools ran). */
  referencedEmailIds?: string[];
  /** Same for draft IDs (`draft://DRAFT_ID` allowlist). */
  referencedDraftIds?: string[];
}

// ── Memory subsystem ─────────────────────────────────────────────────────────

/** Pending action item persisted in the memory subsystem. */
export interface PendingTask {
  id: string;
  accountId: string;
  title: string;
  detail: string | null;
  /** "extracted" | "chat" | "user" */
  source: string;
  sourceEmailId: string | null;
  sourceThreadId: string | null;
  assignee: string;
  /** "open" | "done" | "snoozed" | "dismissed" */
  status: string;
  /** "low" | "normal" | "high" */
  priority: string;
  dueAt: number | null;
  completedAt: number | null;
  /** Company tag derived from the recipient domain stem (TLD stripped). */
  company: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface CreatePendingTaskRequest {
  accountId: string;
  title: string;
  detail?: string | null;
  priority?: string | null;
  dueAt?: number | null;
  sourceEmailId?: string | null;
  sourceThreadId?: string | null;
  source?: string | null;
  company?: string | null;
}

/** Per-thread state: who owes the next reply, deadlines, latest touchpoints. */
export interface ThreadState {
  accountId: string;
  threadId: string;
  /** "user" | "them" | "resolved" | "unknown" */
  awaiting: string;
  lastInboundAt: number | null;
  lastOutboundAt: number | null;
  lastTouchedAt: number;
  summary: string | null;
  commitment: string | null;
  deadlineAt: number | null;
  participants: string[];
  updatedAt: number;
}

export interface TaskCountsSummary {
  totalOpen: number;
  overdue: number;
  dueToday: number;
  awaitingThem: number;
}

/** A durable memory fact about the user, a contact, a domain, or a project. */
export interface MemoryFact {
  id: string;
  accountId: string;
  /** "user" | "contact" | "domain" | "project" */
  subjectKind: string;
  subjectKey: string;
  fact: string;
  /** "extraction" | "user" | "consolidation" */
  source: string;
  sourceEmailId: string | null;
  confidence: number;
  score: number;
  /** "candidate" | "promoted" | "retired" */
  status: string;
  lastUsedAt: number | null;
  /** "personal" | "professional" | null */
  domain: string | null;
  /** "atemporal" | "deciduous" | null */
  vigency: string | null;
  /** Company tag derived from the recipient domain stem (TLD stripped). */
  company: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface MemoryCountsSummary {
  total: number;
  promoted: number;
  candidate: number;
}

/** User-tunable memory (fact-extraction) config. Mirrors
 *  `services::memory::config::MemoryConfig` on the Rust side. Task-only knobs
 *  (max-tasks-per-email, task backfill window) live on `TaskConfig` now. */
export interface MemoryConfig {
  enabled: boolean;
  /** Run per-email extraction during every sync. */
  extractOnSync: boolean;
  /** Gmail categories that may feed the memory. Empty = all. */
  categories: EmailCategory[];
  /** Case-insensitive substrings of sender addresses to skip (e.g. "noreply@"). */
  excludedSenders: string[];
  /** Classification tag values (intent/topic) that cause an email to be skipped. */
  excludedTags: string[];
  /** Minutes between consolidation ticks. 0 disables the periodic ticker. */
  consolidationIntervalMinutes: number;
  /** Score threshold at which a candidate fact is promoted. */
  promoteThreshold: number;
  /** Days after which low-scoring candidates are retired. */
  candidateTtlDays: number;
  /** Days of interaction events kept before the dream job prunes them. */
  eventRetentionDays: number;
  /** Max emails processed per backfill batch. */
  backfillBatchSize: number;
  /** When true, facts are only extracted from emails the account owner sent
   *  themselves. Thread summaries are unaffected. Default true. */
  extractFromSelfOnly: boolean;
  /** Preferred language for AI-generated output (extractor + chat).
   *  Passed to the LLM as a system directive. Default "Spanish". */
  aiOutputLanguage: string;
}

/** User-tunable task-extraction config. Mirrors
 *  `services::tasks::config::TaskConfig` on the Rust side. Independent
 *  from `MemoryConfig` so the user can run task extraction with a different
 *  category/exclusion set than fact extraction. */
export interface TaskConfig {
  enabled: boolean;
  extractOnSync: boolean;
  categories: EmailCategory[];
  excludedSenders: string[];
  excludedTags: string[];
  /** Max tasks one email may produce. Default 1. */
  maxTasksPerEmail: number;
  /** Only extract tasks from emails received in the last N days. 0 = no window. */
  backfillDays: number;
  /** When true, tasks are only extracted from emails the account owner sent
   *  themselves. Default true. */
  extractFromSelfOnly: boolean;
}

export interface BackfillStatus {
  running: boolean;
  /** Count of emails still eligible for extraction. */
  remaining: number;
}

// Dashboard

export interface CategoryCount {
  category: string;
  count: number;
}

export interface AccountDashboard {
  account: Account;
  sync: SyncStatus;
  /** MIN(timestamp) of locally synced emails, or `account.syncFromTimestamp` if none. */
  syncedSince: number | null;
  syncedCount: number;
  /** Cached server-side total. `null` until the user clicks "Refresh total". */
  serverTotal: number | null;
  serverTotalFetchedAt: number | null;
  categoryCounts: CategoryCount[];
  /** Locally-stored emails in mailbox='sent' for this account. */
  sentCount: number;
  classifiedCount: number;
  /** Eligible-for-classification denominator (categories filter applied). */
  classifiedEligible: number;
  memoryAnalyzedCount: number;
  /** Eligible-for-memory denominator (categories + extract_from_self_only). */
  memoryEligible: number;
  taskAnalyzedCount: number;
  /** Same eligibility rules as memory in v1. */
  taskEligible: number;
  /** Distinct emails for this account that have at least one embedding chunk. */
  embeddedCount: number;
  /** Eligible-for-embedding denominator (embeddings_categories filter). */
  embeddedEligible: number;
  /** Messages with a junk verdict. The denominator is `syncedCount`: scoring is
   *  deterministic and runs on every message, so there is no eligibility filter. */
  junkScoredCount: number;
  /** Flagged as impersonation. Counted separately from the other two because it
   *  is a security finding, not a tidiness one. Excludes `not_junk` overrides. */
  junkPhishingCount: number;
  junkSpamCount: number;
  junkGraymailCount: number;
}

export interface RefreshServerTotalResponse {
  /** `null` for providers that don't expose a total (IMAP, Outlook in v1). */
  count: number | null;
  fetchedAt: number | null;
}

export interface TaskInfo {
  id: number;
  name: string;
  startedAt: number;
}

export interface TaskHistoryEntry {
  id: number;
  name: string;
  startedAt: number;
  finishedAt: number;
  durationSecs: number;
  /** "ok" — ran to completion. "ko" — panicked. */
  status: 'ok' | 'ko';
}

export interface QueueStateSnapshot {
  name: string;
  concurrency: number;
  running: TaskInfo[];
  pending: TaskInfo[];
  /** Most recent first, capped at 5 server-side. */
  history: TaskHistoryEntry[];
}

export interface AllQueuesState {
  ai: QueueStateSnapshot;
  aiBackground: QueueStateSnapshot;
  db: QueueStateSnapshot;
  sync: QueueStateSnapshot;
}

export interface StorageStats {
  /** Total bytes under `app_data_dir` (recursive). */
  totalBytes: number;
  /** Size of `emailops.db`. */
  dbFileBytes: number;
  /** Size of `emailops.db-wal`. 0 when checkpointed. */
  walBytes: number;
  /** Size of `emailops.db-shm`. 0 when not present. */
  shmBytes: number;
  /** Size of the `attachments/` subtree. */
  attachmentsBytes: number;
  /** Size of the `models/` subtree (embedded llama-cpp model files). */
  modelsBytes: number;
  /** Size of the `backups/` subtree (periodic SQLite backups). */
  backupsBytes: number;
  /** Everything not accounted for in the buckets above. */
  otherBytes: number;
  /** Unix seconds when this snapshot was computed. */
  computedAt: number;
}

export interface EmbeddingsConfig {
  /** Email categories whose bodies should be embedded for semantic search. */
  categories: string[];
}

// ── Lenses ───────────────────────────────────────────────────────────────────

export type LensColumnType = 'string' | 'text' | 'number' | 'currency' | 'date' | 'boolean' | 'enum' | 'email' | 'url';

export interface LensColumn {
  key: string;
  label: string;
  type: LensColumnType;
  description: string;
  required: boolean;
  enumValues?: string[];
  /** When true, rows are deduplicated by this column's value (one row per unique value). */
  isUniqueKey?: boolean;
}

export interface LensSchema {
  columns: LensColumn[];
}

export type LensDirection = 'inbound' | 'outbound' | 'either';

export interface LensTagFilter {
  tagType: string;
  tagValue: string;
}

export interface LensDateRange {
  lastDays?: number | null;
  from?: number | null;
  to?: number | null;
}

export interface LensScope {
  accountIds?: string[] | null;
  mailboxes?: string[] | null;
  categories?: string[] | null;
  tags?: LensTagFilter[] | null;
  senderDomains?: string[] | null;
  senderEmails?: string[] | null;
  query?: string | null;
  /** When false, the keyword query searches subject only. Default true (subject+sender+body). */
  querySearchBody?: boolean;
  direction?: LensDirection | null;
  dateRange?: LensDateRange | null;
}

export interface Lens {
  id: string;
  name: string;
  icon: string | null;
  templateKey: string | null;
  accountId: string | null;
  scope: LensScope;
  schema: LensSchema;
  promptText: string;
  promptVersion: number;
  modelProvider: string | null;
  modelName: string | null;
  isEnabled: boolean;
  sortOrder: number;
  createdAt: number;
  updatedAt: number;
  /** The bar chart drawn above the table; absent or null = no chart. */
  chart?: LensChart | null;
}

/** Mirrors `models::lens::ChartAggregate`: what each bar measures. */
export type LensChartAggregate = 'count' | 'sum';

/** Mirrors `models::lens::ChartPeriod`: how long each bar is (local time; a week starts on Monday). */
export type LensChartPeriod = 'week' | 'month' | 'year';

/** Mirrors `models::lens::LensChart`, saved with the Lens. */
export interface LensChart {
  aggregate: LensChartAggregate;
  /** The `number` or `currency` column a `sum` adds up. */
  valueKey?: string | null;
  period: LensChartPeriod;
  /** Only rows matching this filter count. */
  filter?: LensColumnFilter | null;
}

/** Mirrors `models::lens::LensChartBucket`: one period (and for a currency sum, one currency). */
export interface LensChartBucket {
  /** First day of the period in local time, `YYYY-MM-DD`. */
  period: string;
  /** Upper-case currency code of a currency sum; null otherwise. */
  currency: string | null;
  /** The row count, or the sum. */
  value: number;
  /** Rows behind `value`. */
  rows: number;
}

export interface LensSummary {
  id: string;
  name: string;
  icon: string | null;
  templateKey: string | null;
  accountId: string | null;
  isEnabled: boolean;
  sortOrder: number;
  rowCount: number;
  staleCount: number;
}

export interface LensRow {
  lensId: string;
  emailId: string;
  accountId: string;
  emailSubject: string;
  emailSender: string;
  emailTimestamp: number;
  data: Record<string, unknown>;
  hasOverrides: boolean;
  promptVersion: number;
  status: string;
  errorMessage: string | null;
  extractedAt: number;
}

export interface LensRowsPage {
  rows: LensRow[];
  total: number;
}

export interface LensSortSpec {
  columnKey: string;
  direction: 'asc' | 'desc';
}

/** Excel-style filter on one column: rows whose value is in `values`, plus
 *  empty cells when `includeEmpty`. Nothing selected keeps no rows. */
export interface LensColumnFilter {
  key: string;
  values: string[];
  includeEmpty: boolean;
}

/** One distinct value of a column (`null` = empty cells) and its row count. */
export interface LensColumnValueCount {
  value: string | null;
  count: number;
}

export type LensRunKind = 'backfill' | 'incremental' | 'reextract' | 'single';

export interface LensRunHandle {
  runId: string;
  lensId: string;
}

export interface LensStatus {
  lensId: string;
  /** `'idle' | 'running' | 'error'`. */
  state: string;
  currentRunId: string | null;
  currentRunKind: string | null;
  processed: number;
  total: number;
  succeeded: number;
  failed: number;
  pendingReextract: number;
  lastError: string | null;
}

export interface LensRunHistoryEntry {
  id: string;
  kind: string;
  /** `'running' | 'success' | 'failed' | 'cancelled'`. */
  status: string;
  startedAt: number;
  finishedAt: number | null;
  processed: number;
  succeeded: number;
  failed: number;
  errorMessage: string | null;
}

/** A row that failed extraction while one run ran (run history detail). */
export interface LensRunFailure {
  emailId: string;
  subject: string;
  sender: string;
  errorMessage: string | null;
  extractedAt: number;
}

export interface LensTemplate {
  key: string;
  name: string;
  icon: string;
  description: string;
  defaultScope: LensScope;
  schema: LensSchema;
  prompt: string;
}

export interface CreateLensInput {
  name: string;
  icon?: string | null;
  templateKey?: string | null;
  accountId?: string | null;
  scope: LensScope;
  schema: LensSchema;
  promptText: string;
  modelProvider?: string | null;
  modelName?: string | null;
}

export interface UpdateLensInput {
  name?: string;
  icon?: string | null;
  scope?: LensScope;
  schema?: LensSchema;
  promptText?: string;
  modelProvider?: string | null;
  modelName?: string | null;
  isEnabled?: boolean;
  sortOrder?: number;
}

/** Mirrors `models::lens::ScopeSample` — the config dialog's Test result. */
export interface LensScopeSample {
  total: number;
  capped: boolean;
  recent: { emailId: string; subject: string; sender: string; timestamp: number }[];
}

export interface LensPreviewRow {
  emailId: string;
  emailSubject: string;
  emailSender: string;
  data: Record<string, unknown>;
  status: string;
  errorMessage: string | null;
}

// ── Junk detection ──────────────────────────────────────────────────────────
// Mirrors `services::junk::verdict` + `db::emails::junk::StoredJunkVerdict`.
// `src/types/generated/` is unused in this repo, so these are maintained here.

/**
 * `unknown` is deliberately distinct from `clean`: it means the evidence needed
 * to decide was unavailable (no captured headers yet, or a provider that
 * withheld them). The UI must render nothing for it — never a "looks fine" badge.
 */
export type JunkBand = 'clean' | 'unknown' | 'uncertain' | 'junk';
export type JunkKind = 'legit' | 'spam' | 'phishing' | 'graymail';
export type JunkAxis = 'phishing' | 'spam' | 'graymail';
export type JunkMethod = 'deterministic' | 'statistical' | 'llm';

/** One piece of evidence. `code` is a closed enum rendered through i18n. */
export interface JunkReason {
  code: string;
  axis: JunkAxis;
  weight: number;
  detail?: string | null;
}

export interface JunkVerdict {
  emailId: string;
  spamScore: number;
  phishScore: number;
  grayScore: number;
  band: JunkBand;
  primaryKind: JunkKind;
  reasons: JunkReason[];
  method: JunkMethod;
  modelVersion: number;
  scoredAt: number;
  /** 'not_junk' is permanent and outranks every score. */
  userOverride?: string | null;
}

/** What the inbox does with a flagged message. Never deletes, never moves on the
 *  server — the strongest option still leaves the message where the server put it. */
export type JunkFlaggedAction = 'dim' | 'hide';

export interface JunkConfig {
  enabled: boolean;
  /** Off by default: this axis accuses a message of impersonation and has too
   *  little ground truth behind it to be trusted with that. */
  phishingEnabled: boolean;
  flaggedAction: JunkFlaggedAction;
}

export interface JunkModelInfo {
  axis: string;
  positives: number;
  negatives: number;
  /** Trained and in use are not the same thing: below the label floor a model
   *  exists but is not allowed to vote. */
  inUse: boolean;
  trainedAt: number | null;
}

export interface JunkStats {
  scored: number;
  unscored: number;
  phishing: number;
  spam: number;
  graymail: number;
  markedJunk: number;
  markedNotJunk: number;
  models: JunkModelInfo[];
}

// ── Sender controls (block sender, one-click unsubscribe) ───────────────────

/** How a list can be left: RFC 8058 one-click POST, an email, or the
 *  sender's unsubscribe page (opened in the system browser). */
export type UnsubscribeKind = 'oneClick' | 'mailto' | 'link';

/** Derived from the message's `List-Unsubscribe` headers by the backend; the
 *  raw headers never reach the webview. */
export interface UnsubscribeOption {
  kind: UnsubscribeKind;
  /** The host a one-click or link contacts, or the mailto address. */
  target: string;
  /** The validated https page to open; only set for `link`. */
  url: string | null;
}

/** What the reading pane shows about a message's sender. */
export interface SenderStatus {
  /** Lowercase sender address. */
  address: string;
  blocked: boolean;
  unsubscribe: UnsubscribeOption | null;
  /** Unix seconds of the user's last unsubscribe request for this sender. */
  unsubscribedAt: number | null;
}

/** Outcome of moving a sender's existing mail on block (to Spam) or unblock
 *  (back to the inbox). */
export interface SenderMoveReport {
  moved: number;
  /** Marked junk but left in place: the server has no Junk folder. */
  localOnly: number;
  failed: number;
}

export interface BlockedSender {
  accountId: string;
  address: string;
  createdAt: number;
}

// ── Shared documents ────────────────────────────────────────────────────────
// Mirrors `models::shared_docs`. Content never crosses as JSON: it travels as
// base64 Yjs updates (`getSharedDocState`, `applySharedDocUpdate`).

export type DocKind = 'doc' | 'sheet';
/** `invited`: shared with this account, read-only until accepted. `left`:
 *  declined or left, kept read-only, later changes ignored. */
export type DocStatus = 'invited' | 'active' | 'left';

export interface SharedDoc {
  id: string;
  accountId: string;
  kind: DocKind;
  title: string;
  status: DocStatus;
  /** Normalized addresses, this account's own included. */
  participants: string[];
  /** When the user agreed to mail its changes (shared or accepted). */
  consentedAt: number | null;
  /** Changes not mailed yet, since this time. */
  dirtySince: number | null;
  createdAt: number;
  updatedAt: number;
  /** Personal folder on this install; `null` is the top level. */
  folderId: string | null;
}

/** A personal EO Docs folder (never mailed), nestable. */
export interface DocFolder {
  id: string;
  accountId: string;
  parentId: string | null;
  name: string;
  createdAt: number;
}

/** One entry of a document's history. */
export interface DocVersion {
  id: number;
  author: string;
  origin: 'local' | 'remote';
  createdAt: number;
}
