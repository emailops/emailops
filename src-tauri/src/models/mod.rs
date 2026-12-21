use serde::{Deserialize, Serialize};

// ts-rs is optional (feature "ts"). Suppress the "unused import" warning when
// the feature is off — the cfg_attr macros reference it only when enabled.
#[cfg(feature = "ts")]
use ts_rs::TS;

pub mod error;
pub mod headers;
pub mod lens;
pub mod outbox;
pub mod shared_docs;
pub mod virtual_category;

pub use virtual_category::{
    InboxTabCountQuery, InboxTagFilter, ScopedTagExclude, TagCriterion, VirtualCategory, ALLOWED_INBOX_CATEGORIES,
    ALLOWED_TAG_TYPES, ALLOWED_VIRTUAL_CATEGORY_COLORS, MAX_ACCOUNTS_PER_VIRTUAL_CATEGORY, MAX_EXCLUDE_TAGS,
    MAX_INCLUDE_GROUPS, MAX_TAB_COUNT_QUERIES, MAX_TAGS_PER_GROUP, MAX_VIRTUAL_CATEGORIES, TAB_UNREAD_CAP,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub provider: String,
    pub email: String,
    pub name: String,
    pub created_at: i64,
    pub sort_order: i32,
    pub enabled: bool,
    pub sync_from_timestamp: Option<i64>,
    pub color: AccountColor,
}

/// How many messages the local DB holds as sent from an account. Compose orders
/// its From list by it; accounts without sent mail are absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct AccountSentCount {
    pub account_id: String,
    pub sent_count: i64,
}

/// The colour that identifies an account wherever accounts are mixed (sidebar,
/// unified inbox, "All accounts" calendar). Stored as its wire name in
/// `accounts.color` (V040, CHECK-constrained to this set); the frontend maps
/// each key to its own classes and hex.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "lowercase")]
pub enum AccountColor {
    Blue,
    Emerald,
    Amber,
    Purple,
    Rose,
    Cyan,
    Indigo,
    Orange,
}

impl AccountColor {
    /// Palette order: new accounts take the first colour no account uses yet.
    pub const ALL: [AccountColor; 8] = [
        Self::Blue,
        Self::Emerald,
        Self::Amber,
        Self::Purple,
        Self::Rose,
        Self::Cyan,
        Self::Indigo,
        Self::Orange,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Emerald => "emerald",
            Self::Amber => "amber",
            Self::Purple => "purple",
            Self::Rose => "rose",
            Self::Cyan => "cyan",
            Self::Indigo => "indigo",
            Self::Orange => "orange",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == s)
    }

    /// The colour for a new account: the least used one among `used` (the
    /// existing accounts' colours), earliest in palette order on a tie — so
    /// the first eight accounts never share a colour.
    pub fn next_free(used: &[AccountColor]) -> AccountColor {
        let uses = |color: AccountColor| used.iter().filter(|&&c| c == color).count();
        Self::ALL
            .into_iter()
            .min_by_key(|&color| uses(color))
            .unwrap_or(Self::Blue)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct Email {
    pub id: String,
    pub account_id: String,
    pub thread_id: String,
    pub message_id: Option<String>,
    /// The RFC 5322 `References` header, verbatim (space-separated Message-IDs,
    /// oldest first). Kept so a reply can continue this message's chain rather
    /// than rooting a new thread — see `mime_builder::reply_references`.
    ///
    /// `None` for messages synced before the column existed, and for providers
    /// that do not expose the header (Outlook: Graph writes the threading
    /// headers itself on `/reply`).
    ///
    /// Backend-only, like `headers`: skipped in serialization and in the
    /// generated TS, because the frontend never needs a raw header — the reply
    /// path reads it from the row on its way to the provider.
    #[serde(default, skip_serializing)]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub references: Option<String>,
    pub subject: String,
    pub sender: String,
    pub sender_email: String,
    pub recipients: Vec<String>,
    pub cc: Vec<String>,
    pub body: String,
    pub snippet: String,
    pub timestamp: i64,
    pub is_read: bool,
    pub triage_status: Option<String>,
    pub category: String, // primary, social, updates, forums, promotions
    /// Provider mailbox: 'inbox' | 'sent' | 'spam' | 'trash'. Defaults to 'inbox'
    /// for emails ingested before the column was added.
    #[serde(default = "default_mailbox")]
    pub mailbox: String,
    /// The provider filed this message under Sent.
    ///
    /// Distinct from `mailbox == "sent"`: Gmail labels mail you send to
    /// yourself with both INBOX and SENT, and `mailbox` can only hold one
    /// value, so it records 'inbox' to keep the thread in the inbox view.
    /// Without this flag such messages — especially ones sent through a
    /// send-as alias, whose sender is not the account address — are invisible
    /// in the Sent view.
    #[serde(default)]
    pub is_sent: bool,
    /// Starred (Gmail `STARRED`, Outlook flag, IMAP `\Flagged`). Per message,
    /// like the providers keep it; in the thread-deduped inbox list it is
    /// widened to "any message of the thread is starred".
    #[serde(default)]
    pub is_starred: bool,
    /// The whole message in bytes, attachments included, as the provider
    /// reported it at sync (Gmail `sizeEstimate`, the IMAP download's length).
    /// `None` when unknown: Outlook reports none, and mail synced before the
    /// column existed is never downloaded again to measure it.
    #[serde(default)]
    pub size_bytes: Option<i64>,
    /// The message has stored attachment metadata (the `has:attachment`
    /// definition). Looked up for list rows only; `None` everywhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_attachments: Option<bool>,
    /// Captured RFC 5322 headers, when the provider supplied them.
    ///
    /// Transport only: carried from the provider parse to `insert_emails_batch`,
    /// which writes them to `email_headers`. Never read back on this struct —
    /// use `Database::get_email_headers_batch`. Skipped in serialization and in
    /// the generated TS so the frontend DTO is unchanged; the frontend has no
    /// business with raw headers.
    #[serde(default, skip_serializing)]
    #[cfg_attr(feature = "ts", ts(skip))]
    pub headers: Option<crate::models::headers::RawHeaders>,
}

fn default_mailbox() -> String {
    "inbox".to_string()
}

/// A snoozed conversation (V031 `thread_snoozes`). Local state: no provider
/// exposes a portable snooze.
///
/// `woke_at` is `None` while the thread is snoozed (hidden from the Inbox,
/// listed in the Snoozed view) and the wake-up time once it came back; a
/// woken thread sorts in the Inbox by that time instead of its latest
/// message's date.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct ThreadSnooze {
    pub account_id: String,
    pub thread_id: String,
    pub snoozed_until: i64,
    pub created_at: i64,
    pub woke_at: Option<i64>,
}

/// An account's email signature (V033 `account_signatures`). `html` is
/// sanitized with the outgoing-mail allowlist on save; empty means none.
/// `updated_at` is `None` until the user saves one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct AccountSignature {
    pub account_id: String,
    pub html: String,
    /// Insert it when composing a new message.
    pub use_for_new: bool,
    /// Insert it when replying to or forwarding a message.
    pub use_for_replies: bool,
    pub updated_at: Option<i64>,
}

/// A sender the user blocked in one account (V034 `blocked_senders`):
/// their mail is filed as spam on arrival. `address` is lowercase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct BlockedSender {
    pub account_id: String,
    pub address: String,
    pub created_at: i64,
}

/// What the signature editor saves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureInput {
    pub html: String,
    pub use_for_new: bool,
    pub use_for_replies: bool,
}

/// Structured reason an embedded (`data:`) image in a signature is refused,
/// localized by the frontend via `settings:signatures.imageErrors.<code>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(tag = "code", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SignatureImageIssue {
    UnsupportedType { mime: String },
    BadEncoding,
    TooLarge { bytes: u32, max_bytes: u32 },
    TooWide { width: u32, max_width: u32 },
    Unreadable,
}

/// Read-only inspection of candidate signature HTML before saving: the exact
/// sanitized output `save_signature` would store, plus diagnostics about what
/// was stripped, any remote images, and any blocking size/image problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct SignatureInspection {
    pub sanitized_html: String,
    pub byte_length: u32,
    pub max_bytes: u32,
    pub oversized: bool,
    pub emptied_by_sanitizer: bool,
    pub stripped_tags: Vec<String>,
    pub stripped_attributes: Vec<String>,
    pub stripped_styles: Vec<String>,
    pub stripped_urls: Vec<String>,
    pub unresolved_cid_images: bool,
    pub remote_image_urls: Vec<String>,
    pub image_issue: Option<SignatureImageIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub account_id: String,
    pub status: String,
    pub last_sync_at: Option<i64>,
    pub error: Option<String>,
}

/// Wiped from memory on drop, so a token does not linger in freed heap.
#[derive(Clone, Serialize, Deserialize, zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
pub struct OAuthTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: Option<i64>,
}

/// Hand-written so a stray `{:?}` — in a log line, a `.expect()` message, or a
/// `tracing` span — cannot print bearer tokens. `Serialize` still emits the real
/// values: that is how they reach the keychain.
impl std::fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthTokens")
            .field("access_token", &Redacted(!self.access_token.is_empty()))
            .field("refresh_token", &Redacted(self.refresh_token.is_some()))
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// Renders as `<set>` / `<unset>` so debug output stays useful without
/// disclosing the secret itself.
pub(crate) struct Redacted(pub bool);

impl std::fmt::Debug for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0 { "<set>" } else { "<unset>" })
    }
}

// Folders

/// Canonical role of a mail folder discovered on the server. `Custom` covers
/// every selectable user-created folder that is not one of the well-known
/// mailboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderRole {
    Sent,
    Spam,
    Trash,
    Custom,
}

impl FolderRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            FolderRole::Sent => "sent",
            FolderRole::Spam => "spam",
            FolderRole::Trash => "trash",
            FolderRole::Custom => "custom",
        }
    }
}

/// A mail folder discovered on the provider (IMAP `LIST`). `server_path` is
/// the raw wire name (modified UTF-7) used verbatim for `SELECT` and as the
/// stable identity; `display_name` is the decoded UTF-8 path shown in the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub account_id: String,
    pub server_path: String,
    pub display_name: String,
    pub role: String,
    pub delimiter: Option<String>,
}

// Calendar

/// One invitee on a calendar event, with their RSVP state normalized across
/// providers: "accepted" | "declined" | "tentative" | "needsAction" |
/// "organizer".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct CalendarAttendee {
    pub email: String,
    #[serde(default = "default_attendee_response")]
    pub response: String,
}

fn default_attendee_response() -> String {
    "needsAction".to_string()
}

/// One calendar an account can see: its own calendars plus any shared with it
/// or subscribed to. Refreshed from the provider on every sync (Google
/// `calendarList.list` / Graph `/me/calendars`) — except `is_visible`, which is
/// the user's local show/hide toggle and survives sync.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct Calendar {
    pub id: String,
    pub account_id: String,
    pub provider_calendar_id: String,
    pub name: String,
    /// Provider colour as "#rrggbb"; empty when the provider reported none —
    /// the UI then falls back to a deterministic palette slot.
    pub color: String,
    pub is_primary: bool,
    /// "owner" | "writer" | "reader" | "freeBusyReader"
    pub access_role: String,
    pub is_visible: bool,
    pub sort_order: i64,
    /// The calendar's owner as the provider reports it (Google `dataOwner`,
    /// Graph `owner.address`); `None` for a Google primary calendar and for
    /// ICS feeds. Meeting reminders skip calendars someone else owns.
    pub owner_email: Option<String>,
    /// Host of the ICS feed behind this calendar (`calendar_feeds.host`);
    /// `None` for provider-API calendars. Lets the UI offer feed-specific
    /// affordances without ever seeing the feed URL.
    pub feed_host: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A subscribed read-only ICS feed (Proton Calendar "share via link", or any
/// published iCalendar URL) attached to an account whose provider has no
/// calendar API. The URL itself is a credential and lives in the secrets
/// vault keyed by `id` — see `migrations/V039__calendar_feeds.sql`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct CalendarFeed {
    pub id: String,
    pub account_id: String,
    pub label: String,
    /// Feed URL host, for display and provider detection (not sensitive).
    pub host: String,
    pub created_at: i64,
}

/// One calendar event instance synced from the provider. Recurring events are
/// stored as expanded instances (one row per occurrence in the sync window),
/// never as RRULE masters — see `migrations/V011__calendar_events.sql`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(TS), ts(export, export_to = "../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub account_id: String,
    pub provider_event_id: String,
    pub calendar_id: String,
    pub title: String,
    pub description: String,
    pub location: String,
    /// UTC epoch seconds.
    pub start_time: i64,
    /// UTC epoch seconds (exclusive end).
    pub end_time: i64,
    pub is_all_day: bool,
    /// Provider's original IANA timezone (e.g. "Europe/Madrid"); empty when unknown.
    pub timezone: String,
    pub organizer: String,
    pub attendees: Vec<CalendarAttendee>,
    /// Extracted join URL (https only). `None` when the event has no detectable
    /// meeting link.
    pub meeting_link: Option<String>,
    /// "meet" | "teams" | "webex" | "zoom" | … — see services::calendar::meeting_link.
    pub meeting_platform: Option<String>,
    /// "confirmed" | "tentative" | "cancelled"
    pub status: String,
    /// Provider web link to open the event in the provider's own calendar UI.
    pub html_link: Option<String>,
    /// Set when the upcoming-meeting notification fired for this event.
    pub notified_at: Option<i64>,
    /// Series master id for expanded recurring instances (`None` for
    /// non-recurring events). Drives scoped deletes.
    #[serde(default)]
    pub recurring_event_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

// Logging

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppLogEvent {
    pub level: String,
    pub source: String,
    pub message: String,
}

// Smart filter types

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterSuggestion {
    pub value: String,
    pub count: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickFilterStats {
    pub top_domains: Vec<FilterSuggestion>,
    pub top_senders: Vec<FilterSuggestion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartFilterPref {
    pub id: String,
    pub filter_type: String,
    pub filter_value: String,
    pub status: String,
    pub account_id: String,
}

/// Where a page of a list with a query continues: the last row delivered, in
/// the list's `rank, thread_ts, timestamp, id` order (`rank = 0` for
/// chronological lists). Opaque to the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCursor {
    #[serde(default)]
    pub rank: i32,
    pub thread_ts: i64,
    pub timestamp: i64,
    pub id: String,
}

/// A suggestion stored in the DB (filter_type + filter_value + count)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartFilterSuggestion {
    pub filter_type: String,
    pub filter_value: String,
    pub count: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilteredEmailsResult {
    pub emails: Vec<Email>,
    pub total_count: i32,
    /// Email id → timestamp of the newest email in its thread. On chronological
    /// lists the row is the thread's newest matching email; on ranked text
    /// searches it is the thread's highest-ranking matching email (ties broken
    /// newest first), while dates and within-tier ordering still follow the
    /// thread's latest activity.
    #[serde(default)]
    pub thread_latest_at: std::collections::HashMap<String, i64>,
    /// Email id → match-quality tier for ranked text searches. Empty for
    /// chronological lists.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub match_ranks: std::collections::HashMap<String, i32>,
}

// Attachment types

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRule {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub sender_email_pattern: Option<String>,
    pub subject_pattern: Option<String>,
    pub filename_pattern: Option<String>,
    pub tags: Vec<String>,
    pub enabled: bool,
    /// Hold only the newest copy of each file name in a thread: an older
    /// copy is not collected, or removed once a newer one is.
    pub keep_latest_per_thread: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentRuleSuggestionStatus {
    Pending,
    Accepted,
    Dismissed,
}

impl AttachmentRuleSuggestionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Accepted => "accepted",
            Self::Dismissed => "dismissed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "accepted" => Some(Self::Accepted),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }
}

/// A candidate attachment rule mined from recurring document attachments,
/// waiting for the user to confirm (create the rule) or dismiss it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentRuleSuggestion {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub sender_email_pattern: String,
    pub filename_pattern: Option<String>,
    pub tags: Vec<String>,
    pub email_count: i64,
    pub first_seen: i64,
    pub last_seen: i64,
    pub sample_filenames: Vec<String>,
    pub status: AttachmentRuleSuggestionStatus,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub id: String,
    pub account_id: String,
    pub email_id: String,
    pub rule_id: String,
    /// Name of the rule that saved it, read with the attachment so a list of
    /// several accounts needs no rule lookup. Ignored on insert.
    pub rule_name: Option<String>,
    pub gmail_attachment_id: String,
    pub filename: String,
    pub mime_type: String,
    pub file_size: i64,
    pub file_path: String,
    pub tags: Vec<String>,
    pub sender_email: String,
    pub subject: String,
    pub email_timestamp: i64,
    pub created_at: i64,
}

/// Why one attachment of a bulk download was not copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadSkipReason {
    /// No such attachment in the scope: missing, of another account, or of a
    /// disabled account. One reason for all three, so ids never leak across
    /// accounts.
    NotFound,
    /// The row exists but its stored file is gone.
    FileMissing,
    /// The stored path cannot be read safely (outside the data folder, or an
    /// I/O error resolving it).
    Unreadable,
    /// Copying into the destination folder failed.
    CopyFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkippedDownload {
    pub attachment_id: String,
    pub reason: DownloadSkipReason,
}

/// What a bulk download copied, and what it skipped and why.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkDownloadSummary {
    pub dest: String,
    pub copied: u32,
    pub skipped: Vec<SkippedDownload>,
}

// Email classification tags

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailTag {
    pub email_id: String,
    pub tag_type: String,
    pub tag_value: String,
    pub confidence: Option<f64>,
    pub created_at: i64,
}

// Classification rules (user-configurable)

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassificationRule {
    pub id: String,
    pub account_id: String,
    pub name: String,
    pub sender_pattern: Option<String>,
    pub subject_pattern: Option<String>,
    pub priority: String,
    pub intent: String,
    pub topic: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

// Attachment metadata for all attachments discovered during sync

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmailAttachmentMeta {
    pub id: String,
    pub email_id: String,
    pub account_id: String,
    pub provider_attachment_id: String,
    pub filename: String,
    pub mime_type: String,
    pub file_size: i64,
    /// Set when the attachment has been downloaded to disk (auto-download or on-demand save).
    pub file_path: Option<String>,
}

// Account settings (per-account user preferences stored in user_preferences table)

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountSettings {
    /// Gmail inbox categories to sync. Ignored for IMAP accounts.
    /// Defaults to ["primary"] only — users opt into noisier categories
    /// (Updates / Promotions / Social / Forums) via the account settings dialog.
    pub gmail_categories: Vec<String>,
    /// Categories for which attachments are downloaded to disk during sync.
    /// Empty by default — attachments are only fetched on demand.
    #[serde(default)]
    pub auto_download_attachment_categories: Vec<String>,
}

impl Default for AccountSettings {
    fn default() -> Self {
        Self {
            // Conservative default: only Primary. Pulling Updates by default
            // surprised users (newsletters/notifications appearing in the
            // inbox even though only "Primary" was checked in the inbox
            // header filter — that header is a client-side view filter,
            // distinct from this server-side download filter).
            gmail_categories: vec!["primary".to_string()],
            auto_download_attachment_categories: vec![],
        }
    }
}

// Contact type

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    pub email: String,
    pub name: String,
    /// Total emails (received + sent). Kept for backward compat with the chat
    /// `search_contacts` tool, which surfaces "count" in its result preview.
    pub email_count: i32,
    /// Unix timestamp (seconds) of the most recent inbound or outbound email
    /// with this contact. Always populated by `list_contacts`; `None` only on
    /// the legacy `get_contacts` path.
    #[serde(default)]
    pub last_timestamp: Option<i64>,
    /// Inbound count (emails from this contact to the user).
    #[serde(default)]
    pub received_count: i32,
    /// Outbound count (emails the user sent that included this contact in
    /// `to`/`cc`).
    #[serde(default)]
    pub sent_count: i32,
    /// Earliest inbound or outbound timestamp.
    #[serde(default)]
    pub first_timestamp: Option<i64>,
    /// Most-frequent company tag observed on this contact's emails (matches
    /// `email_tags.tag_value` where `tag_type = 'company'`). TLD-stripped
    /// stem, e.g. `acme`. `None` when the contact has no tagged emails.
    #[serde(default)]
    pub company: Option<String>,
    /// Heuristic classification: "person" | "automated".
    #[serde(default)]
    pub kind: String,
    /// Email domain (lowercased, stripped of trailing punctuation).
    #[serde(default)]
    pub domain: String,
    /// Relationship strength score in [0, 100]. Blends frequency, recency, and
    /// bidirectionality so frequent two-way correspondents float to the top.
    #[serde(default)]
    pub relationship_score: f64,
}

/// Filter/sort/page parameters for `list_contacts`. The frontend builds this
/// from its toolbar state; missing fields fall back to sensible defaults.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactsQuery {
    /// Free-text search; tokenised with the same logic as `search_contacts`.
    #[serde(default)]
    pub search: Option<String>,
    /// "person" | "automated" | "all" (default).
    #[serde(default)]
    pub kind: Option<String>,
    /// Filter to a specific company tag (TLD-stripped stem).
    #[serde(default)]
    pub company: Option<String>,
    /// Filter to a specific email domain (with TLD).
    #[serde(default)]
    pub domain: Option<String>,
    /// Sort key: "last" | "total" | "received" | "sent" | "name" | "score".
    #[serde(default)]
    pub sort: Option<String>,
    /// Page offset (0-based).
    #[serde(default)]
    pub offset: Option<i32>,
    /// Page size; capped at 200 server-side.
    #[serde(default)]
    pub limit: Option<i32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactsPage {
    pub items: Vec<Contact>,
    pub total: i32,
    pub has_more: bool,
}

/// Detail view payload for the contact drawer header (Phase 3.1) plus quick
/// actions (Phase 3.5). Aliases are inferred from emails that share this
/// contact's display name.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactDetail {
    pub contact: Contact,
    /// Other email addresses observed under the same display name. Empty when
    /// the contact's name is missing or when no other addresses match.
    pub aliases: Vec<String>,
}

/// One company group for the by-company view (Phase 4.5).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanyContactsGroup {
    /// Company tag stem (e.g. "acme") or `None` for contacts with no company.
    pub company: Option<String>,
    pub contacts: Vec<Contact>,
    /// Total emails across all contacts in this group.
    pub total_emails: i32,
    /// Latest interaction across the group.
    pub last_timestamp: Option<i64>,
}

// Draft types

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub id: String,
    pub email_id: Option<String>,
    pub account_id: String,
    pub to_addresses: Vec<String>,
    #[serde(default)]
    pub cc_addresses: Vec<String>,
    #[serde(default)]
    pub bcc_addresses: Vec<String>,
    pub subject: String,
    pub body: String,
    #[serde(default)]
    pub body_html: Option<String>,
    pub ai_generated: bool,
    pub status: String,
    /// Id of the matching draft in the provider's Drafts folder (Gmail/Graph
    /// draft id; for IMAP the draft's `Message-ID`, see
    /// `sync::draft_plan::plan_imap_draft_listing`), or `None` for a local-only
    /// draft (never pushed, or a provider that keeps drafts local).
    #[serde(default)]
    pub provider_draft_id: Option<String>,
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveDraftRequest {
    pub id: Option<String>,
    pub email_id: Option<String>,
    pub account_id: String,
    pub to_addresses: Vec<String>,
    #[serde(default)]
    pub cc_addresses: Vec<String>,
    #[serde(default)]
    pub bcc_addresses: Vec<String>,
    pub subject: String,
    pub body: String,
    #[serde(default)]
    pub body_html: Option<String>,
    /// Carried through on upsert so a pull/re-save keeps the provider link.
    #[serde(default)]
    pub provider_draft_id: Option<String>,
    /// Attachment set to persist. `None` means "leave the draft's attachments
    /// untouched" (so a text-only auto-save from the composer can't wipe files);
    /// `Some(list)` replaces them (an empty list clears them).
    #[serde(default)]
    pub attachments: Option<Vec<DraftAttachmentInput>>,
}

/// A draft attachment as stored/read: a reference to a file on disk. The bytes
/// are loaded lazily at provider-push / send time.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftAttachment {
    pub id: String,
    pub draft_id: String,
    pub file_path: String,
    pub filename: String,
    pub mime_type: String,
}

/// Attachment input on save: the caller supplies the file path; filename and
/// mime type default from the path when omitted.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftAttachmentInput {
    pub file_path: String,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
}

/// A draft as seen on the provider side, produced by `EmailProvider::list_drafts`
/// and consumed by the pull/reconcile pass.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDraft {
    pub provider_draft_id: String,
    pub to_addresses: Vec<String>,
    pub cc_addresses: Vec<String>,
    /// Empty when the provider does not report a draft's blind copies.
    #[serde(default)]
    pub bcc_addresses: Vec<String>,
    pub subject: String,
    pub body: String,
    pub body_html: Option<String>,
    /// When the provider last modified the draft, in Unix seconds. `None` for
    /// providers that don't report one — the pull pass then falls back to the
    /// ingest time. Without this the Drafts list shows today's date for every
    /// draft, because each sync re-stamps the row.
    #[serde(default)]
    pub updated_at: Option<i64>,
    /// Provider token that changes whenever the draft's content changes. Gmail
    /// mints a new message id on every draft save, so it doubles as an ETag;
    /// Graph reports a `changeKey`; IMAP uses `<UIDVALIDITY>:<UID>`, since a
    /// save there is a new message. The pull pass stores it and skips the full
    /// read while it stays the same. `None` for providers that don't report one.
    #[serde(default)]
    pub provider_message_id: Option<String>,
    /// RFC 5322 `Message-ID` of the email this draft replies to, as the
    /// provider copy records it. Lets a draft that comes back from the
    /// provider (a re-import, another device) find its thread again. `None`
    /// for a new message, or a provider that does not report it.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    /// The attachments the provider copy carries. A draft is pushed back with
    /// exactly the files stored locally, so one left out here is removed from
    /// the provider by the next edit.
    #[serde(default)]
    pub attachments: Vec<ProviderDraftAttachment>,
}

/// One attachment of a [`ProviderDraft`], as the provider reports it.
///
/// `filename` comes from outside: it is a label, never a path component.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDraftAttachment {
    /// The provider message holding the attachment: what
    /// `EmailProvider::fetch_attachment_bytes` takes. Not the change token,
    /// which on Outlook is no message id at all.
    pub message_id: String,
    /// Empty when the listing carried the bytes in `inline_data`, or when the
    /// provider offers no way to download them. With neither, the draft has a
    /// file this app cannot hold, and it must not be pushed without it.
    pub attachment_id: String,
    pub filename: String,
    pub mime_type: String,
    /// Base64 content, for an attachment small enough to come with the listing.
    #[serde(default)]
    pub inline_data: Option<String>,
}

// AI config and usage types

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConfig {
    pub provider: String,
    pub model: String,
    pub embedding_model: String,
    pub api_key_id: Option<String>,
    pub monthly_budget_usd: f64,
    pub period_start: i64,
    pub thinking_enabled: bool,
    /// OpenRouter only: route to providers with a zero-data-retention policy.
    pub zero_data_retention: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiUsageSummary {
    pub total_cost_usd: f64,
    pub total_prompt_tokens: u32,
    pub total_completion_tokens: u32,
    pub total_calls: u32,
    pub period_start: i64,
    pub budget_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiLogEvent {
    pub provider: String,
    pub model: String,
    pub operation: String,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cost_usd: f64,
    pub status: String,
    pub timestamp: i64,
}

// Chat-with-your-emails types

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatConversation {
    pub id: String,
    pub account_id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessageSource {
    pub citation_number: i32,
    pub email_id: String,
    pub relevance_score: Option<f32>,
    /// Denormalized email metadata so the UI can render sources without extra queries.
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub sender: String,
    #[serde(default)]
    pub sender_email: String,
    #[serde(default)]
    pub timestamp: i64,
    /// The actual chunk of body text that was fed to the LLM for this citation.
    /// Persisted so the "sources used" panel can show what the model saw, not just
    /// the email metadata. `None` for pre-migration rows.
    #[serde(default)]
    pub body_excerpt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub conversation_id: String,
    pub role: String, // "user" | "assistant" | "system"
    pub content: String,
    pub model: Option<String>,
    pub token_count: Option<i32>,
    pub latency_ms: Option<i64>,
    pub created_at: i64,
    #[serde(default)]
    pub sources: Vec<ChatMessageSource>,
    /// Reasoning trace (routing decision, retrieval stats, tool calls) assembled
    /// during `run_chat_turn`. Only populated on assistant messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<ChatTrace>,
    /// Email IDs the chat-turn tools handed to the LLM. Used by the
    /// frontend as an allowlist when rendering `email://EMAIL_ID` markdown
    /// links — links pointing at ids not in this list are dropped (and a
    /// warning logged) so hallucinated references don't open arbitrary
    /// emails. Empty on user / system rows and on pre-migration rows.
    #[serde(default)]
    pub referenced_email_ids: Vec<String>,
    /// Same shape for draft ids — the allowlist for `draft://DRAFT_ID`
    /// "Re-open draft" chips. Populated when a turn touches the drafts
    /// table (generate_email_draft / list_drafts).
    #[serde(default)]
    pub referenced_draft_ids: Vec<String>,
    /// The exact text this user message was prompted with (memory header +
    /// sources block + question). History replay prefers these bytes over
    /// `content` so each turn's prompt purely extends the previous one and the
    /// llama.cpp KV prefix cache survives across turns. `None` on
    /// assistant/system rows and pre-migration user rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_content: Option<String>,
}

impl ChatMessage {
    /// An in-memory role='system' message that is never written to
    /// `chat_messages`.
    ///
    /// Used for ambient view context: the chat panel grounds a turn in the
    /// thread the user currently has open, but that binding lasts exactly one
    /// turn. Persisting it would permanently convert the conversation into a
    /// thread-bound one (`get_chat_system_messages` is what
    /// `run_chat_turn` keys off), so this row deliberately stays ephemeral —
    /// hence the non-UUID id, which makes an accidental insert easy to spot.
    pub fn ephemeral_system(conversation_id: &str, content: &str) -> Self {
        Self {
            id: "ephemeral-system".to_string(),
            conversation_id: conversation_id.to_string(),
            role: "system".to_string(),
            content: content.to_string(),
            model: None,
            token_count: None,
            latency_ms: None,
            created_at: 0,
            sources: Vec::new(),
            trace: None,
            referenced_email_ids: Vec::new(),
            referenced_draft_ids: Vec::new(),
            prompt_content: None,
        }
    }
}

// ── Per-turn view context ──────────────────────────────────────────────────

/// What the user has on screen, passed per turn by the chat panel.
///
/// Ephemeral by design, exactly like `context_thread_id`: a conversation is
/// never converted into a "settings conversation", and moving between views
/// inside one conversation just changes what the next turn sees. Validated in
/// `services::chat::view_context` before it can reach a prompt.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatViewContext {
    /// `view/<name>`, `settings/<tab>`, or `form/<form id>` when a fillable
    /// form is open. Anything else is ignored.
    pub token: String,
    /// The values already in the open form, so "añade una columna de IVA"
    /// edits what is on screen instead of starting over. Only meaningful when
    /// `token` names a form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form_values: Option<serde_json::Value>,
}

/// The user pressed "this answer is wrong" and said why.
///
/// A correction runs as an ORDINARY new turn — same route, same tools, same
/// retrieval — with one short instruction prepended to the user message. The
/// rejected answer is deliberately left in the conversation: replacing it would
/// destroy the evidence of what went wrong, and the model reads it in history
/// anyway, which is what makes "no, esos son de septiembre" actionable.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatCorrection {
    /// The assistant message the user marked wrong.
    pub rejected_message_id: String,
    /// What the user said was wrong with it, in their own words.
    pub reason: String,
}

/// Which composer a draft in the chat's context comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DraftKind {
    New,
    Reply,
    ReplyAll,
}

/// The draft the user is writing, sent by the chat panel with each turn while
/// a compose tab or an inline reply is on screen and its chip is on.
///
/// Read-only context: the chat answers about it and writes improved versions
/// as answer text; it never writes into the composer. Like
/// `context_thread_id` it is ephemeral — the turn replaces its prompt block
/// with a note before the user message is saved, so the draft never reaches
/// `prompt_content` or a later turn's history.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatDraftContext {
    pub kind: DraftKind,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub to: Vec<String>,
    #[serde(default)]
    pub cc: Vec<String>,
    /// The user's own text: the body without the EmailOps signature node.
    pub body: String,
    /// The email a reply answers; the turn reads its thread. Absent on a new
    /// email, and on a reply from another account than the chat's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_email_id: Option<String>,
}

impl ChatDraftContext {
    pub const MAX_SUBJECT_CHARS: usize = 1_000;
    pub const MAX_RECIPIENTS: usize = 50;
    /// An input cap at the IPC boundary, not the window limit: whether the
    /// draft fits the model is the context budget's call.
    pub const MAX_BODY_CHARS: usize = 100_000;

    /// Checks a draft that crossed the IPC boundary before any of it is used.
    pub fn validate(&self) -> error::Result<()> {
        let invalid = |what: &str| Err(error::AppError::InvalidInput(format!("Chat draft: {what}")));
        if self.subject.chars().count() > Self::MAX_SUBJECT_CHARS {
            return invalid("subject too long");
        }
        if self.to.len() > Self::MAX_RECIPIENTS || self.cc.len() > Self::MAX_RECIPIENTS {
            return invalid("too many recipients");
        }
        if self.body.trim().is_empty() {
            return invalid("empty body");
        }
        if self.body.chars().count() > Self::MAX_BODY_CHARS {
            return invalid("body too long");
        }
        match (&self.reply_to_email_id, self.kind) {
            (Some(_), DraftKind::New) => invalid("a new email answers no email"),
            (Some(id), _) if id.trim().is_empty() => invalid("empty reply id"),
            _ => Ok(()),
        }
    }
}

/// What a chat trace records about the draft that rode in a turn: its size,
/// never its text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftTrace {
    pub kind: DraftKind,
    /// Characters of the draft's body.
    pub chars: u32,
    /// The draft did not fit the model's window, so the turn answered with
    /// the fixed "too long" reply instead of calling the model.
    pub too_long: bool,
}

// ── Reasoning trace ────────────────────────────────────────────────────────

/// Which retrieval/tool path the router picked for a given chat turn.
///
/// The router is strictly *one path or the other* — never both. This avoids
/// the failure mode where RAG retrieves stale sources AND tools are exposed,
/// confusing the model into ignoring the sources and re-searching anyway.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RouteMode {
    /// Pre-retrieve RAG sources into the turn. The tool loop still runs with
    /// every tool, so the model answers from the sources or calls a tool.
    RagFirst,
    /// Skip RAG, go straight to the tool loop. Sources are whatever the
    /// model retrieves via tool calls this turn.
    ToolsFirst,
}

/// One section (or part of a long section) of the bundled user guides
/// (`docs/site/<lang>/<page>.md`), the unit the chat's "EmailOps help"
/// retrieval indexes and cites. Produced by `services::help_docs::corpus`
/// from the markdown embedded in the binary, persisted to `help_doc_chunks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelpChunk {
    /// `"<lang>/<page>#<section_index>.<part>"` — stable across rebuilds.
    pub chunk_id: String,
    pub lang: String,
    pub page: String,
    /// Position of the section in the page. Identical across the four
    /// languages (the docs parity check pins heading counts), so it is the
    /// key used to swap a hit for its sibling in the UI language.
    pub section_index: i32,
    /// 0 for a section that fit in one chunk; 0..n when it was split.
    pub part: i32,
    /// Heading anchor: the explicit `{#id}` when the heading has one (those
    /// are shared across languages), otherwise a slug of the heading text.
    /// Empty for the page intro.
    pub anchor: String,
    pub page_title: String,
    pub heading: String,
    pub content: String,
    /// Where the app should navigate when an answer cites this section
    /// (`"settings/<tab>"` or `"view/<mode>"`), from the page's `nav:` front
    /// matter. `None` for sections with no natural place in the UI.
    pub nav_target: Option<String>,
}

/// What the help lookup did on a chat turn — the counterpart of
/// [`RetrievalTrace`] for the guides corpus, shown in the reasoning panel.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelpTrace {
    /// Language the sources were served in.
    pub lang: String,
    /// Distinct sections that came back from FTS + vector before the gate.
    pub candidates: i32,
    /// Sections that passed the similarity gate and rode in the prompt.
    pub included: i32,
    /// Best cosine similarity among the candidates, when vector search ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_similarity: Option<f32>,
    /// False when the corpus had no embeddings for the active model yet and
    /// the lookup fell back to FTS only.
    pub vector_available: bool,
    pub elapsed_ms: i64,
    /// `chunk_id`s that rode in the prompt, in citation order.
    #[serde(default)]
    pub chunk_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteDecision {
    pub mode: RouteMode,
    /// Short human-readable explanation (e.g. "heuristic: keyword 'latest' → tools_first").
    pub reason: String,
    /// Tokens/phrases the heuristic matched. Empty for LLM-routed decisions.
    #[serde(default)]
    pub matched_keywords: Vec<String>,
    /// Which classifier actually made the decision.
    pub classifier: String, // "heuristic" | "llm" | "forced"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetrievalTrace {
    pub vector_hits: i32,
    pub fts_hits: i32,
    pub fused_top_k: i32,
    pub elapsed_ms: i64,
    /// True if vector search fell back to FTS-only (timeout or error).
    #[serde(default)]
    pub vector_fallback: bool,
    /// Gmail categories that were searched this turn. Empty = all categories.
    #[serde(default)]
    pub categories: Vec<String>,
    /// Number of candidates collapsed away by thread-dedup (informational).
    #[serde(default)]
    pub thread_dedup_collapsed: i32,
    /// Sub-step timings (ms). `None` when the step didn't run (e.g. embedding
    /// skipped on vector fallback). Lets the UI render a per-step timeline
    /// instead of just the retrieval total.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vec_search_ms: Option<i64>,
    #[serde(default)]
    pub fts_search_ms: i64,
    #[serde(default)]
    pub fetch_ms: i64,
    #[serde(default)]
    pub expansion_ms: i64,
    /// Milliseconds spent in the optional LLM reranker stage. `None` when
    /// reranking was skipped (candidate pool too small or disabled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rerank_ms: Option<i64>,
    /// True when the reranker exceeded its budget and we fell back to pure
    /// RRF ordering. Surfaced so the eval report can show "why did the
    /// order not change?".
    #[serde(default)]
    pub rerank_timed_out: bool,
    /// Milliseconds spent in the query-rewrite / HyDE pre-step. `None` when
    /// skipped (short query or timeout).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_rewrite_ms: Option<i64>,
    /// The expanded retrieval query after HyDE/rewrite. Empty = original query used.
    #[serde(default)]
    pub expanded_query: String,
    /// Number of citations in the final answer that referenced a source
    /// number outside the retrieved set (hallucinated citations). Populated
    /// by the post-stream validator; 0 = all citations valid, -1 = not run.
    #[serde(default = "default_cite_check")]
    pub invalid_citations: i32,
}

fn default_cite_check() -> i32 {
    -1
}

/// One round-trip to the LLM. Emitted for every `chat_with_tools` round in the
/// tool loop plus the final streaming call, so the UI timeline can show
/// per-call latencies separately from tool-execution time.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmCallTrace {
    /// `"tool_round"` for each chat_with_tools call, `"final_stream"` for the
    /// streaming synthesis call.
    pub kind: String,
    /// Round index within the tool loop (0-based). `-1` for the final stream.
    pub round: i32,
    pub latency_ms: i64,
    /// How many tool calls the model asked for in this round. 0 for plain
    /// text answers or for the final stream.
    #[serde(default)]
    pub tool_calls_requested: i32,
    /// True when the call returned an error / timed out.
    #[serde(default)]
    pub failed: bool,
    /// Prompt tokens evaluated by the provider for this call (prefill size).
    /// `None` when the provider doesn't report token counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u32>,
    /// Wall-clock time the provider spent in prompt prefill (tokenise +
    /// context decode) before the first sampled token. Only the embedded
    /// llama.cpp backend reports this; HTTP providers leave it `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefill_ms: Option<i64>,
    /// Prompt tokens served from a reused KV-cache prefix instead of being
    /// re-evaluated. Only the embedded llama.cpp backend reports this; HTTP
    /// providers leave it `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_prompt_tokens: Option<u32>,
    /// Which `PrefixPlan` the actor picked for this call (embedded llama.cpp
    /// only). One of `"Extend" | "RestartFromAnchor" | "ColdPrefill"`. HTTP
    /// providers and old persisted traces leave it `None`. Tells the UI the
    /// *why* behind a cold prefill — route flip, anchor stale, etc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_plan: Option<String>,
    /// Token length of the system anchor (seq 2) BEFORE this call ran. Lets
    /// the UI mark "anchor wiped" when `sys_cached_before > 0` AND the plan
    /// is `ColdPrefill`. Embedded llama.cpp only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sys_cached_before: Option<u32>,
    /// Token length of the system anchor AFTER this call ran. Differs from
    /// `sys_cached_before` on route-flip cold prefills (wipe + reseed) or
    /// system-message growth. Embedded llama.cpp only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sys_cached_after: Option<u32>,
    /// Token length of the invariant system prefix used for this call (the
    /// `sys_tok` boundary computed from `system_prefix_bytes`). Embedded
    /// llama.cpp only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prefix_tokens: Option<u32>,
    /// Token boundary up to which seq 0 holds the stable prompt prefix.
    /// Everything past it is the volatile generation header decoded on seq 1
    /// only. Embedded llama.cpp only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stable_tokens: Option<u32>,
    /// Tokens dropped from the FRONT of the prompt to fit n_ctx. Non-zero
    /// when the prompt grew past `n_ctx − generation reserve` and the actor
    /// had to truncate. Distinct cause of cold prefills from anchor failure
    /// — the UI shows a dedicated "out-of-context" message when this fires.
    /// Embedded llama.cpp only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped_front_tokens: Option<u32>,
    /// Chars of the prompt this call was sent. With `prompt_tokens` it gives
    /// the next turn its chars-per-token ratio (see `services::chat::budget`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_chars: Option<u32>,
    /// Messages sent to the LLM at this round, formatted for tracing.
    /// Only populated when the `tracing` feature is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// Model's response: text content and/or tool-call JSON.
    /// Only populated when the `tracing` feature is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallTrace {
    pub name: String,
    /// Tool-loop round that issued this call (0-based). `-1` for preseeded
    /// shortcut tools that run before the LLM loop. Lets the UI render tool
    /// and LLM calls in true execution order. `#[serde(default)]` keeps old
    /// persisted traces (which lack the field) deserialising to `0`.
    #[serde(default)]
    pub round: i32,
    /// JSON arguments as sent to the tool.
    pub arguments: serde_json::Value,
    /// Truncated copy of the tool result (currently 16 KiB). Large enough for
    /// the eval report to show the full typical search_emails / get_thread
    /// output, small enough to bound the persisted trace JSON.
    pub result_preview: String,
    pub result_chars: i32,
    pub elapsed_ms: i64,
}

/// What a research-mode turn read: how many emails were gathered, how many
/// map batches ran, and how many emails yielded findings for the report.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchTrace {
    /// How the answer was delivered: a list or a count written in code, or a
    /// report written by the model. Older traces read as `analysis`.
    #[serde(default)]
    pub mode: ReportMode,
    /// Context window the batches were sized to.
    pub n_ctx: u32,
    /// Emails gathered for reading (what the estimate counted).
    #[serde(default)]
    pub planned_emails: u32,
    /// Candidates from the planner's filter (thread-expanded).
    pub search_hits: u32,
    /// Candidates found by meaning (plus keyword hits) for a topic question.
    #[serde(alias = "retrievalHits")]
    pub semantic_hits: u32,
    /// Emails actually read by the map step — fewer than `planned_emails`
    /// when the user stopped the run.
    pub emails_analyzed: u32,
    /// Map batches run.
    pub batches: u32,
    pub failed_batches: u32,
    /// Finding lines kept across all batches.
    pub findings: u32,
    /// Emails at least one finding cites.
    pub relevant_emails: u32,
    /// Condense calls needed to fit the notes into the report prompt.
    #[serde(default)]
    pub condense_calls: u32,
    /// The user pressed Stop before every batch was read.
    #[serde(default)]
    pub stopped: bool,
    pub gather_ms: i64,
    pub map_ms: i64,
    #[serde(default)]
    pub condense_ms: i64,
    pub reduce_ms: i64,
}

/// How a research answer is delivered (see `services::chat::research::mode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportMode {
    /// The matching conversations, listed in code — no report call.
    List,
    /// How many conversations match, then the list — no report call.
    Count,
    /// A report the model writes from every match: trends, summaries,
    /// comparisons, totals.
    #[default]
    Analysis,
}

/// What a research run would read, shown for the user to confirm before it
/// starts. `estimate_id` hands the gathered set to the run that follows.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchEstimate {
    pub estimate_id: String,
    pub emails: u32,
    pub batches: u32,
    pub seconds: u64,
    /// How the answer will be delivered.
    pub mode: ReportMode,
    /// The filter the gather ran, as `search_emails` arguments; `None` when
    /// the question is gathered by meaning.
    pub filter: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTrace {
    pub route: RouteDecision,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retrieval: Option<RetrievalTrace>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCallTrace>,
    pub model: String,
    pub total_elapsed_ms: i64,
    /// Wall-clock time spent inside the tool-call loop (all rounds combined),
    /// including the model round-trips between tool calls.
    #[serde(default)]
    pub tool_loop_ms: i64,
    /// Time spent streaming the final assistant answer. `None` when the model
    /// answered synchronously inside the tool loop (no follow-up stream).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_streaming_ms: Option<i64>,
    /// Per-LLM-call timing breakdown — one entry per tool-round chat_with_tools
    /// call plus the final stream, so the UI can show each individually.
    #[serde(default)]
    pub llm_calls: Vec<LlmCallTrace>,
    /// What the EmailOps-help lookup (bundled guides) did this turn. `None`
    /// when the feature is off or the turn short-circuited before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<HelpTrace>,
    /// Research-mode map-reduce stats. `None` on an ordinary turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub research: Option<ResearchTrace>,
    /// The turn in execution order — the one ordering every renderer (the
    /// reasoning panel, `emailops-cli chat --trace`, the eval report) walks.
    /// Built by `services::chat::trace_steps::plan_steps`; filled when the turn
    /// finishes and again when an older trace is read back without it.
    #[serde(default)]
    pub steps: Vec<TraceStep>,
    /// User skills whose instructions rode in this turn's prompt, and how they
    /// got there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied_skills: Vec<AppliedSkill>,
    /// The conversation's `search_emails` page as this turn left it: the next
    /// turn's `next_page` continues it. `None` on a turn that keeps no search
    /// state (a form fill) and on traces written before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_page: Option<SearchPageTrace>,
    /// What was cut from the prompt to fit the context window. `None` when
    /// nothing was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<BudgetTrace>,
    /// The answer stopped at the model's token limit, so it ends mid-way. Kept
    /// here and not in the answer text, which later turns replay to the model.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer_truncated: bool,
    /// The user's draft rode in this turn as context: its size, never its
    /// text. `None` on a turn without one and on traces written before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<DraftTrace>,
    /// Attachment `ns/id` keys (`meta/<id>` or `attach/<id>`) handed to the LLM
    /// by `get_attachments` during this turn. Feeds the frontend's
    /// `attachment://` allowlist validator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_attachment_ids: Vec<String>,
}

/// One thing the context budget cut from a chat prompt so it fits the window
/// (see `services::chat::budget`). Listed in the order they are applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BudgetCut {
    /// Earlier questions replayed without the emails they were asked with.
    #[serde(rename_all = "camelCase")]
    HistorySources { messages: u32 },
    /// Earlier messages left out of the prompt altogether.
    #[serde(rename_all = "camelCase")]
    HistoryTurns { messages: u32 },
    /// The open email thread, shown shorter than usual.
    #[serde(rename_all = "camelCase")]
    OpenThread { chars: u32 },
    /// This turn's retrieved emails, each shown with a shorter excerpt.
    #[serde(rename_all = "camelCase")]
    SourceExcerpts { chars_per_email: u32 },
    /// Retrieved emails left out of this turn's prompt.
    #[serde(rename_all = "camelCase")]
    SourcesDropped { emails: u32 },
    /// Tool results of this turn, shortened. `kept_chars` is the shortest
    /// length a result was cut to (before its note); `None` on traces written
    /// before it was recorded.
    #[serde(rename_all = "camelCase")]
    ToolResults {
        results: u32,
        chars_dropped: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kept_chars: Option<u32>,
    },
}

impl BudgetCut {
    /// Whether the cut took something away from what THIS turn's answer rests
    /// on, as opposed to older conversation history.
    pub fn affects_answer(&self) -> bool {
        !matches!(self, Self::HistorySources { .. } | Self::HistoryTurns { .. })
    }
}

/// How a chat turn's prompt was fitted to the context window. Absent when
/// nothing had to be cut.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetTrace {
    /// The window the prompt was sized to.
    pub n_ctx: u32,
    /// Tokens kept free for the reply.
    pub reply_reserve: u32,
    /// Largest prompt estimate of the turn, after the cuts.
    pub estimated_prompt_tokens: u32,
    pub cuts: Vec<BudgetCut>,
    /// False when the prompt still exceeded the window after every cut: the
    /// provider truncated it (or refused it) on its own.
    pub fits: bool,
}

impl BudgetTrace {
    /// Whether the user should be told: the answer may rest on shortened
    /// material, or the prompt did not fit at all.
    pub fn affects_answer(&self) -> bool {
        !self.fits || self.cuts.iter().any(BudgetCut::affects_answer)
    }
}

/// A `search_emails` page, persisted on the trace: the call's arguments and
/// where the next page starts. Recorded explicitly so a later turn never has
/// to read the position back out of the result text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPageTrace {
    pub args: serde_json::Value,
    pub next_offset: i32,
    pub total: i32,
}

/// A user skill applied to a turn before the model saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppliedSkill {
    pub name: String,
    pub via: SkillVia,
}

/// Who chose a skill for the turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillVia {
    /// The user typed `/name`.
    Slash,
    /// The query planner picked it. Skills are `/name`-only now; kept so traces
    /// saved before that still read back.
    Planner,
}

/// One step of a turn, in execution order. `Llm` and `Tool` point into
/// `ChatTrace::llm_calls` / `tool_calls`; the other steps read their own
/// block of the trace (`route`, `retrieval`, `help`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TraceStep {
    Route,
    Research,
    Retrieval,
    Help,
    /// The user skills applied before the model ran (`ChatTrace::applied_skills`).
    Skill,
    /// What the context budget cut from the prompt (`ChatTrace::budget`).
    Budget,
    #[serde(rename_all = "camelCase")]
    Llm {
        index: usize,
        /// Prompt tokens served from the KV cache, when the provider reports it.
        kv_cache: Option<KvCacheStats>,
        /// What the call did to the prompt cache, when the provider reports it.
        cache_action: Option<CacheAction>,
    },
    Tool {
        index: usize,
    },
}

/// KV-cache reuse for one LLM call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvCacheStats {
    /// Prompt tokens served from the reused prefix.
    pub cached: u32,
    /// Prompt tokens in the call.
    pub total: u32,
    /// Whole-number percentage served from cache.
    pub pct: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CacheActionKind {
    Extend,
    AnchorHit,
    Wiped,
    ColdFresh,
}

/// What one LLM call did to the prompt cache, with a one-line explanation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheAction {
    pub kind: CacheActionKind,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStreamEvent {
    pub message_id: String,
    pub conversation_id: String,
    pub token: String,
    pub done: bool,
    /// Set on the final event when a fatal error occurred; the assistant row
    /// content will also be replaced with the error text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Completion token count (from Ollama eval_count). Only set when `done == true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_count: Option<i32>,
    /// Wall-clock latency of the full turn (retrieval + streaming) in ms. Only set when `done == true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<i64>,
    /// When `Some(true)`, `token` REPLACES the bubble content instead of
    /// appending. Emitted by the contradiction-guard retry, whose corrected
    /// answer must overwrite the wrong answer that already streamed live.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSourcesEvent {
    pub message_id: String,
    pub conversation_id: String,
    pub sources: Vec<ChatMessageSource>,
}

/// Coarse processing stage of an in-flight chat turn. Emitted on the
/// `chat-phase` event at each stage boundary so the UI can show an LM
/// Studio-style "Processing…" status before any answer tokens stream — the
/// most common "what is it doing / is it stuck?" question. Ordered by when
/// each stage occurs in `run_chat_turn`.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ChatPhase {
    /// Waiting in the AI queue for the task running before it to finish.
    Queued,
    /// Classifying the route (RAG-first vs tools-first).
    Routing,
    /// Retrieving relevant emails (hybrid vector + FTS).
    Retrieving,
    /// Looking up contacts (`search_contacts`).
    SearchingContacts,
    /// Searching the mailbox (`search_emails`).
    SearchingEmails,
    /// Fetching a specific email or thread body (`get_email_body` / `get_thread`).
    RetrievingEmail,
    /// Generating an email draft (`generate_email_draft`).
    GeneratingDraft,
    /// Running any other tool in the loop — generic fallback when no
    /// tool-specific phase applies.
    RunningTools,
    /// Research mode: gathering candidates and reading them in batches. The
    /// `chat-research-progress` event carries the batch counts.
    Researching,
    /// Reading an open PDF too long for one prompt, part by part.
    ReadingDocument,
    /// Streaming the final assistant answer.
    Generating,
}

/// Progress of a research-mode turn, emitted on `chat-research-progress` as
/// each stage starts and after every map batch, so a turn that takes minutes
/// shows how far along it is.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatResearchProgressEvent {
    pub message_id: String,
    pub conversation_id: String,
    /// `"gathering"`, `"reading"` or `"writing"`.
    pub stage: String,
    /// Batches finished so far / in total (0/0 while gathering).
    pub batch: u32,
    pub batches: u32,
    /// Emails read so far / in total.
    pub emails_read: u32,
    pub emails_total: u32,
    /// Matches found so far.
    pub matches: u32,
    /// The latest few matches, newest last: enough for the user to see
    /// whether the run is finding the right mail and cancel it if not.
    pub recent: Vec<ResearchMatchPreview>,
}

/// One match as the research progress shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchMatchPreview {
    pub email_id: String,
    pub date: String,
    pub subject: String,
    /// The first finding the reading step kept for this email.
    pub finding: String,
    /// Emails of this conversation that matched.
    pub emails: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatPhaseEvent {
    pub message_id: String,
    pub conversation_id: String,
    pub phase: ChatPhase,
}

/// Emitted when the backend auto-derives a conversation title from the first
/// user turn, so the sidebar updates live.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRenamedEvent {
    pub conversation_id: String,
    pub title: String,
}

/// Emitted when a chat turn's reasoning trace is finalized. The UI appends
/// this to the assistant message and renders it as a collapsible section.
/// Also carries the structural email-ref allowlist — same fire-and-forget
/// delivery as the trace, so MessageBubble has both signals available the
/// moment streaming concludes. (The refs aren't *reasoning data* per se,
/// but the trace event is the natural last-event hook in the turn and
/// adding a parallel `chat-email-refs` event would duplicate plumbing for
/// a one-shot delivery.)
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTraceEvent {
    pub message_id: String,
    pub conversation_id: String,
    pub trace: ChatTrace,
    /// Email IDs aggregated across every tool call in this turn. Frontend
    /// uses it as an allowlist when rendering `email://EMAIL_ID` markdown
    /// links the LLM emitted. Empty when no tools ran (RagFirst route).
    #[serde(default)]
    pub referenced_email_ids: Vec<String>,
    /// Same shape for draft ids — feeds the `draft://DRAFT_ID` chip
    /// validator.
    #[serde(default)]
    pub referenced_draft_ids: Vec<String>,
}

// ── Memory subsystem ───────────────────────────────────────────────────────

/// A durable fact stored in agent memory. Candidates are promoted to
/// `status="promoted"` by the consolidation job once their score crosses the
/// threshold; low-score candidates are retired after a TTL.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFact {
    pub id: String,
    pub account_id: String,
    /// "user" | "contact" | "domain" | "project"
    pub subject_kind: String,
    pub subject_key: String,
    pub fact: String,
    /// "extraction" | "user" | "consolidation"
    pub source: String,
    pub source_email_id: Option<String>,
    pub confidence: f64,
    pub score: f64,
    /// "candidate" | "promoted" | "retired"
    pub status: String,
    pub last_used_at: Option<i64>,
    /// Life-context classification: "personal" | "professional". `None` when
    /// the extractor didn't classify (e.g. older rows, user-added facts).
    pub domain: Option<String>,
    /// Temporal classification: "atemporal" (stable over months/years, e.g.
    /// role, preference, project) | "deciduous" (useful only briefly, e.g.
    /// "out of office next Tuesday").
    pub vigency: Option<String>,
    /// Company tag derived from the recipient domain stem (TLD stripped,
    /// lower-cased). When an email has multiple recipients, the most frequent
    /// domain wins. `None` for facts extracted before this field existed or
    /// when no recipient domain could be determined.
    pub company: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Per-thread computed state. One row per (account, thread).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadState {
    pub account_id: String,
    pub thread_id: String,
    /// "user" | "them" | "resolved" | "unknown"
    pub awaiting: String,
    pub last_inbound_at: Option<i64>,
    pub last_outbound_at: Option<i64>,
    pub last_touched_at: i64,
    pub summary: Option<String>,
    pub commitment: Option<String>,
    pub deadline_at: Option<i64>,
    pub participants: Vec<String>,
    pub updated_at: i64,
}

/// Action item persisted in the memory subsystem. Surfaced in the Tasks panel
/// and to the agent via the list_pending_tasks tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingTask {
    pub id: String,
    pub account_id: String,
    pub title: String,
    pub detail: Option<String>,
    /// "extracted" | "chat" | "user"
    pub source: String,
    pub source_email_id: Option<String>,
    pub source_thread_id: Option<String>,
    /// "me" or an email address.
    pub assignee: String,
    /// "open" | "done" | "snoozed" | "dismissed"
    pub status: String,
    /// "low" | "normal" | "high"
    pub priority: String,
    pub due_at: Option<i64>,
    pub completed_at: Option<i64>,
    /// Company tag derived from the recipient domain stem of the source email.
    /// Parallels `MemoryFact.company` and drives the task view quick-filter.
    pub company: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One row in the `interaction_events` log. Short-lived; the dream job prunes
/// rows older than 30 days.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InteractionEvent {
    pub id: i64,
    pub account_id: String,
    /// "read" | "reply" | "draft" | "tag" | "search" | "chat_turn" | "archive"
    pub kind: String,
    pub email_id: Option<String>,
    pub thread_id: Option<String>,
    /// Free-form JSON payload; shape depends on `kind`.
    pub payload_json: Option<String>,
    pub created_at: i64,
}

// ── Tag priority ───────────────────────────────────────────────────────────

/// Priority scoring for a tag (per account). Raw signals are persisted in the
/// `tag_priority` table; `priority_score` is computed at read time by
/// `services::tag_priority::get_priorities` so the formula can be tuned
/// without a migration.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagPriority {
    pub tag_type: String,
    pub tag_value: String,
    pub sent_count: i32,
    pub received_count: i32,
    pub last_activity_at: Option<i64>,
    pub priority_score: f64,
}

/// One tag value with the number of threads carrying it, for a single
/// `tag_type` and account scope. Computed live from `email_tags` (see
/// `services::filters::get_tag_stats`) rather than read from the cached
/// `smart_filter_suggestions` table, so the tag board reflects classification
/// that landed since the last "recalculate filters".
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagStat {
    /// The account whose threads this count covers. `None` when the caller
    /// asked for tag values aggregated across the whole scope.
    pub account_id: Option<String>,
    pub tag_value: String,
    pub count: i32,
    /// Share of this tag's messages that the user sent — an explicit act, and
    /// the strongest available signal that the tag matters to them.
    pub sent_share: f64,
    /// Share that the user has read. Weaker than replying, but it separates
    /// mail they consume from mail they ignore.
    pub read_share: f64,
    /// Newest message carrying this tag, unix seconds.
    pub last_activity_at: Option<i64>,
    /// Engagement decayed by recency, 0..1. Drives the board's block order.
    pub score: f64,
}

/// Everyone other than the account owner who appears in a thread — senders and
/// recipients alike, most recently active first.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadParticipants {
    pub thread_id: String,
    /// Display names where the mail carried one, addresses otherwise.
    pub names: Vec<String>,
}

/// Slice of the mailbox a board query looks at: which Gmail categories, and
/// which time range. Both are optional narrowings — the default is "every
/// category, all of time" so an omitted field never hides mail.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EmailWindow {
    /// Categories to include. Empty means every category.
    pub categories: Vec<String>,
    /// Case-insensitive substring the tag value must contain. Blank or absent
    /// means no filter. Lets the board reach values that ranking would never
    /// surface — company alone has thousands.
    pub search: Option<String>,
    /// Inclusive lower bound on `emails.timestamp` (unix seconds).
    pub since: Option<i64>,
    /// Exclusive upper bound. Half-open so back-to-back day ranges cannot
    /// both claim a thread that lands exactly on the boundary.
    pub until: Option<i64>,
    /// Also drop mail the junk detector called graymail. Spam and phishing are
    /// always excluded; bulk newsletters and receipts are the user's call,
    /// driven by the same `junk_flagged_action` preference as the inbox.
    pub hide_graymail: bool,
    /// Count and list a thread under the tag of its newest classified message
    /// only. Off, a thread matches every tag any of its messages carries — the
    /// inbox filter rule — which put one six-message thread in four board
    /// blocks at once.
    pub latest_tag_only: bool,
    /// Count by the list's rules, for the sidebar: folders in, flagged mail in.
    /// Off, the Tag Board's: it summarises mail, and flagged mail stays out.
    pub match_list: bool,
}

impl EmailWindow {
    /// SQL fragment + bind values for this window, against table alias `alias`.
    /// Returns an empty fragment when nothing is narrowed.
    pub fn sql(&self, alias: &str, next_index: &mut usize) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
        let mut parts: Vec<String> = Vec::new();
        let mut binds: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

        if !self.categories.is_empty() {
            let placeholders: Vec<String> = self
                .categories
                .iter()
                .map(|_| {
                    let p = format!("?{}", next_index);
                    *next_index += 1;
                    p
                })
                .collect();
            parts.push(format!("{alias}.category IN ({})", placeholders.join(", ")));
            for c in &self.categories {
                binds.push(Box::new(c.clone()));
            }
        }
        if let Some(since) = self.since {
            parts.push(format!("{alias}.timestamp >= ?{next_index}"));
            *next_index += 1;
            binds.push(Box::new(since));
        }
        if let Some(until) = self.until {
            parts.push(format!("{alias}.timestamp < ?{next_index}"));
            *next_index += 1;
            binds.push(Box::new(until));
        }

        let sql = if parts.is_empty() {
            String::new()
        } else {
            format!(" AND {}", parts.join(" AND "))
        };
        (sql, binds)
    }
}

/// Write-side input for a new pending task. Separate from `PendingTask` so
/// callers don't fabricate id/timestamps and to keep the Tauri command
/// surface small.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTaskRequest {
    pub account_id: String,
    pub title: String,
    pub detail: Option<String>,
    pub priority: Option<String>,
    pub due_at: Option<i64>,
    pub source_email_id: Option<String>,
    pub source_thread_id: Option<String>,
    /// Defaults to "user" when omitted.
    pub source: Option<String>,
    /// Optional company tag; when the caller omits it we fall back to deriving
    /// from the source email (or leave it `NULL` for chat-originated tasks).
    pub company: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::error::AppError;
    use super::*;

    #[test]
    fn a_new_account_gets_the_first_palette_colour_no_account_uses() {
        assert_eq!(AccountColor::next_free(&[]), AccountColor::Blue);
        assert_eq!(
            AccountColor::next_free(&[AccountColor::Blue, AccountColor::Amber]),
            AccountColor::Emerald
        );
    }

    #[test]
    fn once_every_colour_is_taken_the_least_used_one_comes_next() {
        let mut used = AccountColor::ALL.to_vec();
        used.push(AccountColor::Blue);
        assert_eq!(AccountColor::next_free(&used), AccountColor::Emerald);
    }

    #[test]
    fn account_colour_round_trips_through_its_wire_name() {
        for color in AccountColor::ALL {
            assert_eq!(AccountColor::parse(color.as_str()), Some(color));
            assert_eq!(serde_json::to_value(color).unwrap(), color.as_str());
        }
        assert_eq!(AccountColor::parse("teal"), None);
    }

    /// The demo mailbox seeds a saved chat whose trace is this fixture
    /// (`scripts/generate_demo_db.py`); the docs check opens its reasoning
    /// panel. A round trip, not just a parse: serde drops a field it no longer
    /// knows, so a renamed one would load silently and render nothing.
    #[test]
    fn the_demo_chat_trace_fixture_round_trips_through_chat_trace() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../scripts/demo_fixtures/chat_reasoning_en.json")).unwrap();
        let trace = fixture["trace"].clone();
        let parsed: ChatTrace = serde_json::from_value(trace.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), trace);
        assert!(!parsed.steps.is_empty(), "the reasoning panel walks `steps`");
    }

    #[test]
    fn chat_phase_serializes_as_camel_case_strings() {
        // The frontend `ChatPhase` union and the i18n `chat:processing.*` keys
        // are keyed off these exact wire values — keep them in lockstep.
        assert_eq!(serde_json::to_value(ChatPhase::Routing).unwrap(), "routing");
        assert_eq!(serde_json::to_value(ChatPhase::Retrieving).unwrap(), "retrieving");
        assert_eq!(
            serde_json::to_value(ChatPhase::SearchingContacts).unwrap(),
            "searchingContacts"
        );
        assert_eq!(
            serde_json::to_value(ChatPhase::SearchingEmails).unwrap(),
            "searchingEmails"
        );
        assert_eq!(
            serde_json::to_value(ChatPhase::RetrievingEmail).unwrap(),
            "retrievingEmail"
        );
        assert_eq!(
            serde_json::to_value(ChatPhase::GeneratingDraft).unwrap(),
            "generatingDraft"
        );
        assert_eq!(serde_json::to_value(ChatPhase::RunningTools).unwrap(), "runningTools");
        assert_eq!(serde_json::to_value(ChatPhase::Generating).unwrap(), "generating");
        assert_eq!(serde_json::to_value(ChatPhase::Queued).unwrap(), "queued");
    }

    #[test]
    fn chat_phase_event_uses_camel_case_field_names() {
        let event = ChatPhaseEvent {
            message_id: "m1".into(),
            conversation_id: "c1".into(),
            phase: ChatPhase::Generating,
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["messageId"], "m1");
        assert_eq!(json["conversationId"], "c1");
        assert_eq!(json["phase"], "generating");
    }

    fn reply_draft() -> ChatDraftContext {
        ChatDraftContext {
            kind: DraftKind::Reply,
            subject: "Re: Q3 report".into(),
            to: vec!["ana@example.com".into()],
            cc: Vec::new(),
            body: "Hi Ana, the report is attached.".into(),
            reply_to_email_id: Some("email-1".into()),
        }
    }

    fn rejects(draft: &ChatDraftContext) -> bool {
        matches!(draft.validate(), Err(AppError::InvalidInput(_)))
    }

    #[test]
    fn a_reply_draft_within_every_limit_is_valid() {
        assert!(reply_draft().validate().is_ok());
    }

    #[test]
    fn a_draft_body_is_capped_at_its_input_limit() {
        let mut draft = reply_draft();
        draft.body = "a".repeat(ChatDraftContext::MAX_BODY_CHARS);
        assert!(draft.validate().is_ok());
        draft.body.push('a');
        assert!(rejects(&draft));
    }

    #[test]
    fn a_draft_body_limit_counts_characters_not_bytes() {
        let mut draft = reply_draft();
        draft.body = "ñ".repeat(ChatDraftContext::MAX_BODY_CHARS);
        assert!(draft.validate().is_ok());
    }

    #[test]
    fn a_draft_with_a_blank_body_is_rejected() {
        let mut draft = reply_draft();
        draft.body = " \n\t".into();
        assert!(rejects(&draft));
    }

    #[test]
    fn a_draft_subject_is_capped_at_its_input_limit() {
        let mut draft = reply_draft();
        draft.subject = "s".repeat(ChatDraftContext::MAX_SUBJECT_CHARS);
        assert!(draft.validate().is_ok());
        draft.subject.push('s');
        assert!(rejects(&draft));
    }

    #[test]
    fn a_draft_takes_at_most_fifty_addresses_in_to_and_in_cc() {
        let addresses = |n: usize| (0..n).map(|i| format!("p{i}@example.com")).collect::<Vec<_>>();
        let mut draft = reply_draft();
        draft.to = addresses(ChatDraftContext::MAX_RECIPIENTS);
        draft.cc = addresses(ChatDraftContext::MAX_RECIPIENTS);
        assert!(draft.validate().is_ok());

        let mut too_many_to = draft.clone();
        too_many_to.to = addresses(ChatDraftContext::MAX_RECIPIENTS + 1);
        assert!(rejects(&too_many_to));

        let mut too_many_cc = draft;
        too_many_cc.cc = addresses(ChatDraftContext::MAX_RECIPIENTS + 1);
        assert!(rejects(&too_many_cc));
    }

    #[test]
    fn only_a_reply_draft_names_the_email_it_answers() {
        for (kind, reply_to, valid) in [
            (DraftKind::New, None, true),
            (DraftKind::New, Some("email-1"), false),
            (DraftKind::Reply, Some("email-1"), true),
            (DraftKind::ReplyAll, Some("email-1"), true),
            // The chat leaves the id out when the reply belongs to another
            // account, so a reply without one is still a valid draft.
            (DraftKind::Reply, None, true),
            (DraftKind::ReplyAll, None, true),
            (DraftKind::Reply, Some("  "), false),
        ] {
            let mut draft = reply_draft();
            draft.kind = kind;
            draft.reply_to_email_id = reply_to.map(str::to_string);
            assert_eq!(draft.validate().is_ok(), valid, "{kind:?} with {reply_to:?}");
        }
    }

    #[test]
    fn a_draft_crosses_the_ipc_boundary_in_camel_case() {
        let draft: ChatDraftContext = serde_json::from_value(serde_json::json!({
            "kind": "replyAll",
            "subject": "Re: Q3 report",
            "to": ["ana@example.com"],
            "cc": [],
            "body": "Hi Ana",
            "replyToEmailId": "email-1"
        }))
        .unwrap();
        assert_eq!(draft.kind, DraftKind::ReplyAll);
        assert_eq!(draft.reply_to_email_id.as_deref(), Some("email-1"));
    }

    #[test]
    fn a_trace_written_before_drafts_existed_still_reads() {
        let trace: ChatTrace = serde_json::from_value(serde_json::json!({
            "route": {"mode": "tools_first", "reason": "r", "classifier": "heuristic"},
            "model": "m",
            "totalElapsedMs": 1
        }))
        .unwrap();
        assert!(trace.draft.is_none());
    }

    #[test]
    fn a_draft_trace_serializes_without_any_draft_text() {
        let trace = DraftTrace {
            kind: DraftKind::Reply,
            chars: 31,
            too_long: false,
        };
        let json = serde_json::to_value(&trace).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"kind": "reply", "chars": 31, "tooLong": false})
        );
    }
}
