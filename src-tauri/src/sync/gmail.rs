use crate::services::app_handle::AppHandle;
use crate::util::email_addr::split_address_list;
use async_trait::async_trait;
use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;
#[cfg(feature = "desktop")]
use tauri::Emitter;
use tokio::time::sleep;

use crate::models::error::{AppError, Result};
use crate::models::{AppLogEvent, Email};
use crate::sync::http_retry::RetryPolicy;
use crate::sync::provider::{
    self, EmailBody, EmailProvider, HistoryListing, HistoryPage, MessageChange, MessageRef, RemoteLabels,
};

pub use crate::sync::provider::EmailAttachment;

/// Pick the local `mailbox` value for a message based on its Gmail labels.
///
/// The main inbox sync pass intentionally fetches `in:sent` so the user's own
/// replies show up alongside the thread. Without this mapping those rows land
/// with `mailbox = "inbox"` and appear as standalone items in the inbox view.
///
/// Self-sent emails (the user emailing themselves) carry both `INBOX` and
/// `SENT` — they stay in the inbox.
pub(crate) fn mailbox_from_labels(labels: &[String]) -> &'static str {
    let has = |label: &str| labels.iter().any(|l| l == label);
    if has("TRASH") {
        "trash"
    } else if has("SPAM") {
        "spam"
    } else if has("SENT") && !has("INBOX") {
        "sent"
    } else if has("INBOX") {
        "inbox"
    } else {
        // Gmail's archive is the absence of INBOX ("All Mail" only).
        "archive"
    }
}

pub(crate) const GMAIL_API_BASE: &str = "https://gmail.googleapis.com/gmail/v1";
const GMAIL_BATCH_URL: &str = "https://www.googleapis.com/batch/gmail/v1";
const GMAIL_MAX_RETRIES: u32 = 5;
/// Records per `users.history.list` page (the API default; its maximum is 500).
const GMAIL_HISTORY_PAGE_SIZE: u32 = 100;
/// Sub-requests per `format=minimal` batch. Google caps a batch at 100 calls
/// and recommends staying at or below 50.
const GMAIL_LABEL_BATCH_SIZE: usize = 50;
const GMAIL_INITIAL_BACKOFF_MS: u64 = 1_000;
const GMAIL_MAX_BACKOFF_MS: u64 = 30_000;

#[derive(Debug, Deserialize)]
struct GmailProfile {
    #[serde(rename = "emailAddress")]
    email_address: String,
    #[serde(rename = "messagesTotal")]
    messages_total: Option<i64>,
    /// The mailbox's current history record id.
    #[serde(rename = "historyId")]
    history_id: Option<String>,
}

/// `users.history.list` response.
#[derive(Debug, Deserialize)]
struct GmailHistoryList {
    #[serde(default)]
    history: Vec<GmailHistoryRecord>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
    /// The mailbox's current history record id.
    #[serde(rename = "historyId")]
    history_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GmailHistoryRecord {
    id: String,
    #[serde(rename = "labelsAdded", default)]
    labels_added: Vec<GmailHistoryLabelChange>,
    #[serde(rename = "labelsRemoved", default)]
    labels_removed: Vec<GmailHistoryLabelChange>,
    #[serde(rename = "messagesDeleted", default)]
    messages_deleted: Vec<GmailHistoryMessage>,
}

#[derive(Debug, Deserialize)]
struct GmailHistoryLabelChange {
    message: GmailHistoryMessageRef,
    /// The labels added or removed — not the message's label set.
    #[serde(rename = "labelIds", default)]
    label_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct GmailHistoryMessage {
    message: GmailHistoryMessageRef,
}

#[derive(Debug, Deserialize)]
struct GmailHistoryMessageRef {
    id: String,
}

/// Pure: a `users.history.list` answer as a provider-neutral page, records in
/// order. Once this page is applied a later listing resumes from the
/// mailbox's current position when it was the last page, otherwise from the
/// page's last record (`start` when the page carried none).
fn history_page_from(list: GmailHistoryList, start: &str) -> HistoryPage {
    let last_record = list.history.last().map(|record| record.id.clone());
    let mut changes = Vec::new();
    for record in list.history {
        for change in record.labels_removed {
            changes.push(MessageChange::LabelsRemoved {
                id: change.message.id,
                labels: change.label_ids,
            });
        }
        for change in record.labels_added {
            changes.push(MessageChange::LabelsAdded {
                id: change.message.id,
                labels: change.label_ids,
            });
        }
        for deleted in record.messages_deleted {
            changes.push(MessageChange::Deleted { id: deleted.message.id });
        }
    }
    let resume_cursor = if list.next_page_token.is_some() {
        last_record
    } else {
        list.history_id.or(last_record)
    };
    HistoryPage {
        changes,
        resume_cursor: resume_cursor.unwrap_or_else(|| start.to_string()),
        next_page_token: list.next_page_token,
    }
}

#[derive(Debug, Deserialize)]
struct GmailSendAsList {
    #[serde(rename = "sendAs", default)]
    send_as: Vec<GmailSendAs>,
}

/// One "Send mail as" address. `displayName` is the name Gmail itself puts in
/// the From header when sending from that address.
#[derive(Debug, Deserialize)]
struct GmailSendAs {
    #[serde(rename = "sendAsEmail")]
    send_as_email: String,
    #[serde(rename = "displayName", default)]
    display_name: String,
    #[serde(rename = "isPrimary", default)]
    is_primary: bool,
    /// HTML signature Gmail's web client inserts for this address.
    #[serde(default)]
    signature: String,
}

/// The signature set on the send-as entry of `email`. `None` when that
/// address has none (Gmail keeps one per address; there is no fallback).
fn pick_send_as_signature(entries: &[GmailSendAs], email: &str) -> Option<String> {
    entries
        .iter()
        .find(|e| e.send_as_email.eq_ignore_ascii_case(email))
        .map(|e| e.signature.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Display name Gmail uses for `email`: its own send-as name, else the primary
/// address's (Gmail's rule for custom "from" addresses). Empty when neither
/// has one.
fn pick_send_as_display_name(entries: &[GmailSendAs], email: &str) -> String {
    let named = |e: &&GmailSendAs| !e.display_name.trim().is_empty();
    entries
        .iter()
        .find(|e| e.send_as_email.eq_ignore_ascii_case(email))
        .filter(named)
        .or_else(|| entries.iter().find(|e| e.is_primary).filter(named))
        .map(|e| e.display_name.trim().to_string())
        .unwrap_or_default()
}

#[derive(Debug, Deserialize)]
struct GmailMessageList {
    messages: Option<Vec<GmailMessageRef>>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct GmailMessageRef {
    pub id: String,
    #[serde(rename = "threadId")]
    pub thread_id: String,
}

/// A `format=minimal` message read: no payload, just the labels that say
/// which mailbox the message sits in now.
/// The answer to `users.messages.modify`: the message, with its thread.
#[derive(Debug, Deserialize)]
struct GmailModifiedMessage {
    #[serde(rename = "threadId")]
    thread_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GmailMessageLabels {
    #[serde(rename = "labelIds", default)]
    label_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct GmailMessage {
    id: String,
    #[serde(rename = "threadId")]
    thread_id: String,
    #[serde(rename = "labelIds")]
    label_ids: Option<Vec<String>>,
    snippet: String,
    payload: GmailPayload,
    #[serde(rename = "internalDate")]
    internal_date: String,
    /// The whole message in bytes, attachments included.
    #[serde(rename = "sizeEstimate", default)]
    size_estimate: Option<i64>,
}

/// Draft resource where we only need the draft `id`. Used for `drafts.create`,
/// `drafts.update`, and `drafts.list` entries — all of which return the nested
/// `message` in MINIMAL format (no `payload`). Deserializing that partial
/// message into the full [`GmailMessage`] fails, so those paths must decode the
/// id plus the nested message's id. Read with `format=full` — see
/// [`GmailDraft`] — when the message body is actually needed.
#[derive(Debug, Deserialize)]
struct GmailDraftId {
    id: String,
    /// MINIMAL-format message stub. Its `id` is the draft's change token:
    /// Gmail replaces the underlying message on every draft save, so an
    /// unchanged id proves the content is untouched and the `drafts.get` can
    /// be skipped. Absent on the create/update responses, which don't need it.
    #[serde(default)]
    message: Option<GmailDraftMessageRef>,
}

/// Just enough of a MINIMAL-format draft message to read its id.
#[derive(Debug, Deserialize)]
struct GmailDraftMessageRef {
    id: String,
}

/// Full draft resource, decoded only from a `format=full` fetch where the
/// nested `message` carries a complete payload.
#[derive(Debug, Deserialize)]
struct GmailDraft {
    #[allow(dead_code)]
    id: String,
    message: Option<GmailMessage>,
}

#[derive(Debug, Deserialize)]
struct GmailDraftList {
    drafts: Option<Vec<GmailDraftId>>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GmailPayload {
    headers: Vec<GmailHeader>,
    body: Option<GmailBody>,
    parts: Option<Vec<GmailPart>>,
    #[serde(rename = "mimeType")]
    mime_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GmailHeader {
    name: String,
    value: String,
}

#[derive(Debug, Deserialize)]
struct GmailBody {
    data: Option<String>,
    #[allow(dead_code)]
    size: i64,
    #[serde(rename = "attachmentId")]
    attachment_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GmailPart {
    #[serde(rename = "mimeType")]
    mime_type: String,
    filename: Option<String>,
    headers: Option<Vec<GmailHeader>>,
    body: Option<GmailBody>,
    parts: Option<Vec<GmailPart>>,
}

#[derive(Debug, Deserialize)]
struct GmailApiErrorEnvelope {
    error: Option<GmailApiError>,
}

#[derive(Debug, Deserialize)]
struct GmailApiError {
    message: Option<String>,
    errors: Option<Vec<GmailApiErrorDetail>>,
}

#[derive(Debug, Deserialize)]
struct GmailApiErrorDetail {
    reason: Option<String>,
}

pub struct GmailClient {
    client: Client,
    /// Interior-mutable so it can be updated on a transparent 401-refresh without `&mut self`.
    access_token: std::sync::Mutex<String>,
    /// Interior-mutable so rotated refresh tokens replace the initial one in place.
    refresh_token: std::sync::Mutex<Option<String>>,
    app: Option<AppHandle>,
    account_id: Option<String>,
    /// Base URL for the Gmail API. Defaults to [`GMAIL_API_BASE`]; override
    /// via [`GmailClient::with_base_url`] in tests so the client can be
    /// pointed at a `MockProviderServer` (see `sync::mock`).
    base_url: String,
    /// Batch endpoint. Defaults to [`GMAIL_BATCH_URL`] and moves with
    /// [`GmailClient::with_base_url`], so a test never reaches Google's.
    batch_url: String,
}

/// Metadata about a file attachment in an email (not inline body parts).
#[derive(Debug, Clone)]
pub struct AttachmentInfo {
    /// Gmail attachment ID for large attachments, empty for small inline ones.
    pub attachment_id: String,
    pub filename: String,
    pub mime_type: String,
    pub size: i64,
    /// Base64 data for small inline attachments (when attachment_id is empty).
    pub inline_data: Option<String>,
}

/// Email category parsed from Gmail labels
#[derive(Debug, Clone, PartialEq)]
pub enum EmailCategory {
    Primary,
    Social,
    Promotions,
    Updates,
    Forums,
}

impl EmailCategory {
    pub fn from_labels(labels: &[String]) -> Self {
        for label in labels {
            match label.as_str() {
                "CATEGORY_SOCIAL" => return Self::Social,
                "CATEGORY_PROMOTIONS" => return Self::Promotions,
                "CATEGORY_UPDATES" => return Self::Updates,
                "CATEGORY_FORUMS" => return Self::Forums,
                "CATEGORY_PERSONAL" => return Self::Primary,
                _ => {}
            }
        }
        Self::Primary
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Social => "social",
            Self::Promotions => "promotions",
            Self::Updates => "updates",
            Self::Forums => "forums",
        }
    }

    pub fn is_promotions(&self) -> bool {
        matches!(self, Self::Promotions)
    }
}

impl GmailClient {
    pub fn new(
        access_token: String,
        refresh_token: Option<String>,
        app: Option<AppHandle>,
        account_id: Option<String>,
    ) -> Self {
        Self {
            client: crate::sync::http_client::provider_http_client(crate::sync::http_client::MAIL_REQUEST_TIMEOUT),
            access_token: std::sync::Mutex::new(access_token),
            refresh_token: std::sync::Mutex::new(refresh_token),
            app,
            account_id,
            base_url: GMAIL_API_BASE.to_string(),
            batch_url: GMAIL_BATCH_URL.to_string(),
        }
    }

    /// Override the Gmail API base URL. Production code never calls this —
    /// the `MockProviderServer` test harness uses it to redirect HTTP traffic
    /// at a `wiremock` instance loaded from a recorded cassette.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self.batch_url = format!("{}/batch/gmail/v1", self.base_url);
        self
    }

    /// Refresh the access token using the per-account singleflight helper and
    /// update both access and rotated refresh tokens in place.
    async fn refresh_access_token(&self) -> Result<()> {
        let Some(account_id) = &self.account_id else {
            return Err(AppError::AuthError(
                "Gmail token refresh failed: account ID unknown.".to_string(),
            ));
        };
        let failed_access = self
            .access_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let fallback_refresh = self
            .refresh_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if fallback_refresh.is_none() {
            return Err(AppError::AuthError(
                "Gmail session expired and no refresh token is stored. Please re-authenticate.".to_string(),
            ));
        }
        let mut new_tokens = crate::services::accounts::refresh_oauth_tokens_singleflight(
            account_id,
            "gmail",
            Some(&failed_access),
            fallback_refresh.as_deref(),
        )
        .await?;
        *self
            .access_token
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = std::mem::take(&mut new_tokens.access_token);
        if let Some(rotated) = new_tokens.refresh_token.take() {
            *self
                .refresh_token
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rotated);
        }
        Ok(())
    }

    pub async fn get_profile(&self) -> Result<(String, String)> {
        let url = format!("{}/users/me/profile", self.base_url);
        let response = self.send_get_with_retry(&url, "get profile").await?;

        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to get profile: {}", error_text)));
        }

        let profile: GmailProfile = response.json().await?;
        // The profile endpoint carries no name; the "Send mail as" setting
        // holds the one Gmail itself puts in the From header.
        let name = self.get_send_as_display_name(&profile.email_address).await?;
        Ok((profile.email_address, name))
    }

    /// Display name Gmail uses when sending from `email` (readable with the
    /// `gmail.modify` scope the app already holds). Empty when none is set.
    async fn get_send_as_display_name(&self, email: &str) -> Result<String> {
        Ok(pick_send_as_display_name(&self.list_send_as().await?, email))
    }

    /// Gmail's own signature for `email`, from the same "Send mail as" list.
    async fn get_send_as_signature(&self, email: &str) -> Result<Option<String>> {
        Ok(pick_send_as_signature(&self.list_send_as().await?, email))
    }

    /// The account's "Send mail as" addresses (`users.settings.sendAs.list`).
    async fn list_send_as(&self) -> Result<Vec<GmailSendAs>> {
        let url = format!("{}/users/me/settings/sendAs", self.base_url);
        let response = self.send_get_with_retry(&url, "list send-as addresses").await?;

        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!(
                "Failed to list send-as addresses: {}",
                error_text
            )));
        }

        let list: GmailSendAsList = response.json().await?;
        Ok(list.send_as)
    }

    /// The mailbox's current history id (`users.getProfile`), where following
    /// the change log starts.
    async fn get_history_id(&self) -> Result<String> {
        let url = format!("{}/users/me/profile", self.base_url);
        let response = self.send_get_with_retry(&url, "get profile (history id)").await?;
        let profile: GmailProfile = response.json().await?;
        profile
            .history_id
            .ok_or_else(|| AppError::SyncError("Gmail's profile carries no history id".to_string()))
    }

    /// One page of `users.history.list` after `start_history_id`.
    ///
    /// Only label changes and permanent deletions are asked for: new messages
    /// are the fetch passes' business. Gmail answers 404 when it no longer
    /// keeps the log back to `start_history_id` (it promises about a week),
    /// which is reported as [`HistoryListing::CursorExpired`].
    async fn list_history(&self, start_history_id: &str, page_token: Option<&str>) -> Result<HistoryListing> {
        let mut url = format!(
            "{}/users/me/history?startHistoryId={}&maxResults={}\
             &historyTypes=labelAdded&historyTypes=labelRemoved&historyTypes=messageDeleted",
            self.base_url,
            urlencoding::encode(start_history_id),
            GMAIL_HISTORY_PAGE_SIZE
        );
        if let Some(token) = page_token {
            url.push_str(&format!("&pageToken={}", urlencoding::encode(token)));
        }
        match self.send_get_with_retry(&url, "list mailbox history").await {
            Ok(response) => {
                let list: GmailHistoryList = response.json().await?;
                Ok(HistoryListing::Page(history_page_from(list, start_history_id)))
            }
            Err(AppError::NotFound(_)) => Ok(HistoryListing::CursorExpired),
            Err(e) => Err(e),
        }
    }

    /// The current labels of `message_ids`, read in batches of
    /// `format=minimal` gets.
    /// A 404 sub-response means the message was deleted for good; any other
    /// failed or unanswered sub-request leaves its id out of the map ("not
    /// checked").
    async fn fetch_message_labels(&self, message_ids: &[String]) -> Result<HashMap<String, RemoteLabels>> {
        const BOUNDARY: &str = "batch_emailops_labels";
        let mut labels = HashMap::new();
        for chunk in message_ids.chunks(GMAIL_LABEL_BATCH_SIZE) {
            let ids: Vec<&str> = chunk.iter().map(String::as_str).collect();
            let parts = self
                .send_batch_and_parse(&ids, "minimal", BOUNDARY, "batch read message labels")
                .await?;
            for (id, part) in chunk.iter().zip(slot_batch_parts(parts, chunk.len())) {
                match part {
                    Some(Ok(json)) => {
                        let message: GmailMessageLabels = serde_json::from_str(&json)
                            .map_err(|e| AppError::SyncError(format!("Failed to parse batch message labels: {e}")))?;
                        labels.insert(id.clone(), RemoteLabels::Present(message.label_ids));
                    }
                    Some(Err(404)) => {
                        labels.insert(id.clone(), RemoteLabels::Missing);
                    }
                    Some(Err(_)) | None => {}
                }
            }
        }
        Ok(labels)
    }

    /// Returns Gmail's `messagesTotal` from the profile endpoint — the number
    /// of messages in the entire mailbox (all labels, including Spam/Trash).
    /// Used by the dashboard to show "synced X / Y on server".
    pub async fn get_messages_total(&self) -> Result<Option<i64>> {
        let url = format!("{}/users/me/profile", self.base_url);
        let response = self.send_get_with_retry(&url, "get profile (messages total)").await?;

        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to get profile: {}", error_text)));
        }

        let profile: GmailProfile = response.json().await?;
        Ok(profile.messages_total)
    }

    pub async fn list_messages(
        &self,
        max_results: u32,
        page_token: Option<&str>,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
        label_filter: Option<&str>,
    ) -> Result<(Vec<GmailMessageRef>, Option<String>)> {
        self.list_messages_scoped(
            max_results,
            page_token,
            after_timestamp,
            before_timestamp,
            label_filter,
            /* include_spam_trash */ false,
            /* include_all_mail */ false,
        )
        .await
    }

    /// Lower-level variant that lets the caller decide whether to keep Gmail's
    /// default `-in:spam -in:trash` exclusion (Inbox sync) or drop it (Spam /
    /// Trash mailbox sync). `include_all_mail=true` adds the `in:anywhere`
    /// operator, which Gmail requires to include spam & trash in results.
    async fn list_messages_scoped(
        &self,
        max_results: u32,
        page_token: Option<&str>,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
        label_filter: Option<&str>,
        include_spam_trash: bool,
        include_all_mail: bool,
    ) -> Result<(Vec<GmailMessageRef>, Option<String>)> {
        let mut url = format!("{}/users/me/messages?maxResults={}", self.base_url, max_results);
        if include_all_mail {
            // Required for `in:trash` / `in:spam` to return results.
            url.push_str("&includeSpamTrash=true");
        }

        if let Some(token) = page_token {
            url.push_str(&format!("&pageToken={}", urlencoding::encode(token)));
        }

        let mut query_parts = Vec::new();
        // Gmail search treats `after:0` (and other non-positive epoch values) as
        // invalid and silently returns zero messages — it does NOT mean
        // "everything since 1970". The caller passes Some(0) as a sentinel for
        // "unbounded / All mail" on the first sync of a new account, so skip
        // the operator entirely in that case and let the rest of the query
        // (label filter, spam/trash exclusion) define the result set.
        if let Some(ts) = after_timestamp.filter(|t| *t > 0) {
            query_parts.push(format!("after:{}", ts));
        }
        if let Some(ts) = before_timestamp.filter(|t| *t > 0) {
            query_parts.push(format!("before:{}", ts));
        }
        if let Some(filter) = label_filter {
            query_parts.push(filter.to_string());
        }
        if !include_spam_trash {
            query_parts.push("-in:spam -in:trash".to_string());
        }
        if !query_parts.is_empty() {
            url.push_str(&format!("&q={}", urlencoding::encode(&query_parts.join(" "))));
        }

        let response = self.send_get_with_retry(&url, "list messages").await?;

        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to list messages: {}", error_text)));
        }

        let list: GmailMessageList = response.json().await?;
        Ok((list.messages.unwrap_or_default(), list.next_page_token))
    }

    pub async fn get_message(&self, message_id: &str) -> Result<(Email, EmailCategory, Vec<AttachmentInfo>)> {
        let url = format!("{}/users/me/messages/{}?format=full", self.base_url, message_id);

        let response = self.send_get_with_retry(&url, "get message").await?;

        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to get message: {}", error_text)));
        }

        let msg: GmailMessage = response.json().await?;
        self.parse_message(msg).await
    }

    pub async fn send_reply(
        &self,
        from_email: &str,
        from_name: Option<&str>,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        target: &crate::sync::provider::ReplyTarget<'_>,
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        let normalized_subject = reply_subject(subject);
        let message = crate::sync::mime_builder::build_lettre_message(&crate::sync::mime_builder::SendMimeParams {
            from_email,
            from_name,
            to_emails,
            cc_emails,
            bcc_emails,
            keep_bcc: true,
            subject: &normalized_subject,
            in_reply_to: target.message_id.filter(|v| !v.trim().is_empty()),
            references: target.references.filter(|v| !v.trim().is_empty()),
            body,
            attachments,
        })?;
        let message_id_header = crate::sync::mime_builder::extract_message_id(&message);
        let raw = base64_url_encode(&message.formatted());
        // An empty thread id means the parent lives in another mailbox (a reply
        // sent from a different account): Gmail 404s on a foreign `threadId`,
        // and threads the message from its RFC headers when it is absent.
        let payload = if target.thread_id.is_empty() {
            serde_json::json!({ "raw": raw })
        } else {
            serde_json::json!({ "threadId": target.thread_id, "raw": raw })
        };
        let url = format!("{}/users/me/messages/send", self.base_url);

        let response = self.send_post_json_no_resend(&url, &payload, "send reply").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to send reply: {}", error_text)));
        }

        Ok(sent_meta_from_response(response.json().await.ok(), message_id_header))
    }

    pub async fn send_new_email(
        &self,
        from_email: &str,
        from_name: Option<&str>,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        let message = crate::sync::mime_builder::build_lettre_message(&crate::sync::mime_builder::SendMimeParams {
            from_email,
            from_name,
            to_emails,
            cc_emails,
            bcc_emails,
            keep_bcc: true,
            subject,
            in_reply_to: None,
            references: None,
            body,
            attachments,
        })?;
        let message_id_header = crate::sync::mime_builder::extract_message_id(&message);
        let raw = base64_url_encode(&message.formatted());
        let payload = serde_json::json!({ "raw": raw });
        let url = format!("{}/users/me/messages/send", self.base_url);

        let response = self.send_post_json_no_resend(&url, &payload, "send new email").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to send email: {}", error_text)));
        }

        Ok(sent_meta_from_response(response.json().await.ok(), message_id_header))
    }

    /// Send an already-built MIME message as is (`raw`). Never resent after the
    /// request left: a repeat could deliver it twice.
    pub async fn send_raw_mime(&self, mime: &[u8]) -> Result<()> {
        let payload = serde_json::json!({ "raw": base64_url_encode(mime) });
        let url = format!("{}/users/me/messages/send", self.base_url);
        let response = self.send_post_json_no_resend(&url, &payload, "send raw mime").await?;
        if !response.status().is_success() {
            let status = response.status();
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!(
                "Failed to send email ({status}): {error_text}"
            )));
        }
        Ok(())
    }

    /// Build the base64url-encoded MIME + `{message:{raw}}` payload shared by
    /// draft create and update.
    /// A reply draft carries the same threading a sent reply does —
    /// `In-Reply-To`, `References` and Gmail's `threadId` — so Gmail files it
    /// in its thread and a later pull can tell which email it answers.
    #[allow(clippy::too_many_arguments)]
    fn draft_payload(
        &self,
        from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
        reply: Option<&crate::sync::provider::ReplyTarget<'_>>,
    ) -> Result<serde_json::Value> {
        let in_reply_to = reply.and_then(|r| r.message_id).filter(|v| !v.trim().is_empty());
        let references = reply.and_then(|r| r.references).filter(|v| !v.trim().is_empty());
        let mime = crate::sync::mime_builder::build_draft_mime(&crate::sync::mime_builder::SendMimeParams {
            from_email,
            from_name: None,
            to_emails: &gmail_draft_recipients(to_emails),
            cc_emails: &gmail_draft_recipients(cc_emails),
            bcc_emails: &gmail_draft_recipients(bcc_emails),
            keep_bcc: true,
            subject,
            in_reply_to,
            references,
            body,
            attachments,
        })?;
        let raw = base64_url_encode(mime.as_bytes());
        Ok(match reply {
            // An empty thread id: the parent lives in another mailbox.
            Some(target) if !target.thread_id.is_empty() => {
                serde_json::json!({ "message": { "raw": raw, "threadId": target.thread_id } })
            }
            _ => serde_json::json!({ "message": { "raw": raw } }),
        })
    }

    async fn create_draft(
        &self,
        from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
        reply: Option<&crate::sync::provider::ReplyTarget<'_>>,
    ) -> Result<String> {
        let payload = self.draft_payload(
            from_email,
            to_emails,
            cc_emails,
            bcc_emails,
            subject,
            body,
            attachments,
            reply,
        )?;
        let url = format!("{}/users/me/drafts", self.base_url);
        let response = self.send_post_json_no_resend(&url, &payload, "create draft").await?;
        let draft: GmailDraftId = response.json().await?;
        Ok(draft.id)
    }

    async fn update_draft(
        &self,
        provider_draft_id: &str,
        from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
        reply: Option<&crate::sync::provider::ReplyTarget<'_>>,
    ) -> Result<String> {
        let payload = self.draft_payload(
            from_email,
            to_emails,
            cc_emails,
            bcc_emails,
            subject,
            body,
            attachments,
            reply,
        )?;
        let url = format!("{}/users/me/drafts/{}", self.base_url, provider_draft_id);
        let response = self
            .send_request_with_retry("update draft", |client, token| {
                client.put(&url).bearer_auth(token).json(&payload)
            })
            .await?;
        let draft: GmailDraftId = response.json().await?;
        Ok(draft.id)
    }

    async fn delete_draft(&self, provider_draft_id: &str) -> Result<()> {
        let url = format!("{}/users/me/drafts/{}", self.base_url, provider_draft_id);
        self.send_request_with_retry("delete draft", |client, token| client.delete(&url).bearer_auth(token))
            .await?;
        Ok(())
    }

    /// Push a message's read/unread state by adding or removing Gmail's
    /// `UNREAD` label (`users.messages.modify`, `gmail.modify` scope).
    async fn set_read_state(&self, message_id: &str, read: bool) -> Result<()> {
        let payload = if read {
            serde_json::json!({ "removeLabelIds": ["UNREAD"] })
        } else {
            serde_json::json!({ "addLabelIds": ["UNREAD"] })
        };
        let url = format!("{}/users/me/messages/{}/modify", self.base_url, message_id);
        self.send_post_json_with_retry(&url, &payload, "set read state").await?;
        Ok(())
    }

    /// Add or remove one label (`users.messages.modify`, `gmail.modify`
    /// scope). Answers the message's thread id.
    /// Add and remove labels in one `messages.modify` call. Returns the
    /// thread id Gmail reports.
    async fn modify_labels(&self, message_id: &str, add: &[&str], remove: &[&str], operation: &str) -> Result<String> {
        let payload = serde_json::json!({ "addLabelIds": add, "removeLabelIds": remove });
        let url = format!("{}/users/me/messages/{}/modify", self.base_url, message_id);
        let response = self.send_post_json_with_retry(&url, &payload, operation).await?;
        let modified: GmailModifiedMessage = response.json().await?;
        Ok(modified.thread_id.unwrap_or_default())
    }

    async fn modify_label(&self, message_id: &str, label: &str, add: bool, operation: &str) -> Result<String> {
        let payload = if add {
            serde_json::json!({ "addLabelIds": [label] })
        } else {
            serde_json::json!({ "removeLabelIds": [label] })
        };
        let url = format!("{}/users/me/messages/{}/modify", self.base_url, message_id);
        let response = self.send_post_json_with_retry(&url, &payload, operation).await?;
        let modified: GmailModifiedMessage = response.json().await?;
        Ok(modified.thread_id.unwrap_or_default())
    }

    /// Move a message to Gmail's Trash (`users.messages.trash`,
    /// `gmail.modify` scope). Deliberately not `messages.delete`, which is
    /// permanent and unrecoverable — the app's delete action is the reversible
    /// one, so the message stays in the user's Trash for 30 days.
    async fn trash_message(&self, message_id: &str) -> Result<()> {
        let url = format!("{}/users/me/messages/{}/trash", self.base_url, message_id);
        self.send_post_json_with_retry(&url, &serde_json::json!({}), "trash message")
            .await?;
        Ok(())
    }

    async fn list_drafts(
        &self,
        known_change_tokens: &std::collections::HashMap<String, String>,
    ) -> Result<crate::sync::draft_plan::ProviderDraftPull> {
        // Enumerate the whole Drafts folder. This must be exhaustive: the ids
        // become the keep-list for `prune_provider_drafts`, so stopping at page
        // one would delete every draft past the first 100 on each sync.
        let mut listed = Vec::new();
        let mut page_token: Option<String> = None;
        for page in 0..crate::sync::draft_plan::MAX_DRAFT_PAGES {
            let mut url = format!("{}/users/me/drafts?maxResults=100", self.base_url);
            if let Some(token) = &page_token {
                url.push_str(&format!("&pageToken={}", urlencoding::encode(token)));
            }
            let response = self.send_get_with_retry(&url, "list drafts").await?;
            let list: GmailDraftList = response.json().await?;
            listed.extend(list.drafts.unwrap_or_default().into_iter().map(|entry| {
                crate::sync::draft_plan::ListedDraft {
                    provider_draft_id: entry.id,
                    change_token: entry.message.map(|m| m.id),
                }
            }));
            match list.next_page_token {
                Some(token) if !token.is_empty() => page_token = Some(token),
                _ => break,
            }
            // Bail rather than truncate: a partial list would make the prune
            // pass delete every draft it never got to see.
            if page + 1 == crate::sync::draft_plan::MAX_DRAFT_PAGES {
                return Err(AppError::SyncError(format!(
                    "Gmail drafts listing returned too many pages (over {}); refusing a partial list.",
                    crate::sync::draft_plan::MAX_DRAFT_PAGES
                )));
            }
        }

        // Only drafts whose message id moved need the (expensive) full read.
        let plan = crate::sync::draft_plan::plan_draft_fetches(&listed, known_change_tokens);
        let mut changed = Vec::with_capacity(plan.to_fetch.len());
        for draft_id in &plan.to_fetch {
            let full_url = format!("{}/users/me/drafts/{}?format=full", self.base_url, draft_id);
            let full_resp = self.send_get_with_retry(&full_url, "get draft").await?;
            let full: GmailDraft = full_resp.json().await?;
            let Some(msg) = full.message else { continue };
            // Take the token from the content we actually read, not from the
            // listing: if the draft was saved in between, storing the listed id
            // would pin us to content we never fetched.
            let message_id = msg.id.clone();
            // Only a draft or a sent copy carries `Bcc`; the message parse
            // does not keep it.
            let bcc = msg
                .payload
                .headers
                .iter()
                .find(|h| h.name.eq_ignore_ascii_case("Bcc"))
                .map(|h| split_address_list(&h.value))
                .unwrap_or_default();
            let (email, _cat, atts) = self.parse_message(msg).await?;
            // The parsed body is HTML; split it so the composer renders the rich
            // source instead of escaping it as literal text.
            let (body, body_html) = crate::util::html::split_draft_body(&email.body);
            let in_reply_to = crate::sync::mime_builder::answered_message_id(email.references.as_deref());
            changed.push(crate::models::ProviderDraft {
                provider_draft_id: draft_id.clone(),
                to_addresses: email.recipients,
                cc_addresses: email.cc,
                bcc_addresses: bcc,
                subject: email.subject,
                body,
                body_html,
                // Gmail's `internalDate`, already parsed onto the message —
                // for a draft that's when it was last saved.
                updated_at: Some(email.timestamp),
                attachments: atts
                    .into_iter()
                    .map(|att| crate::models::ProviderDraftAttachment {
                        message_id: message_id.clone(),
                        attachment_id: att.attachment_id,
                        filename: att.filename,
                        mime_type: att.mime_type,
                        inline_data: att.inline_data,
                    })
                    .collect(),
                provider_message_id: Some(message_id),
                in_reply_to,
            });
        }
        Ok(crate::sync::draft_plan::ProviderDraftPull {
            changed,
            present_ids: plan.present_ids,
        })
    }

    /// One message that panics on parse is an error for that message only; the
    /// sync skips it and carries on (see `util::panic_guard`).
    async fn parse_message(&self, msg: GmailMessage) -> Result<(Email, EmailCategory, Vec<AttachmentInfo>)> {
        let what = format!("Reading Gmail message {}", msg.id);
        crate::util::panic_guard::run_isolated(&what, self.parse_message_unguarded(msg)).await
    }

    async fn parse_message_unguarded(&self, msg: GmailMessage) -> Result<(Email, EmailCategory, Vec<AttachmentInfo>)> {
        let headers = &msg.payload.headers;

        // Preserve message order: `capture` depends on it for both the topmost
        // Authentication-Results and the bottom-most Received.
        let header_pairs: Vec<(String, String)> = headers.iter().map(|h| (h.name.clone(), h.value.clone())).collect();

        let subject = headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("Subject"))
            .map(|h| h.value.clone())
            .unwrap_or_default();

        let message_id = headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("Message-ID"))
            .map(|h| h.value.clone());

        // Kept so a reply can continue this message's chain (RFC 5322 §3.6.4)
        // instead of declaring itself a new thread root.
        let references = headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("References"))
            .map(|h| h.value.clone());

        let from = headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("From"))
            .map(|h| h.value.clone())
            .unwrap_or_default();

        let to = headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("To"))
            .map(|h| h.value.clone())
            .unwrap_or_default();

        // Parse sender name and email
        let (sender_name, sender_email) = parse_email_address(&from);

        // Parse recipients (To and Cc)
        let recipients = split_address_list(&to);

        let cc_header = headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("Cc"))
            .map(|h| h.value.clone())
            .unwrap_or_default();
        let cc = split_address_list(&cc_header);

        // Get body content
        let body = self.extract_body(&msg.id, &msg.payload).await?;

        // Collect file attachment metadata
        let attachment_infos = Self::collect_attachment_infos(&msg.payload);

        // Get labels and determine category
        let labels = msg.label_ids.clone().unwrap_or_default();
        let category = EmailCategory::from_labels(&labels);

        // Check if read
        let is_read = !labels.contains(&"UNREAD".to_string());

        // The main inbox sync pass fetches `in:sent` so threads show the user's
        // replies, but those rows were getting `mailbox = "inbox"` and leaking
        // into the standalone inbox view. Use Gmail's authoritative labels.
        let mailbox = mailbox_from_labels(&labels);

        // Parse timestamp. Gmail reports `internalDate` "0" for the occasional
        // message with no usable received time — zero is not a date, and
        // storing it puts the message at the epoch, where it sorts below
        // everything forever and drags the extra-mailbox backfill cursor to
        // 1970 (see `get_min_timestamp_for_ids`). Treated like a parse failure:
        // stamped on arrival, which is the closest thing to the truth we have.
        let timestamp = match msg.internal_date.parse::<i64>() {
            Ok(millis) if millis > 0 => millis,
            _ => chrono::Utc::now().timestamp_millis(),
        };

        let email = Email {
            id: msg.id,
            account_id: String::new(), // Will be set by caller
            thread_id: msg.thread_id,
            message_id,
            references,
            subject,
            sender: sender_name,
            sender_email,
            recipients,
            cc,
            body,
            // Gmail sends the snippet HTML-escaped (`I&#39;m`).
            snippet: crate::util::html::decode_html_entities(&msg.snippet),
            timestamp: timestamp / 1000, // Convert from millis to seconds
            is_read,
            triage_status: None,
            category: category.as_str().to_string(),
            // Derived from Gmail labels above. The extra-mailbox sync passes
            // (e.g. sync_extra_mailboxes for Sent / Trash) still override this
            // explicitly when they intentionally route a row into a folder.
            mailbox: mailbox.to_string(),
            // Independent of `mailbox`: a message the user sent to themselves
            // carries INBOX *and* SENT, and `mailbox` records 'inbox' to keep
            // the thread in the inbox view. Only this flag can tell the Sent
            // view about it — the sender is no help when the message went out
            // through a send-as alias.
            is_sent: labels.iter().any(|l| l == "SENT"),
            is_starred: labels.iter().any(|l| l == "STARRED"),
            size_bytes: msg.size_estimate,
            has_attachments: None,
            // `?format=full` already returns the complete header list; before
            // this we read five of them and discarded the rest. No extra
            // network cost.
            headers: Some(crate::sync::header_capture::capture(&header_pairs)),
        };

        Ok((email, category, attachment_infos))
    }

    /// Collect metadata about file attachments (not inline body parts) in this message.
    fn collect_attachment_infos(payload: &GmailPayload) -> Vec<AttachmentInfo> {
        let mut infos = Vec::new();
        if let Some(ref parts) = payload.parts {
            Self::collect_attachment_infos_recursive(parts, &mut infos);
        }
        infos
    }

    fn collect_attachment_infos_recursive(parts: &[GmailPart], infos: &mut Vec<AttachmentInfo>) {
        for part in parts {
            let is_multipart = part.mime_type.starts_with("multipart/");
            let is_body_type = matches!(part.mime_type.as_str(), "text/html" | "text/plain");

            if !is_multipart {
                // Detect attachment via two signals:
                // 1. Gmail's `filename` field (primary — most reliable)
                let api_filename = part.filename.as_ref().filter(|f| !f.is_empty());

                // 2. Content-Disposition header with filename (fallback)
                let header_filename = if api_filename.is_none() {
                    part.headers.as_ref().and_then(|headers| {
                        headers.iter().find_map(|h| {
                            if h.name.eq_ignore_ascii_case("Content-Disposition") {
                                extract_filename_from_disposition(&h.value)
                            } else if h.name.eq_ignore_ascii_case("Content-Type") {
                                extract_name_from_content_type(&h.value)
                            } else {
                                None
                            }
                        })
                    })
                } else {
                    None
                };

                let filename = api_filename.cloned().or(header_filename);

                // For parts without any filename: only treat as attachment if
                // they have an attachment_id and aren't body content types
                let is_attachment = match &filename {
                    Some(_) => true,
                    None => !is_body_type && part.body.as_ref().is_some_and(|b| b.attachment_id.is_some()),
                };

                if is_attachment {
                    if let Some(ref body) = part.body {
                        let has_content = body.attachment_id.is_some() || body.data.is_some();
                        if has_content {
                            // Inline images frequently arrive with no filename.
                            // Without disambiguation every one of them falls
                            // back to `attachment.png` and the unique index
                            // `(email_id, filename)` collapses the 2nd, 3rd…
                            // into the 1st row. When a Content-Id is present
                            // we suffix the fallback filename with it so each
                            // inline image stores its own row.
                            let content_id = part.headers.as_ref().and_then(|headers| {
                                headers
                                    .iter()
                                    .find(|h| h.name.eq_ignore_ascii_case("Content-Id"))
                                    .map(|h| h.value.trim_matches(|c| c == '<' || c == '>').to_string())
                                    .filter(|s| !s.is_empty())
                            });

                            let resolved_filename = filename.unwrap_or_else(|| {
                                let ext = mime_to_extension(&part.mime_type);
                                match &content_id {
                                    Some(cid) => format!("attachment-{}.{}", sanitize_filename_fragment(cid), ext),
                                    None => format!("attachment.{}", ext),
                                }
                            });

                            infos.push(AttachmentInfo {
                                attachment_id: body.attachment_id.clone().unwrap_or_default(),
                                filename: resolved_filename,
                                mime_type: part.mime_type.clone(),
                                size: body.size,
                                inline_data: if body.attachment_id.is_none() {
                                    body.data.clone()
                                } else {
                                    None
                                },
                            });
                        }
                    }
                }
            }

            // Recurse into nested parts
            if let Some(ref nested) = part.parts {
                Self::collect_attachment_infos_recursive(nested, infos);
            }
        }
    }

    /// Fetch attachment binary data from Gmail API.
    pub async fn fetch_attachment_bytes(&self, message_id: &str, attachment_id: &str) -> Result<Vec<u8>> {
        let response = self.request_attachment(message_id, attachment_id).await?;
        let att: AttachmentResponse = response.json().await?;
        decode_base64_url_bytes(&att.data)
    }

    /// An attachment of at most `max_base64` characters as Gmail sends it;
    /// `None` when it is larger.
    async fn fetch_inline_image(
        &self,
        message_id: &str,
        attachment_id: &str,
        max_base64: usize,
    ) -> Result<Option<Vec<u8>>> {
        /// Room for the JSON around the data.
        const ENVELOPE_BYTES: usize = 4096;

        let response = self.request_attachment(message_id, attachment_id).await?;
        let Some(json) = crate::sync::http_client::read_body_up_to(response, max_base64 + ENVELOPE_BYTES).await? else {
            return Ok(None);
        };
        let att: AttachmentResponse = serde_json::from_slice(&json)?;
        decode_base64_url_bytes(&att.data).map(Some)
    }

    async fn request_attachment(&self, message_id: &str, attachment_id: &str) -> Result<Response> {
        let url = format!(
            "{}/users/me/messages/{}/attachments/{}",
            self.base_url, message_id, attachment_id
        );
        let response = self.send_get_with_retry(&url, "get attachment bytes").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to get attachment: {}", error_text)));
        }
        Ok(response)
    }

    /// `Err` when a part of the body could not be fetched: a stored message is
    /// never downloaded again, so storing it incomplete would be for good. A
    /// part Gmail no longer has cannot be waited for, and is left out.
    async fn extract_body(&self, message_id: &str, payload: &GmailPayload) -> Result<String> {
        // Try to get HTML body first, fall back to plain text (inline data)
        // A proper (unnamed, inline) body part always wins; only when none
        // exists does a named text part count, since some mailers put a
        // filename on the only body they send.
        let mut html = if let Some(body) = self.find_body_part(payload, "text/html") {
            body
        } else if let Some(body) = self.find_body_part(payload, "text/plain") {
            plain_text_to_html(&body)
        } else if let Some(body) = Self::find_body_part_in(payload, "text/html", true) {
            body
        } else if let Some(body) = Self::find_body_part_in(payload, "text/plain", true) {
            plain_text_to_html(&body)
        } else if let Some(ref body) = payload.body {
            if let Some(ref data) = body.data {
                base64_url_decode(data).unwrap_or_default()
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        // If no inline data, try fetching body via attachment ID
        if html.is_empty() {
            let html_att = Self::find_body_attachment_id(payload, "text/html")
                .or_else(|| Self::find_body_attachment_id_in(payload, "text/html", true));
            let plain_att = || {
                Self::find_body_attachment_id(payload, "text/plain")
                    .or_else(|| Self::find_body_attachment_id_in(payload, "text/plain", true))
            };
            if let Some(att_id) = html_att {
                match self.fetch_attachment(message_id, &att_id).await {
                    Ok(data) => html = data,
                    Err(e @ AppError::NotFound(_)) => crate::services::logger::log(
                        "error",
                        "sync",
                        format!("Gmail: the HTML body of {message_id} is gone: {e}"),
                    ),
                    Err(e) => return Err(e),
                }
            } else if let Some(att_id) = plain_att() {
                match self.fetch_attachment(message_id, &att_id).await {
                    Ok(data) => html = plain_text_to_html(&data),
                    Err(e @ AppError::NotFound(_)) => crate::services::logger::log(
                        "error",
                        "sync",
                        format!("Gmail: the text body of {message_id} is gone: {e}"),
                    ),
                    Err(e) => return Err(e),
                }
            }
        }

        // Replace cid: references with inline data URIs. Gmail returns inline
        // images one of two ways: small parts arrive with `body.data` populated
        // (URL-safe base64), large parts arrive with only `body.attachmentId`
        // and require a separate fetch via `/attachments/{id}`. Earlier the
        // attachment-id branch was silently dropped — rendered emails showed
        // broken `image.png` placeholders for every cid: reference.
        if crate::util::html::has_cid_url(&html) {
            let refs = collect_inline_image_refs(payload);
            for r in refs {
                if !crate::util::html::references_content_id(&html, &r.content_id) {
                    continue;
                }
                let room = crate::util::html::MAX_INLINED_BODY_BYTES.saturating_sub(html.len());
                let std_b64 = match r.inline_data {
                    Some(data) => {
                        // URL-safe → standard alphabet; data URIs use standard.
                        data.replace('-', "+").replace('_', "/")
                    }
                    None => match r.attachment_id {
                        Some(att_id) => match self.fetch_inline_image(message_id, &att_id, room).await {
                            Ok(None) => {
                                crate::services::logger::log(
                                    "debug",
                                    "sync",
                                    format!("Gmail: an inline image of {message_id} does not fit in its body"),
                                );
                                continue;
                            }
                            Ok(Some(bytes)) => {
                                use base64::{engine::general_purpose::STANDARD, Engine};
                                STANDARD.encode(&bytes)
                            }
                            Err(AppError::NotFound(_)) => continue,
                            Err(e) => return Err(e),
                        },
                        None => continue,
                    },
                };
                let data_uri = crate::util::html::image_data_uri(&r.mime_type, &std_b64);
                html = crate::util::html::replace_cid_reference(&html, &r.content_id, &data_uri);
            }
        }

        Ok(html)
    }
}

#[derive(Deserialize)]
struct AttachmentResponse {
    data: String,
}

/// A reference to an inline image referenced by a `cid:` URL in the HTML body.
///
/// Gmail returns inline images two ways: small parts ship the base64 payload
/// inline (`inline_data`), large parts ship only an `attachment_id` that the
/// caller must fetch via `/users/me/messages/{id}/attachments/{id}`.
#[derive(Debug, Clone, PartialEq)]
struct InlineImageRef {
    content_id: String,
    mime_type: String,
    inline_data: Option<String>,
    attachment_id: Option<String>,
}

/// Walk a Gmail payload and collect every part that has a `Content-Id` header
/// and may be an image: some mailers send theirs as `application/octet-stream`.
/// Pure — no I/O — so it can be unit-tested without a network or a
/// `GmailClient`.
fn collect_inline_image_refs(payload: &GmailPayload) -> Vec<InlineImageRef> {
    let mut out = Vec::new();
    if let Some(ref parts) = payload.parts {
        collect_inline_image_refs_recursive(parts, &mut out);
    }
    out
}

fn collect_inline_image_refs_recursive(parts: &[GmailPart], out: &mut Vec<InlineImageRef>) {
    for part in parts {
        let mime_type = part.mime_type.to_ascii_lowercase();
        if mime_type.starts_with("image/") || mime_type == "application/octet-stream" {
            let content_id = part.headers.as_ref().and_then(|headers| {
                headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("Content-Id"))
                    .map(|h| crate::util::html::trim_content_id(&h.value).to_string())
                    .filter(|s| !s.is_empty())
            });

            if let (Some(cid), Some(ref body)) = (content_id, &part.body) {
                if body.data.is_some() || body.attachment_id.is_some() {
                    out.push(InlineImageRef {
                        content_id: cid,
                        mime_type: mime_type.clone(),
                        inline_data: body.data.clone(),
                        attachment_id: body.attachment_id.clone(),
                    });
                }
            }
        }

        if let Some(ref nested) = part.parts {
            collect_inline_image_refs_recursive(nested, out);
        }
    }
}

/// Whether a part (or anything under it) may hold the message's own body.
/// A named or attachment-disposed part is a file the sender attached, and a
/// `message/rfc822` part is a forwarded message with a body of its own —
/// picking the first `text/html` at any depth used to render those instead.
/// `allow_named` is the fallback pass for messages whose only body carries a
/// filename; attachment-disposed and forwarded parts stay excluded.
fn is_body_candidate(part: &GmailPart, allow_named: bool) -> bool {
    if part.mime_type.eq_ignore_ascii_case("message/rfc822") {
        return false;
    }
    if !allow_named && part.filename.as_deref().is_some_and(|f| !f.trim().is_empty()) {
        return false;
    }
    let disposed_as_attachment = part.headers.as_ref().is_some_and(|headers| {
        headers.iter().any(|h| {
            h.name.eq_ignore_ascii_case("Content-Disposition")
                && h.value.trim_start().to_ascii_lowercase().starts_with("attachment")
        })
    });
    !disposed_as_attachment
}

impl GmailClient {
    fn find_body_part(&self, payload: &GmailPayload, mime_type: &str) -> Option<String> {
        Self::find_body_part_in(payload, mime_type, false)
    }

    fn find_body_part_in(payload: &GmailPayload, mime_type: &str, allow_named: bool) -> Option<String> {
        let mut log = Vec::new();

        // Check direct body
        if payload.mime_type.as_deref() == Some(mime_type) {
            if let Some(ref body) = payload.body {
                if let Some(ref data) = body.data {
                    if let Ok(decoded) = base64_url_decode(data) {
                        return Some(decoded);
                    }
                }
            }
        }

        // Recurse into parts at arbitrary depth
        if let Some(ref parts) = payload.parts {
            for part in parts {
                if let Some(decoded) = Self::find_body_part_recursive(part, mime_type, allow_named, &mut log) {
                    return Some(decoded);
                }
            }
        }

        None
    }

    fn find_body_part_recursive(
        part: &GmailPart,
        mime_type: &str,
        allow_named: bool,
        log: &mut Vec<String>,
    ) -> Option<String> {
        if !is_body_candidate(part, allow_named) {
            return None;
        }
        if part.mime_type == mime_type {
            match &part.body {
                Some(body) => match (&body.data, &body.attachment_id) {
                    (Some(data), _) => match base64_url_decode(data) {
                        Ok(decoded) => return Some(decoded),
                        Err(e) => log.push(format!(
                            "{} decode error: {}, data_len={}, first_bytes={:?}",
                            mime_type,
                            e,
                            data.len(),
                            &data[..data.len().min(40)]
                        )),
                    },
                    (None, Some(att_id)) => {
                        log.push(format!("{} matched but data=None, attachmentId={}", mime_type, att_id));
                    }
                    (None, None) => {
                        log.push(format!(
                            "{} matched but no data, no attachmentId (size={})",
                            mime_type, body.size
                        ));
                    }
                },
                None => {
                    log.push(format!("{} matched but body is None", mime_type));
                }
            }
        }

        if let Some(ref nested) = part.parts {
            for nested_part in nested {
                if let Some(decoded) = Self::find_body_part_recursive(nested_part, mime_type, allow_named, log) {
                    return Some(decoded);
                }
            }
        }

        None
    }

    fn find_body_attachment_id(payload: &GmailPayload, mime_type: &str) -> Option<String> {
        Self::find_body_attachment_id_in(payload, mime_type, false)
    }

    fn find_body_attachment_id_in(payload: &GmailPayload, mime_type: &str, allow_named: bool) -> Option<String> {
        if let Some(ref parts) = payload.parts {
            for part in parts {
                if let Some(id) = Self::find_attachment_id_recursive(part, mime_type, allow_named) {
                    return Some(id);
                }
            }
        }
        None
    }

    fn find_attachment_id_recursive(part: &GmailPart, mime_type: &str, allow_named: bool) -> Option<String> {
        if !is_body_candidate(part, allow_named) {
            return None;
        }
        if part.mime_type == mime_type {
            if let Some(ref body) = part.body {
                if let Some(ref att_id) = body.attachment_id {
                    return Some(att_id.clone());
                }
            }
        }
        if let Some(ref nested) = part.parts {
            for nested_part in nested {
                if let Some(id) = Self::find_attachment_id_recursive(nested_part, mime_type, allow_named) {
                    return Some(id);
                }
            }
        }
        None
    }

    async fn fetch_attachment(&self, message_id: &str, attachment_id: &str) -> Result<String> {
        let url = format!(
            "{}/users/me/messages/{}/attachments/{}",
            self.base_url, message_id, attachment_id
        );
        let response = self.send_get_with_retry(&url, "get attachment").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to get attachment: {}", error_text)));
        }

        #[derive(Deserialize)]
        struct AttachmentResponse {
            data: String,
        }

        let att: AttachmentResponse = response.json().await?;
        base64_url_decode(&att.data)
    }

    async fn send_get_with_retry(&self, url: &str, operation: &str) -> Result<Response> {
        self.send_request_with_retry(operation, |client, token| client.get(url).bearer_auth(token))
            .await
    }

    async fn send_post_json_with_retry(
        &self,
        url: &str,
        payload: &serde_json::Value,
        operation: &str,
    ) -> Result<Response> {
        self.send_request_with_retry(operation, |client, token| {
            client.post(url).bearer_auth(token).json(payload)
        })
        .await
    }

    /// POST for sends and creates: a 5xx or a dropped connection may have
    /// been carried out, so it is not re-sent (see [`RetryPolicy`]).
    async fn send_post_json_no_resend(
        &self,
        url: &str,
        payload: &serde_json::Value,
        operation: &str,
    ) -> Result<Response> {
        self.send_request_with_policy(operation, RetryPolicy::NoRetryAfterSend, |client, token| {
            client.post(url).bearer_auth(token).json(payload)
        })
        .await
    }

    async fn send_request_with_retry<F>(&self, operation: &str, request_builder: F) -> Result<Response>
    where
        F: Fn(&Client, &str) -> reqwest::RequestBuilder,
    {
        self.send_request_with_policy(operation, RetryPolicy::Idempotent, request_builder)
            .await
    }

    async fn send_request_with_policy<F>(
        &self,
        operation: &str,
        policy: RetryPolicy,
        request_builder: F,
    ) -> Result<Response>
    where
        F: Fn(&Client, &str) -> reqwest::RequestBuilder,
    {
        // A previous 429 told us when the quota window reopens: skip the call
        // entirely instead of burning more quota on requests that cannot succeed.
        if let Some(account_id) = &self.account_id {
            if let Some(until) = rate_limit_gate_until(account_id, crate::services::clock::now_secs()) {
                return Err(AppError::SyncError(format!(
                    "Gmail rate limit in effect — skipping {}; requests for this account are paused until {}",
                    operation,
                    format_gate_until(until)
                )));
            }
        }

        let mut delay_ms = GMAIL_INITIAL_BACKOFF_MS;
        // 401 gets one silent refresh attempt; this flag ensures we don't loop on auth failures.
        let mut auth_retried = false;

        for attempt in 0..=GMAIL_MAX_RETRIES {
            let token = self
                .access_token
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            let response = request_builder(&self.client, &token).send().await;

            match response {
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => {
                    let status = response.status();

                    // Transparently refresh an expired token and retry — no error log emitted.
                    if status == StatusCode::UNAUTHORIZED && !auth_retried {
                        auth_retried = true;
                        match self.refresh_access_token().await {
                            Ok(()) => continue,      // retry immediately with new token
                            Err(e) => return Err(e), // refresh failed → propagate auth error
                        }
                    }

                    let headers = response.headers().clone();
                    let body = response.text().await.unwrap_or_default();
                    // Typed so callers can tell "the resource is gone" from a
                    // failure — the spam reconciliation reads it as "deleted
                    // forever". Same message text as every other failure.
                    if status == StatusCode::NOT_FOUND {
                        return Err(AppError::NotFound(format!(
                            "Failed to {}: {}",
                            operation,
                            format_gmail_error(status, &body)
                        )));
                    }
                    // Gmail refuses the request itself (a thread id it does not
                    // know, a header it rejects): sent again unchanged, it fails
                    // the same way. Typed so callers do not repeat it.
                    if status == StatusCode::BAD_REQUEST {
                        return Err(AppError::InvalidInput(format!(
                            "Failed to {}: {}",
                            operation,
                            format_gmail_error(status, &body)
                        )));
                    }
                    let should_retry =
                        is_retryable_gmail_error(status, &body) && policy.may_retry_status(status.as_u16());

                    if should_retry && attempt < GMAIL_MAX_RETRIES {
                        match plan_rate_limit_wait(&headers, &body, delay_ms, crate::services::clock::now_secs()) {
                            RetryPlan::Wait(wait_ms) => {
                                self.emit_retry_log(operation, attempt + 1, wait_ms, status);
                                sleep(Duration::from_millis(wait_ms)).await;
                                delay_ms = (delay_ms * 2).min(GMAIL_MAX_BACKOFF_MS);
                                continue;
                            }
                            RetryPlan::GateUntil(until_secs) => {
                                if let Some(account_id) = &self.account_id {
                                    set_rate_limit_gate(account_id, until_secs);
                                }
                                self.emit_rate_limit_gate_log(operation, status, until_secs);
                            }
                        }
                    }

                    return Err(AppError::SyncError(format!(
                        "Failed to {}: {}",
                        operation,
                        format_gmail_error(status, &body)
                    )));
                }
                Err(error) => {
                    if is_retryable_transport_error(&error)
                        && policy.may_retry_transport(error.is_connect())
                        && attempt < GMAIL_MAX_RETRIES
                    {
                        self.emit_transport_retry_log(operation, attempt + 1, delay_ms, &error);
                        sleep(Duration::from_millis(delay_ms.min(GMAIL_MAX_BACKOFF_MS))).await;
                        delay_ms = (delay_ms * 2).min(GMAIL_MAX_BACKOFF_MS);
                        continue;
                    }
                    return Err(error.into());
                }
            }
        }

        Err(AppError::SyncError(format!(
            "Failed to {} after retries exhausted",
            operation
        )))
    }

    fn emit_retry_log(&self, operation: &str, attempt: u32, wait_ms: u64, status: StatusCode) {
        let Some(app) = &self.app else { return };
        let account = self.account_id.as_deref().unwrap_or("unknown account");
        let seconds = wait_ms.div_ceil(1000);
        let _ = app.emit(
            "app-log",
            AppLogEvent {
                level: "warn".to_string(),
                source: "sync".to_string(),
                message: format!(
                    "Gmail rate limited {} for {} (HTTP {}). Retrying in {}s (attempt {}/{})...",
                    operation,
                    account,
                    status.as_u16(),
                    seconds,
                    attempt + 1,
                    GMAIL_MAX_RETRIES + 1
                ),
            },
        );
    }

    fn emit_rate_limit_gate_log(&self, operation: &str, status: StatusCode, until_secs: i64) {
        let Some(app) = &self.app else { return };
        let account = self.account_id.as_deref().unwrap_or("unknown account");
        let _ = app.emit(
            "app-log",
            AppLogEvent {
                level: "warn".to_string(),
                source: "sync".to_string(),
                message: format!(
                    "Gmail rate limited {} for {} (HTTP {}). Provider asked to retry after {} — pausing Gmail requests for this account until then.",
                    operation,
                    account,
                    status.as_u16(),
                    format_gate_until(until_secs)
                ),
            },
        );
    }

    fn emit_transport_retry_log(&self, operation: &str, attempt: u32, wait_ms: u64, error: &reqwest::Error) {
        let Some(app) = &self.app else { return };
        let account = self.account_id.as_deref().unwrap_or("unknown account");
        let seconds = wait_ms.div_ceil(1000);
        let _ = app.emit(
            "app-log",
            AppLogEvent {
                level: "warn".to_string(),
                source: "sync".to_string(),
                message: format!(
                    "Transient Gmail error during {} for {}: {}. Retrying in {}s (attempt {}/{})...",
                    operation,
                    account,
                    error,
                    seconds,
                    attempt + 1,
                    GMAIL_MAX_RETRIES + 1
                ),
            },
        );
    }

    /// Build and send a batch HTTP request for the given message IDs, then parse all
    /// sub-responses. Returns `Ok(json)` for 2xx sub-responses or `Err(http_status)` for
    /// non-2xx ones. A transport/auth failure propagates as an outer `Err`.
    async fn send_batch_and_parse(
        &self,
        message_ids: &[&str],
        format: &str,
        boundary: &str,
        operation: &str,
    ) -> Result<Vec<BatchPart>> {
        // Build multipart/mixed request body.
        let mut body = String::new();
        for (i, &id) in message_ids.iter().enumerate() {
            body.push_str(&format!("--{}\r\n", boundary));
            body.push_str("Content-Type: application/http\r\n");
            body.push_str(&format!("Content-ID: <item{}>\r\n", i));
            body.push_str("\r\n");
            body.push_str(&format!(
                "GET /gmail/v1/users/me/messages/{}?format={} HTTP/1.1\r\n\r\n",
                id, format
            ));
        }
        body.push_str(&format!("--{}--\r\n", boundary));

        let content_type = format!("multipart/mixed; boundary=\"{}\"", boundary);
        let body_bytes = body.into_bytes();

        let response = self
            .send_request_with_retry(operation, |client, token| {
                client
                    .post(&self.batch_url)
                    .bearer_auth(token)
                    .header("Content-Type", content_type.clone())
                    .body(body_bytes.clone())
            })
            .await?;

        // Extract the response boundary from Content-Type header.
        let resp_content_type = response
            .headers()
            .get("Content-Type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        let resp_boundary = extract_batch_boundary(&resp_content_type).ok_or_else(|| {
            AppError::SyncError(format!(
                "Batch response missing boundary in Content-Type: {}",
                resp_content_type
            ))
        })?;

        let text = response
            .text()
            .await
            .map_err(|e| AppError::SyncError(format!("Failed to read batch response body: {}", e)))?;

        Ok(parse_batch_parts(&text, &resp_boundary))
    }

    /// Deserialize a JSON string (one batch sub-response body) into a provider result.
    async fn parse_batch_part_json(
        &self,
        json: &str,
    ) -> Result<(Email, provider::EmailCategory, Vec<provider::AttachmentInfo>)> {
        let msg: GmailMessage = serde_json::from_str(json)
            .map_err(|e| AppError::SyncError(format!("Failed to parse batch message JSON: {}", e)))?;
        let (email, category, attachments) = self.parse_message(msg).await?;
        let cat = match category {
            EmailCategory::Primary => provider::EmailCategory::Primary,
            EmailCategory::Social => provider::EmailCategory::Social,
            EmailCategory::Promotions => provider::EmailCategory::Promotions,
            EmailCategory::Updates => provider::EmailCategory::Updates,
            EmailCategory::Forums => provider::EmailCategory::Forums,
        };
        let atts = attachments
            .into_iter()
            .map(|a| provider::AttachmentInfo {
                attachment_id: a.attachment_id,
                filename: a.filename,
                mime_type: a.mime_type,
                size: a.size,
                inline_data: a.inline_data,
            })
            .collect();
        Ok((email, cat, atts))
    }
}

#[async_trait]
impl EmailProvider for GmailClient {
    async fn get_profile(&self) -> Result<(String, String)> {
        self.get_profile().await
    }

    async fn get_signature(&self, email: &str) -> Result<Option<String>> {
        self.get_send_as_signature(email).await
    }

    async fn list_messages(
        &self,
        max_results: u32,
        page_token: Option<&str>,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
        label_filter: Option<&str>,
    ) -> Result<(Vec<MessageRef>, Option<String>)> {
        let (refs, token) = self
            .list_messages(max_results, page_token, after_timestamp, before_timestamp, label_filter)
            .await?;
        let message_refs = refs
            .into_iter()
            .map(|r| MessageRef {
                id: r.id,
                thread_id: r.thread_id,
            })
            .collect();
        Ok((message_refs, token))
    }

    /// `has:attachment` over the whole mailbox, spam and trash included (the
    /// sync stores those too, and the backfill is marked done after this),
    /// ids only.
    async fn list_message_ids_with_attachments(&self) -> Result<Option<Vec<String>>> {
        const MAX_PAGES: usize = 500;
        let mut ids = Vec::new();
        let mut token: Option<String> = None;
        let mut seen_tokens = std::collections::HashSet::new();
        let mut pages = 0usize;
        loop {
            pages += 1;
            if pages > MAX_PAGES {
                return Err(AppError::SyncError(format!(
                    "Gmail attachment listing exceeded pagination limit ({MAX_PAGES} pages)"
                )));
            }
            let (refs, next) = self
                .list_messages_scoped(
                    500,
                    token.as_deref(),
                    None,
                    None,
                    Some("has:attachment"),
                    /* include_spam_trash */ true,
                    /* include_all_mail */ true,
                )
                .await?;
            ids.extend(refs.into_iter().map(|r| r.id));
            match next.filter(|t| !t.is_empty()) {
                Some(t) => {
                    if !seen_tokens.insert(t.clone()) {
                        return Err(AppError::SyncError(
                            "Gmail attachment listing returned a repeated pageToken".to_string(),
                        ));
                    }
                    token = Some(t);
                }
                None => return Ok(Some(ids)),
            }
        }
    }

    /// Map the message's current labels to its mailbox (`format=minimal`, so
    /// no body is transferred). A Gmail id survives every label change, so the
    /// header is not needed and the id comes back unchanged. A 404 means the
    /// message was deleted forever ("Delete forever", "Empty Spam now").
    async fn locate_message(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
    ) -> Result<Option<crate::sync::provider::MessageLocation>> {
        let url = format!("{}/users/me/messages/{}?format=minimal", self.base_url, message_id);
        match self.send_get_with_retry(&url, "read message labels").await {
            Ok(response) => {
                let msg: GmailMessageLabels = response.json().await?;
                Ok(Some(crate::sync::provider::MessageLocation {
                    id: message_id.to_string(),
                    mailbox: mailbox_from_labels(&msg.label_ids).to_string(),
                }))
            }
            Err(AppError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn history_cursor(&self) -> Result<Option<String>> {
        self.get_history_id().await.map(Some)
    }

    async fn list_history(&self, cursor: &str, page_token: Option<&str>) -> Result<HistoryListing> {
        self.list_history(cursor, page_token).await
    }

    async fn fetch_message_labels(&self, message_ids: &[String]) -> Result<HashMap<String, RemoteLabels>> {
        self.fetch_message_labels(message_ids).await
    }

    async fn list_mailbox_messages(
        &self,
        mailbox: provider::ExtraMailbox,
        max_results: u32,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
    ) -> Result<Vec<MessageRef>> {
        // Gmail labels are applied via query operators. Sent lives alongside
        // regular mail; Spam/Trash require includeSpamTrash=true.
        let (label_filter, include_spam_trash, include_all_mail) = match mailbox {
            provider::ExtraMailbox::Sent => ("in:sent", false, false),
            provider::ExtraMailbox::Spam => ("in:spam", true, true),
            provider::ExtraMailbox::Trash => ("in:trash", true, true),
        };

        let mut collected: Vec<MessageRef> = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            if collected.len() as u32 >= max_results {
                break;
            }
            let remaining = max_results - collected.len() as u32;
            let page = remaining.min(100);
            let (refs, next) = self
                .list_messages_scoped(
                    page,
                    page_token.as_deref(),
                    after_timestamp,
                    before_timestamp,
                    Some(label_filter),
                    include_spam_trash,
                    include_all_mail,
                )
                .await?;
            for r in refs {
                collected.push(MessageRef {
                    id: r.id,
                    thread_id: r.thread_id,
                });
                if collected.len() as u32 >= max_results {
                    break;
                }
            }
            match next {
                Some(t) => page_token = Some(t),
                None => break,
            }
        }
        Ok(collected)
    }

    async fn get_message(
        &self,
        message_id: &str,
    ) -> Result<(Email, provider::EmailCategory, Vec<provider::AttachmentInfo>)> {
        let (email, category, attachments) = self.get_message(message_id).await?;
        let cat = match category {
            EmailCategory::Primary => provider::EmailCategory::Primary,
            EmailCategory::Social => provider::EmailCategory::Social,
            EmailCategory::Promotions => provider::EmailCategory::Promotions,
            EmailCategory::Updates => provider::EmailCategory::Updates,
            EmailCategory::Forums => provider::EmailCategory::Forums,
        };
        let atts = attachments
            .into_iter()
            .map(|a| provider::AttachmentInfo {
                attachment_id: a.attachment_id,
                filename: a.filename,
                mime_type: a.mime_type,
                size: a.size,
                inline_data: a.inline_data,
            })
            .collect();
        Ok((email, cat, atts))
    }

    async fn send_reply(
        &self,
        from_email: &str,
        from_name: Option<&str>,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        target: &provider::ReplyTarget<'_>,
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<provider::SentMessageMeta> {
        self.send_reply(
            from_email,
            from_name,
            to_emails,
            cc_emails,
            bcc_emails,
            target,
            subject,
            body,
            attachments,
        )
        .await
    }

    async fn send_new_email(
        &self,
        from_email: &str,
        from_name: Option<&str>,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<provider::SentMessageMeta> {
        self.send_new_email(
            from_email,
            from_name,
            to_emails,
            cc_emails,
            bcc_emails,
            subject,
            body,
            attachments,
        )
        .await
    }

    async fn send_raw_mime(&self, mime: &[u8]) -> Result<()> {
        self.send_raw_mime(mime).await
    }

    async fn fetch_attachment_bytes(&self, message_id: &str, attachment_id: &str) -> Result<Vec<u8>> {
        self.fetch_attachment_bytes(message_id, attachment_id).await
    }

    async fn create_draft(
        &self,
        from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
        reply: Option<&crate::sync::provider::ReplyTarget<'_>>,
    ) -> Result<String> {
        self.create_draft(
            from_email,
            to_emails,
            cc_emails,
            bcc_emails,
            subject,
            body,
            attachments,
            reply,
        )
        .await
    }

    async fn update_draft(
        &self,
        provider_draft_id: &str,
        from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
        reply: Option<&crate::sync::provider::ReplyTarget<'_>>,
    ) -> Result<String> {
        self.update_draft(
            provider_draft_id,
            from_email,
            to_emails,
            cc_emails,
            bcc_emails,
            subject,
            body,
            attachments,
            reply,
        )
        .await
    }

    async fn delete_draft(&self, provider_draft_id: &str) -> Result<()> {
        self.delete_draft(provider_draft_id).await
    }

    async fn set_read_state(&self, message_id: &str, read: bool) -> Result<()> {
        self.set_read_state(message_id, read).await
    }

    /// Trash is a label on Gmail: the message keeps its id.
    async fn trash_message(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
    ) -> Result<Option<provider::MessageLocation>> {
        self.trash_message(message_id).await.map(|()| None)
    }

    /// The `STARRED` label is the star.
    async fn set_starred(&self, message_id: &str, starred: bool) -> Result<()> {
        self.modify_label(message_id, "STARRED", starred, "set star").await?;
        Ok(())
    }

    /// Archive is removing `INBOX`; the message keeps its id.
    async fn archive_message(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
    ) -> Result<provider::MessageLocation> {
        self.modify_label(message_id, "INBOX", false, "archive message").await?;
        Ok(provider::MessageLocation {
            id: message_id.to_string(),
            mailbox: "archive".to_string(),
        })
    }

    /// Spam is the `SPAM` label without `INBOX`; the message keeps its id.
    async fn move_to_spam(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
    ) -> Result<provider::MessageLocation> {
        self.modify_labels(message_id, &["SPAM"], &["INBOX"], "move message to spam")
            .await?;
        Ok(provider::MessageLocation {
            id: message_id.to_string(),
            mailbox: "spam".to_string(),
        })
    }

    /// Only the inbox is a move target on Gmail (adding `INBOX` back); the
    /// app maps no user labels to folders.
    async fn move_message(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
        target: &provider::MoveTarget,
    ) -> Result<Option<MessageRef>> {
        match target {
            // `SPAM` goes too, so the inverse of `move_to_spam` is this move.
            // Removing a label the message does not carry is a no-op.
            provider::MoveTarget::Inbox => {
                let thread_id = self
                    .modify_labels(message_id, &["INBOX"], &["SPAM"], "move message to inbox")
                    .await?;
                Ok(Some(MessageRef {
                    id: message_id.to_string(),
                    thread_id,
                }))
            }
            provider::MoveTarget::Folder(_) => Err(AppError::InvalidInput(
                "moving to a folder is not supported for Gmail accounts".to_string(),
            )),
        }
    }

    async fn list_drafts(
        &self,
        known_change_tokens: &std::collections::HashMap<String, String>,
    ) -> Result<crate::sync::draft_plan::ProviderDraftPull> {
        self.list_drafts(known_change_tokens).await
    }

    async fn batch_get_messages(
        &self,
        message_ids: &[&str],
    ) -> Result<Vec<Result<(Email, provider::EmailCategory, Vec<provider::AttachmentInfo>)>>> {
        type ProviderResult = Result<(Email, provider::EmailCategory, Vec<provider::AttachmentInfo>)>;

        const BOUNDARY: &str = "batch_emailops_v1";

        // An earlier batch met the per-user rate limit: hold back before this one.
        if let Some(account_id) = &self.account_id {
            let slowdown_ms = batch_slowdown_ms(account_id);
            if slowdown_ms > 0 {
                sleep(Duration::from_millis(slowdown_ms)).await;
            }
        }

        // Send the first batch and parse all sub-responses.
        let initial_parts = self
            .send_batch_and_parse(message_ids, "full", BOUNDARY, "batch get messages")
            .await?;

        // Slot results by original index. Transient failures are tracked for retry.
        let mut final_results: Vec<Option<ProviderResult>> = (0..message_ids.len()).map(|_| None).collect();
        let mut rate_limited: Vec<usize> = Vec::new();
        let mut delay_ms = GMAIL_INITIAL_BACKOFF_MS;
        let mut retry_plan = plan_batch_wait(&initial_parts, delay_ms, crate::services::clock::now_secs());
        let mut met_rate_limit = false;

        for (idx, part) in slot_batch_parts(initial_parts, message_ids.len())
            .into_iter()
            .enumerate()
        {
            match part {
                // Unanswered slot — left for the "Missing batch response part"
                // fill-in below, so one gap costs one message, not the chunk.
                None => {}
                Some(Ok(json)) => final_results[idx] = Some(self.parse_batch_part_json(&json).await),
                Some(Err(status)) if is_retryable_batch_status(status) => {
                    met_rate_limit |= status == StatusCode::TOO_MANY_REQUESTS.as_u16();
                    rate_limited.push(idx);
                }
                Some(Err(status)) => {
                    final_results[idx] = Some(Err(AppError::SyncError(format!(
                        "Batch sub-request failed with HTTP {}",
                        status
                    ))))
                }
            }
        }
        if let Some(account_id) = &self.account_id {
            record_batch_rate_limit(account_id, met_rate_limit);
        }

        // Retry sub-requests that failed transiently, for as long as they ask.
        for attempt in 0..GMAIL_MAX_RETRIES {
            if rate_limited.is_empty() {
                break;
            }

            let wait_ms = match retry_plan {
                RetryPlan::Wait(wait_ms) => wait_ms,
                RetryPlan::GateUntil(until_secs) => {
                    if let Some(account_id) = &self.account_id {
                        set_rate_limit_gate(account_id, until_secs);
                    }
                    self.emit_rate_limit_gate_log("batch get messages", StatusCode::TOO_MANY_REQUESTS, until_secs);
                    break;
                }
            };
            self.emit_retry_log(
                &format!("{} rate-limited batch sub-request(s)", rate_limited.len()),
                attempt + 1,
                wait_ms,
                StatusCode::TOO_MANY_REQUESTS,
            );
            sleep(Duration::from_millis(wait_ms)).await;
            delay_ms = (delay_ms * 2).min(GMAIL_MAX_BACKOFF_MS);

            let retry_ids: Vec<&str> = rate_limited.iter().map(|&i| message_ids[i]).collect();
            let retry_parts = match self
                .send_batch_and_parse(&retry_ids, "full", BOUNDARY, "retry rate-limited batch sub-requests")
                .await
            {
                Ok(parts) => parts,
                Err(e) => {
                    // Transport / auth failure — propagate to all still-pending slots.
                    let msg = e.to_string();
                    for &idx in &rate_limited {
                        final_results[idx] = Some(Err(AppError::SyncError(msg.clone())));
                    }
                    rate_limited.clear();
                    break;
                }
            };

            retry_plan = plan_batch_wait(&retry_parts, delay_ms, crate::services::clock::now_secs());

            // The retry re-sends only the rate-limited ids, so a part's index is
            // a position within `rate_limited`, not within `message_ids`.
            let mut still_limited: Vec<usize> = Vec::new();
            for (local_i, part) in slot_batch_parts(retry_parts, rate_limited.len())
                .into_iter()
                .enumerate()
            {
                let original_idx = rate_limited[local_i];
                match part {
                    // Still unanswered — keep it queued for the next attempt.
                    None => still_limited.push(original_idx),
                    Some(Ok(json)) => final_results[original_idx] = Some(self.parse_batch_part_json(&json).await),
                    Some(Err(status)) if is_retryable_batch_status(status) => still_limited.push(original_idx),
                    Some(Err(status)) => {
                        final_results[original_idx] = Some(Err(AppError::SyncError(format!(
                            "Batch sub-request failed with HTTP {}",
                            status
                        ))))
                    }
                }
            }
            rate_limited = still_limited;
        }

        // Whatever still fails after the retries → permanent error for this sync.
        for idx in rate_limited {
            final_results[idx] = Some(Err(AppError::SyncError(
                "Batch sub-request still failing — retries exhausted".to_string(),
            )));
        }

        // Collect, filling any structural gaps (shouldn't happen with a well-formed response).
        Ok(final_results
            .into_iter()
            .map(|opt| opt.unwrap_or_else(|| Err(AppError::SyncError("Missing batch response part".to_string()))))
            .collect())
    }
}

// ── Batch API helpers ─────────────────────────────────────────────────────────

/// Extract the `boundary=` value from a `multipart/mixed` Content-Type header.
fn extract_batch_boundary(content_type: &str) -> Option<String> {
    for segment in content_type.split(';') {
        let seg = segment.trim();
        if let Some(val) = seg.strip_prefix("boundary=") {
            let boundary = val.trim().trim_matches('"');
            if !boundary.is_empty() {
                return Some(boundary.to_string());
            }
        }
    }
    None
}

/// One sub-response of a `$batch` reply.
pub(crate) struct BatchPart {
    /// Which sub-request this answers, read from the response `Content-ID`.
    ///
    /// The request labels each sub-request `Content-ID: <item{i}>` and Gmail
    /// echoes it as `<response-item{i}>`. `None` when the server sent no
    /// usable Content-ID, which leaves position as the only way to attribute
    /// the part.
    pub index: Option<usize>,
    /// `Ok(json)` for a 2xx sub-response, `Err(http_status)` otherwise. A 403
    /// about the quota reads as 429, which is what it means.
    pub outcome: std::result::Result<String, u16>,
    /// What a failed sub-response says about retrying: its `Retry-After`
    /// header and its body, the two places Gmail puts the hint.
    pub failure: Option<(reqwest::header::HeaderMap, String)>,
}

/// Split a multipart/mixed `body` on `boundary` and extract JSON from each part.
fn parse_batch_parts(body: &str, boundary: &str) -> Vec<BatchPart> {
    let delimiter = format!("--{}", boundary);
    let mut results = Vec::new();

    for part in body.split(delimiter.as_str()).skip(1) {
        // The closing "----" terminator shows up as "--\r\n" or "--" after trimming
        let trimmed = part.trim_start_matches(['\r', '\n']);
        if trimmed.starts_with("--") || trimmed.is_empty() {
            continue;
        }

        let index = batch_part_index(part);
        let (outcome, failure) = match extract_json_from_batch_part(part) {
            Some((status, json)) if (200..300).contains(&status) => (Ok(json), None),
            Some((403, json)) if is_retryable_gmail_error(StatusCode::FORBIDDEN, &json) => {
                (Err(429), Some((batch_part_retry_after(part), json)))
            }
            Some((status, json)) => (Err(status), Some((batch_part_retry_after(part), json))),
            // Malformed part — treat as an unknown server error
            None => (Err(0), None),
        };
        results.push(BatchPart {
            index,
            outcome,
            failure,
        });
    }

    results
}

/// The `Retry-After` of a part's inner response, as a header map for
/// [`plan_rate_limit_wait`].
fn batch_part_retry_after(part: &str) -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    let value = part.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("retry-after")
            .then(|| value.trim().parse().ok())?
    });
    if let Some(value) = value {
        headers.insert(reqwest::header::RETRY_AFTER, value);
    }
    headers
}

/// Read the sub-request index out of a part's `Content-ID` header.
///
/// Accepts `<response-item3>`, `<item3>` and the unbracketed forms, so a
/// change in how the server decorates the echoed id does not silently drop us
/// back to positional matching.
fn batch_part_index(part: &str) -> Option<usize> {
    let header_block = part.split("\r\n\r\n").next().or_else(|| part.split("\n\n").next())?;
    let value = header_block
        .lines()
        .find_map(|line| line.trim().strip_prefix("Content-ID:").map(str::trim))?;
    let digits = value.rsplit("item").next()?;
    digits
        .trim_end_matches(['>', '\r'])
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|_| value.contains("item"))
}

/// Place each sub-response in the slot of the sub-request it answers.
///
/// Pure so the attribution rules are table-testable: this used to be an
/// `enumerate()` over the response parts, which assumed the server returns
/// exactly as many parts as were asked for, in the same order. When one part
/// was skipped — `parse_batch_parts` drops malformed and empty ones — every
/// later result shifted by one and **the body of one message was stored under
/// another message's id**, then fed to FTS, embeddings and chat citations. The
/// same `enumerate()` could also index past the end of the slot vector and
/// panic.
///
/// A slot left `None` is not an error here: the caller turns an unanswered
/// sub-request into a per-message failure, which keeps one missing message from
/// costing the other nineteen.
fn slot_batch_parts(parts: Vec<BatchPart>, expected: usize) -> Vec<Option<std::result::Result<String, u16>>> {
    let mut slots: Vec<Option<std::result::Result<String, u16>>> = (0..expected).map(|_| None).collect();
    for (position, part) in parts.into_iter().enumerate() {
        // No Content-ID leaves position as the only signal available.
        let Some(slot) = part.index.or(Some(position)).filter(|i| *i < expected) else {
            continue;
        };
        slots[slot] = Some(part.outcome);
    }
    slots
}

/// Parse one multipart part that wraps an inner HTTP response.
///
/// Structure:
/// ```text
/// Content-Type: application/http\r\n
/// Content-ID: <response-item1>\r\n
/// \r\n
/// HTTP/1.1 200 OK\r\n
/// Content-Type: application/json; charset=UTF-8\r\n
/// \r\n
/// { ... json body ... }
/// ```
///
/// Returns `(http_status, json_body)` or `None` if the part cannot be parsed.
fn extract_json_from_batch_part(part: &str) -> Option<(u16, String)> {
    // Skip outer MIME headers — find the first blank line
    let inner_start = find_after_double_newline(part)?;
    let inner_http = &part[inner_start..];

    // Parse HTTP status line: "HTTP/1.1 200 OK\r\n" or "HTTP/1.1 200 OK\n"
    let newline_pos = inner_http.find('\n')?;
    let status_line = inner_http[..newline_pos].trim();
    let status: u16 = status_line.split_whitespace().nth(1)?.parse().ok()?;
    let after_status_line = &inner_http[newline_pos + 1..];

    // Skip inner HTTP response headers — find the next blank line → JSON body
    let body_start = find_after_double_newline(after_status_line)?;
    let json = after_status_line[body_start..].trim().to_string();

    if json.is_empty() {
        None
    } else {
        Some((status, json))
    }
}

/// Return the byte offset just past the first `\r\n\r\n` or `\n\n` in `s`.
fn find_after_double_newline(s: &str) -> Option<usize> {
    if let Some(pos) = s.find("\r\n\r\n") {
        Some(pos + 4)
    } else {
        s.find("\n\n").map(|pos| pos + 2)
    }
}

fn is_retryable_transport_error(error: &reqwest::Error) -> bool {
    error.is_timeout() || error.is_connect() || error.is_request()
}

fn is_retryable_gmail_error(status: StatusCode, body: &str) -> bool {
    if matches!(
        status,
        StatusCode::TOO_MANY_REQUESTS
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    ) {
        return true;
    }

    if status == StatusCode::FORBIDDEN {
        return gmail_error_reasons(body).iter().any(|reason| {
            matches!(
                reason.as_str(),
                "rateLimitExceeded" | "userRateLimitExceeded" | "quotaExceeded"
            )
        });
    }

    false
}

/// How to respond to a retryable Gmail error.
#[derive(Debug, PartialEq)]
enum RetryPlan {
    /// Sleep this many milliseconds, then retry within the attempt loop.
    Wait(u64),
    /// The provider's retry window ends past what in-loop backoff can
    /// bridge — stop retrying and pause the account until this unix-seconds
    /// instant. Every in-window retry is itself a quota-charged API call, so
    /// continuing the ladder only digs the rate-limit hole deeper.
    GateUntil(i64),
}

/// Whether a sub-response is worth asking for again. A 403 about the quota has
/// already been read as 429 by [`parse_batch_parts`].
fn is_retryable_batch_status(status: u16) -> bool {
    StatusCode::from_u16(status).is_ok_and(|status| is_retryable_gmail_error(status, ""))
}

/// How long to wait before re-sending a batch's failed parts: one request
/// carries them all, so the longest wait any of them asked for applies. Parts
/// that will not be retried have no say.
fn plan_batch_wait(parts: &[BatchPart], fallback_delay_ms: u64, now_secs: i64) -> RetryPlan {
    let mut wait_ms = fallback_delay_ms.min(GMAIL_MAX_BACKOFF_MS);
    let mut gate_until: Option<i64> = None;
    for part in parts {
        let (Err(status), Some((headers, body))) = (&part.outcome, &part.failure) else {
            continue;
        };
        if !is_retryable_batch_status(*status) {
            continue;
        }
        match plan_rate_limit_wait(headers, body, fallback_delay_ms, now_secs) {
            RetryPlan::Wait(asked) => wait_ms = wait_ms.max(asked),
            RetryPlan::GateUntil(until) => gate_until = gate_until.max(Some(until)),
        }
    }
    gate_until.map_or(RetryPlan::Wait(wait_ms), RetryPlan::GateUntil)
}

/// Pick the wait strategy for a retryable response. The provider's own hint
/// (`Retry-After` header, or the "Retry after <RFC3339>" timestamp Gmail
/// embeds in 429 error messages) wins over the exponential fallback; hints
/// longer than [`GMAIL_MAX_BACKOFF_MS`] gate the account instead of sleeping
/// a sync task for minutes.
fn plan_rate_limit_wait(
    headers: &reqwest::header::HeaderMap,
    body: &str,
    fallback_delay_ms: u64,
    now_secs: i64,
) -> RetryPlan {
    let provider_wait_ms = retry_after_ms(headers, now_secs).or_else(|| {
        retry_until_millis_from_body(body)
            .map(|until_ms| u64::try_from((until_ms - now_secs * 1000).max(0)).unwrap_or(0))
    });

    match provider_wait_ms {
        Some(wait_ms) if wait_ms > GMAIL_MAX_BACKOFF_MS => {
            let until_secs = now_secs.saturating_add(i64::try_from(wait_ms.div_ceil(1000)).unwrap_or(i64::MAX));
            RetryPlan::GateUntil(until_secs)
        }
        Some(wait_ms) => RetryPlan::Wait(wait_ms),
        None => RetryPlan::Wait(fallback_delay_ms.min(GMAIL_MAX_BACKOFF_MS)),
    }
}

fn retry_after_ms(headers: &reqwest::header::HeaderMap, now_secs: i64) -> Option<u64> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = raw.parse::<u64>() {
        return Some(seconds.saturating_mul(1000));
    }
    // RFC 7231 also allows an HTTP-date form ("Fri, 24 Jul 2026 14:18:08 GMT").
    let date = chrono::DateTime::parse_from_rfc2822(raw).ok()?;
    u64::try_from((date.timestamp() - now_secs).max(0))
        .ok()
        .map(|s| s.saturating_mul(1000))
}

/// Gmail 429 bodies often carry the retry hint only inside the human-readable
/// message, e.g. "User-rate limit exceeded.  Retry after
/// 2026-07-24T14:18:08.861Z" — with no `Retry-After` header at all.
fn retry_until_millis_from_body(body: &str) -> Option<i64> {
    // Hard-coded literal that cannot fail by construction — syntax checked by tests.
    #[allow(clippy::unwrap_used)]
    static RETRY_AFTER_TS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)retry after\s+(\d{4}-\d{2}-\d{2}T[0-9:.]+(?:Z|[+-][0-9:]+))").unwrap()
    });
    let ts = RETRY_AFTER_TS.captures(body)?.get(1)?.as_str();
    chrono::DateTime::parse_from_rfc3339(ts)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// Process-wide "paused until" map, keyed by account id. `GmailClient`s are
/// constructed per operation (see `services::accounts` / `services::emails`),
/// so an instance field would not survive to the next command or sync run —
/// the gate must outlive the client.
static RATE_LIMIT_GATES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn set_rate_limit_gate(account_id: &str, until_secs: i64) {
    RATE_LIMIT_GATES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(account_id.to_string(), until_secs);
}

/// `Some(until)` while the account is paused; expired entries are removed.
fn rate_limit_gate_until(account_id: &str, now_secs: i64) -> Option<i64> {
    let mut gates = RATE_LIMIT_GATES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match gates.get(account_id) {
        Some(&until) if now_secs < until => Some(until),
        Some(_) => {
            gates.remove(account_id);
            None
        }
        None => None,
    }
}

/// The extra pause before a batch, while an account's batches meet the
/// per-user rate limit, starts at this and doubles up to the max.
const GMAIL_BATCH_SLOWDOWN_MIN_MS: u64 = 1_000;
const GMAIL_BATCH_SLOWDOWN_MAX_MS: u64 = 8_000;

/// Pure: the extra pause before an account's next batch, from the current one
/// and whether the batch just sent met the per-user rate limit. It doubles
/// while batches are limited and halves away while they are not.
fn next_batch_slowdown_ms(current_ms: u64, rate_limited: bool) -> u64 {
    if rate_limited {
        current_ms
            .saturating_mul(2)
            .clamp(GMAIL_BATCH_SLOWDOWN_MIN_MS, GMAIL_BATCH_SLOWDOWN_MAX_MS)
    } else if current_ms <= GMAIL_BATCH_SLOWDOWN_MIN_MS {
        0
    } else {
        current_ms / 2
    }
}

/// Process-wide extra pause per account, like [`RATE_LIMIT_GATES`]: the
/// client is rebuilt per operation, and the per-user limit covers every
/// caller that downloads in batches (sync, retries, backfills).
static BATCH_SLOWDOWNS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

fn batch_slowdown_ms(account_id: &str) -> u64 {
    BATCH_SLOWDOWNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(account_id)
        .copied()
        .unwrap_or(0)
}

fn record_batch_rate_limit(account_id: &str, rate_limited: bool) {
    let mut slowdowns = BATCH_SLOWDOWNS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let current = slowdowns.get(account_id).copied().unwrap_or(0);
    match next_batch_slowdown_ms(current, rate_limited) {
        0 => slowdowns.remove(account_id),
        next => slowdowns.insert(account_id.to_string(), next),
    };
}

fn format_gate_until(until_secs: i64) -> String {
    chrono::DateTime::from_timestamp(until_secs, 0)
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(|| until_secs.to_string())
}

fn gmail_error_reasons(body: &str) -> Vec<String> {
    serde_json::from_str::<GmailApiErrorEnvelope>(body)
        .ok()
        .and_then(|envelope| envelope.error)
        .and_then(|error| error.errors)
        .map(|errors| errors.into_iter().filter_map(|detail| detail.reason).collect())
        .unwrap_or_default()
}

fn format_gmail_error(status: StatusCode, body: &str) -> String {
    let parsed_message = serde_json::from_str::<GmailApiErrorEnvelope>(body)
        .ok()
        .and_then(|envelope| envelope.error)
        .and_then(|error| error.message);

    parsed_message
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| format!("HTTP {} {}", status.as_u16(), body))
}

/// Parse "Name <email@example.com>" or "email@example.com" → (name, email);
/// without a display name the address doubles as the name.
fn parse_email_address(from: &str) -> (String, String) {
    let (name, email) = crate::sync::header_capture::split_from_header(from);
    (if name.is_empty() { email.clone() } else { name }, email)
}

pub fn decode_base64_url_bytes(data: &str) -> Result<Vec<u8>> {
    use base64::{
        alphabet,
        engine::{self, GeneralPurpose, GeneralPurposeConfig},
        Engine,
    };

    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &alphabet::URL_SAFE,
        GeneralPurposeConfig::new().with_decode_padding_mode(engine::DecodePaddingMode::Indifferent),
    );

    let cleaned: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    LENIENT
        .decode(&cleaned)
        .map_err(|e| AppError::SyncError(format!("Base64 decode error: {}", e)))
}

fn base64_url_decode(data: &str) -> Result<String> {
    use base64::{
        alphabet,
        engine::{self, GeneralPurpose, GeneralPurposeConfig},
        Engine,
    };

    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &alphabet::URL_SAFE,
        GeneralPurposeConfig::new().with_decode_padding_mode(engine::DecodePaddingMode::Indifferent),
    );

    let cleaned: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = LENIENT
        .decode(&cleaned)
        .map_err(|e| AppError::SyncError(format!("Base64 decode error: {}", e)))?;

    String::from_utf8(bytes).map_err(|e| AppError::SyncError(format!("UTF-8 decode error: {}", e)))
}

fn base64_url_encode(data: &[u8]) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

    URL_SAFE_NO_PAD.encode(data)
}

/// The addresses of a draft that Gmail will store. Gmail refuses the whole
/// draft (400 "Invalid To header") over one address whose domain has no dot,
/// which lettre accepts: what the composer autosaves while the user is still
/// typing it (`ana@exam`). Such an address stays out of the Gmail copy.
fn gmail_draft_recipients(addresses: &[String]) -> Vec<String> {
    addresses
        .iter()
        .filter(|address| match address.rsplit_once('@') {
            Some((_, domain)) => domain.contains('.'),
            // No `@` at all: left to the MIME builder, which refuses it.
            None => true,
        })
        .cloned()
        .collect()
}

/// Body of a successful `POST /users/me/messages/send` — Gmail returns the
/// canonical `id` / `threadId` of the freshly created Sent message.
#[derive(serde::Deserialize)]
struct GmailSendResponse {
    id: String,
    #[serde(rename = "threadId")]
    thread_id: String,
}

/// Assemble the [`SentMessageMeta`] for a successful send. The response body
/// is best-effort — a malformed/absent body degrades to a meta with only the
/// Message-ID header, never an error (the mail IS sent at this point).
fn sent_meta_from_response(
    response: Option<GmailSendResponse>,
    message_id_header: Option<String>,
) -> crate::sync::provider::SentMessageMeta {
    crate::sync::provider::SentMessageMeta {
        provider_message_id: response.as_ref().map(|r| r.id.clone()),
        provider_thread_id: response.as_ref().map(|r| r.thread_id.clone()),
        message_id_header,
    }
}

use crate::sync::mime_builder::reply_subject;

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Convert plain text email body to HTML with proper formatting:
/// - Outlook-style [image_url]<link_url> → clickable image
/// - [image_url] alone → inline image
/// - Bare URLs → clickable links
/// - Newlines → <br>
/// - Preserve paragraph breaks
fn plain_text_to_html(text: &str) -> String {
    let escaped = html_escape(text);
    let mut result = String::with_capacity(escaped.len() * 2);

    result.push_str("<div style=\"white-space:pre-wrap;\">");

    for line in escaped.lines() {
        let processed = process_plain_text_line(line);
        result.push_str(&processed);
        result.push_str("<br>");
    }

    result.push_str("</div>");
    result
}

fn process_plain_text_line(line: &str) -> String {
    let mut result = String::new();
    let mut remaining = line;

    while !remaining.is_empty() {
        // Look for Outlook pattern: [url]&lt;link&gt;
        if let Some(bracket_start) = remaining.find('[') {
            // Add text before the bracket
            result.push_str(&remaining[..bracket_start]);

            let after_bracket = &remaining[bracket_start + 1..];
            if let Some(bracket_end) = after_bracket.find(']') {
                let inner = &after_bracket[..bracket_end];
                let after_close = &after_bracket[bracket_end + 1..];

                // Check if inner looks like an image URL
                let is_image = inner.contains("http")
                    && (inner.ends_with(".png")
                        || inner.ends_with(".jpg")
                        || inner.ends_with(".jpeg")
                        || inner.ends_with(".gif")
                        || inner.ends_with(".svg")
                        || inner.ends_with(".webp")
                        || inner.contains("/img/")
                        || inner.contains("/image/")
                        || inner.contains("/banners/"));

                // Check for &lt;link&gt; immediately after
                if after_close.starts_with("&lt;") {
                    if let Some(link_end) = after_close.find("&gt;") {
                        let link = &after_close[4..link_end]; // skip "&lt;"
                        let rest = &after_close[link_end + 4..]; // skip "&gt;"

                        if is_image && is_safe_remote_url(inner) && is_safe_remote_url(link) {
                            // [image]<link> → clickable image
                            result.push_str(&format!(
                                "<a href=\"{}\"><img src=\"{}\" style=\"max-width:100%;height:auto;\" /></a>",
                                link, inner
                            ));
                        } else if is_safe_remote_url(link) {
                            // [url]<link> → linked text (use url as display)
                            result.push_str(&format!("<a href=\"{}\">{}</a>", link, inner));
                        } else {
                            result.push_str(inner);
                        }
                        remaining = rest;
                        continue;
                    }
                }

                // Just [image_url] without a link
                if is_image && is_safe_remote_url(inner) {
                    result.push_str(&format!(
                        "<img src=\"{}\" style=\"max-width:100%;height:auto;\" />",
                        inner
                    ));
                    remaining = after_close;
                    continue;
                }

                // Not a special pattern — keep as-is
                result.push('[');
                remaining = after_bracket;
                continue;
            }

            // No closing bracket found
            result.push('[');
            remaining = after_bracket;
            continue;
        }

        // Look for bare URLs: https://... or http://...
        if let Some(url_start) = remaining.find("https://").or_else(|| remaining.find("http://")) {
            result.push_str(&remaining[..url_start]);
            let url_rest = &remaining[url_start..];
            // URL ends at whitespace, &lt;, or end of string
            let url_end = url_rest
                .find(|c: char| c.is_whitespace() || c == '&')
                .unwrap_or(url_rest.len());
            let url = &url_rest[..url_end];
            if is_safe_remote_url(url) {
                result.push_str(&format!("<a href=\"{}\">{}</a>", url, url));
            } else {
                result.push_str(url);
            }
            remaining = &url_rest[url_end..];
            continue;
        }

        // No more special patterns — append the rest
        result.push_str(remaining);
        break;
    }

    result
}

fn extract_name_from_content_type(value: &str) -> Option<String> {
    // Parse Content-Type header for name parameter
    // Handles: application/pdf; name="invoice.pdf"
    if let Some(start) = value.find("name=\"") {
        let rest = &value[start + 6..];
        if let Some(end) = rest.find('"') {
            let name = rest[..end].to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    if let Some(start) = value.find("name=") {
        let rest = &value[start + 5..];
        let end = rest.find(';').unwrap_or(rest.len());
        let name = rest[..end].trim().trim_matches('"').to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

fn extract_filename_from_disposition(value: &str) -> Option<String> {
    // Parse Content-Disposition header for filename parameter
    // Handles: attachment; filename="invoice.pdf" and filename*=UTF-8''invoice.pdf
    let lower = value.to_lowercase();
    if !lower.contains("attachment") && !lower.contains("filename") {
        return None;
    }

    // Try filename="..." first
    if let Some(start) = value.find("filename=\"") {
        let rest = &value[start + 10..];
        if let Some(end) = rest.find('"') {
            let name = rest[..end].to_string();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }

    // Try filename=... (no quotes)
    if let Some(start) = value.find("filename=") {
        let rest = &value[start + 9..];
        let end = rest.find(';').unwrap_or(rest.len());
        let name = rest[..end].trim().trim_matches('"').to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }

    None
}

/// Reduce a Content-Id (or other arbitrary string) to characters safe to embed
/// inside a filename. We only need uniqueness across inline images of one
/// email, so a strict allowlist is fine — anything outside ASCII alphanumerics,
/// `-` or `_` becomes `_`. Capped at 64 chars to keep filenames sane.
fn sanitize_filename_fragment(input: &str) -> String {
    let mut out: String = input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.len() > 64 {
        out.truncate(64);
    }
    if out.is_empty() {
        out.push('x');
    }
    out
}

pub(crate) fn mime_to_extension(mime_type: &str) -> &str {
    match mime_type {
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "application/gzip" => "gz",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.ms-excel" => "xls",
        "application/msword" => "doc",
        "application/octet-stream" => "bin",
        "text/csv" => "csv",
        "text/html" => "html",
        m if m.starts_with("image/png") => "png",
        m if m.starts_with("image/jpeg") => "jpg",
        m if m.starts_with("image/gif") => "gif",
        m if m.starts_with("image/webp") => "webp",
        m if m.starts_with("image/svg") => "svg",
        m if m.starts_with("image/") => "img",
        _ => "bin",
    }
}

fn is_safe_remote_url(value: &str) -> bool {
    url::Url::parse(value)
        .map(|url| matches!(url.scheme(), "http" | "https"))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- rate-limit retry planning tests ---

    /// Arbitrary fixed "now" so planner tests are deterministic without the
    /// global clock seam.
    const RL_NOW: i64 = 1_753_366_000;

    fn headers_with_retry_after(value: &str) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::RETRY_AFTER, value.parse().unwrap());
        headers
    }

    fn rate_limit_body(until_secs: i64) -> String {
        let ts = chrono::DateTime::from_timestamp(until_secs, 861_000_000)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        format!(
            r#"{{"error":{{"code":429,"message":"User-rate limit exceeded.  Retry after {ts}","errors":[{{"reason":"rateLimitExceeded","domain":"usageLimits"}}]}}}}"#
        )
    }

    #[test]
    fn retry_after_header_parses_delta_seconds() {
        assert_eq!(retry_after_ms(&headers_with_retry_after("12"), RL_NOW), Some(12_000));
    }

    #[test]
    fn retry_after_header_parses_http_date() {
        let value = chrono::DateTime::from_timestamp(RL_NOW + 90, 0).unwrap().to_rfc2822();
        assert_eq!(retry_after_ms(&headers_with_retry_after(&value), RL_NOW), Some(90_000));
    }

    #[test]
    fn retry_after_header_http_date_in_past_clamps_to_zero() {
        let value = chrono::DateTime::from_timestamp(RL_NOW - 90, 0).unwrap().to_rfc2822();
        assert_eq!(retry_after_ms(&headers_with_retry_after(&value), RL_NOW), Some(0));
    }

    #[test]
    fn retry_after_header_ignores_garbage() {
        assert_eq!(retry_after_ms(&headers_with_retry_after("soon"), RL_NOW), None);
    }

    #[test]
    fn body_retry_timestamp_is_parsed_from_gmail_error_message() {
        assert_eq!(
            retry_until_millis_from_body(&rate_limit_body(RL_NOW + 600)),
            Some((RL_NOW + 600) * 1000 + 861)
        );
    }

    #[test]
    fn body_without_retry_timestamp_yields_none() {
        assert_eq!(
            retry_until_millis_from_body(r#"{"error":{"code":503,"message":"Backend Error"}}"#),
            None
        );
    }

    #[test]
    fn short_header_window_waits_in_loop() {
        let plan = plan_rate_limit_wait(&headers_with_retry_after("5"), "", 1_000, RL_NOW);
        assert_eq!(plan, RetryPlan::Wait(5_000));
    }

    #[test]
    fn short_body_window_waits_in_loop() {
        let plan = plan_rate_limit_wait(
            &reqwest::header::HeaderMap::new(),
            &rate_limit_body(RL_NOW + 10),
            1_000,
            RL_NOW,
        );
        // Millisecond precision is preserved so we never retry before the window opens.
        assert_eq!(plan, RetryPlan::Wait(10_861));
    }

    #[test]
    fn no_retry_info_falls_back_to_exponential_delay() {
        let plan = plan_rate_limit_wait(&reqwest::header::HeaderMap::new(), "", 4_000, RL_NOW);
        assert_eq!(plan, RetryPlan::Wait(4_000));
    }

    #[test]
    fn long_body_window_gates_the_account() {
        let plan = plan_rate_limit_wait(
            &reqwest::header::HeaderMap::new(),
            &rate_limit_body(RL_NOW + 600),
            1_000,
            RL_NOW,
        );
        assert_eq!(plan, RetryPlan::GateUntil(RL_NOW + 601));
    }

    #[test]
    fn long_header_window_gates_the_account() {
        let plan = plan_rate_limit_wait(&headers_with_retry_after("300"), "", 1_000, RL_NOW);
        assert_eq!(plan, RetryPlan::GateUntil(RL_NOW + 300));
    }

    #[test]
    fn header_takes_precedence_over_body_timestamp() {
        let plan = plan_rate_limit_wait(
            &headers_with_retry_after("5"),
            &rate_limit_body(RL_NOW + 600),
            1_000,
            RL_NOW,
        );
        assert_eq!(plan, RetryPlan::Wait(5_000));
    }

    // --- rate-limit gate tests ---

    #[test]
    fn gate_blocks_until_expiry_then_clears() {
        let account = "test-gate-blocks-until-expiry";
        set_rate_limit_gate(account, RL_NOW + 120);
        assert_eq!(rate_limit_gate_until(account, RL_NOW), Some(RL_NOW + 120));
        assert_eq!(rate_limit_gate_until(account, RL_NOW + 120), None);
        // The expired entry is removed for good, not just skipped.
        assert_eq!(rate_limit_gate_until(account, RL_NOW), None);
    }

    #[test]
    fn ungated_account_is_not_blocked() {
        assert_eq!(rate_limit_gate_until("test-gate-never-set", RL_NOW), None);
    }

    fn send_as(email: &str, name: &str, primary: bool) -> GmailSendAs {
        GmailSendAs {
            send_as_email: email.to_string(),
            display_name: name.to_string(),
            is_primary: primary,
            signature: String::new(),
        }
    }

    #[test]
    fn send_as_name_is_the_display_name_of_the_matching_address() {
        let entries = [
            send_as("ada@example.com", "Ada Example", true),
            send_as("alias@example.com", "Alias", false),
        ];
        assert_eq!(pick_send_as_display_name(&entries, "ADA@example.com"), "Ada Example");
    }

    #[test]
    fn a_send_as_address_without_a_name_uses_the_primary_name() {
        // Gmail's documented rule for custom "from" addresses.
        let entries = [
            send_as("ada@example.com", "Ada Example", true),
            send_as("alias@example.com", "", false),
        ];
        assert_eq!(pick_send_as_display_name(&entries, "alias@example.com"), "Ada Example");
    }

    #[test]
    fn no_send_as_name_yields_an_empty_name() {
        assert_eq!(
            pick_send_as_display_name(&[send_as("ada@example.com", " ", true)], "ada@example.com"),
            ""
        );
        assert_eq!(pick_send_as_display_name(&[], "ada@example.com"), "");
    }

    /// The attachment backfill is only marked done once the listing covers
    /// every stored mailbox — spam and trash included, since sync stores them.
    #[tokio::test]
    async fn attachment_listing_covers_spam_and_trash_across_pages() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/messages"))
            .and(query_param("includeSpamTrash", "true"))
            .and(query_param("q", "has:attachment"))
            .and(query_param("pageToken", "p2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "messages": [{ "id": "m2", "threadId": "t2" }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/users/me/messages"))
            .and(query_param("includeSpamTrash", "true"))
            .and(query_param("q", "has:attachment"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "messages": [{ "id": "m1", "threadId": "t1" }],
                "nextPageToken": "p2"
            })))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let ids = EmailProvider::list_message_ids_with_attachments(&client)
            .await
            .expect("listing");

        assert_eq!(ids, Some(vec!["m1".to_string(), "m2".to_string()]));
    }

    // Regression: the profile endpoint has no name, so Gmail accounts were
    // stored with their address as the name and sent mail without one.
    #[tokio::test]
    async fn get_profile_names_the_account_after_its_send_as_setting() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/profile"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "emailAddress": "ada@example.com" })),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/users/me/settings/sendAs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "sendAs": [{
                    "sendAsEmail": "ada@example.com",
                    "displayName": "Ada Example",
                    "isPrimary": true,
                    "isDefault": true
                }]
            })))
            .mount(&server)
            .await;

        let client =
            GmailClient::new("tok".into(), None, None, Some("test-send-as-name".into())).with_base_url(server.uri());

        let (email, name) = client.get_profile().await.expect("profile");
        assert_eq!(email, "ada@example.com");
        assert_eq!(name, "Ada Example");
    }

    #[tokio::test]
    async fn get_signature_reads_the_send_as_signature_of_the_account_address() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/settings/sendAs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "sendAs": [
                    { "sendAsEmail": "alias@example.com", "signature": "<div>Alias</div>" },
                    { "sendAsEmail": "ada@example.com", "isPrimary": true, "signature": "<div>Ada <b>Example</b></div>" }
                ]
            })))
            .mount(&server)
            .await;

        let client =
            GmailClient::new("tok".into(), None, None, Some("test-send-as-sig".into())).with_base_url(server.uri());

        let sig = EmailProvider::get_signature(&client, "ADA@example.com")
            .await
            .expect("signature");
        assert_eq!(sig.as_deref(), Some("<div>Ada <b>Example</b></div>"));
        let none = EmailProvider::get_signature(&client, "other@example.com")
            .await
            .expect("signature");
        assert_eq!(none, None);
    }

    // Gmail answers 400 to a draft it cannot take (a thread id it does not
    // know, a header it refuses). Typed, so the draft sync can tell that
    // sending the same content again is pointless.
    #[tokio::test]
    async fn a_draft_gmail_refuses_as_malformed_is_invalid_input() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/drafts"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "error": {
                    "code": 400,
                    "message": "Invalid thread_id value",
                    "errors": [{ "reason": "invalidArgument" }]
                }
            })))
            .expect(1)
            .mount(&server)
            .await;
        let client =
            GmailClient::new("tok".into(), None, None, Some("test-draft-refused".into())).with_base_url(server.uri());

        let err = EmailProvider::create_draft(
            &client,
            "ada@example.com",
            &["bob@example.com".to_string()],
            &[],
            &[],
            "Hello",
            &EmailBody::plain("hi"),
            &[],
            None,
        )
        .await
        .expect_err("Gmail refuses the draft");
        assert!(
            matches!(&err, AppError::InvalidInput(message) if message.contains("Invalid thread_id value")),
            "got {err:?}"
        );
    }

    #[tokio::test]
    async fn far_future_rate_limit_fails_fast_and_gates_account() {
        use wiremock::matchers::any;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let until = chrono::Utc::now().timestamp() + 600;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(429).set_body_raw(rate_limit_body(until), "application/json"))
            .mount(&server)
            .await;

        let client =
            GmailClient::new("tok".into(), None, None, Some("test-gate-wiremock".into())).with_base_url(server.uri());

        let started = std::time::Instant::now();
        let err = client.get_profile().await.unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "should fail fast instead of sleeping through the backoff ladder"
        );
        assert!(
            err.to_string().to_lowercase().contains("rate limit"),
            "unexpected error: {err}"
        );
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "must not burn retries on an exhausted quota"
        );

        // Follow-up calls short-circuit without touching the network.
        let err = client.get_profile().await.unwrap_err();
        assert!(
            err.to_string().to_lowercase().contains("rate limit"),
            "unexpected error: {err}"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    /// Gmail's `raw` has no envelope: the blind copy must be in the `Bcc`
    /// header, which Gmail removes before delivering (#270).
    #[tokio::test]
    async fn a_send_hands_gmail_the_bcc_header() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/messages/send"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"id":"m","threadId":"t"}"#, "application/json"))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        client
            .send_new_email(
                "me@example.com",
                None,
                &[],
                &[],
                &["hidden@example.com".to_string()],
                "hi",
                &EmailBody::plain("body"),
                &[],
            )
            .await
            .expect("send");

        let request = &server.received_requests().await.unwrap()[0];
        let payload: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        let mime = base64_url_decode(payload["raw"].as_str().unwrap()).unwrap();
        assert!(mime.contains("Bcc: hidden@example.com"), "{mime}");
    }

    /// A 5xx on `messages.send` does not mean the mail was not sent; the
    /// retry loop used to send it again.
    #[tokio::test]
    async fn a_send_that_fails_with_a_server_error_is_not_resent() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/messages/send"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/users/me/messages/send"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"id":"m","threadId":"t"}"#, "application/json"))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let result = client
            .send_new_email(
                "me@example.com",
                None,
                &["them@example.com".to_string()],
                &[],
                &[],
                "hi",
                &EmailBody::plain("body"),
                &[],
            )
            .await;

        assert!(
            result.is_err(),
            "a failed send must surface, not be retried into success"
        );
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    /// Page tokens are opaque and may contain `+`, `/` or `=`; sent raw, a
    /// `+` arrives as a space and the next page request is rejected.
    #[tokio::test]
    async fn list_messages_url_encodes_the_page_token() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/messages"))
            .and(query_param("pageToken", "a+b/c="))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"messages":[]}"#, "application/json"))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        client
            .list_messages(10, Some("a+b/c="), None, None, None)
            .await
            .expect("the mock only matches the decoded token");
    }

    #[test]
    fn gmail_send_response_yields_full_sent_meta() {
        let response: GmailSendResponse =
            serde_json::from_str(r#"{"id":"18f2a","threadId":"18e11","labelIds":["SENT"]}"#).unwrap();
        let meta = sent_meta_from_response(Some(response), Some("<mid@local>".into()));
        assert_eq!(meta.provider_message_id.as_deref(), Some("18f2a"));
        assert_eq!(meta.provider_thread_id.as_deref(), Some("18e11"));
        assert_eq!(meta.message_id_header.as_deref(), Some("<mid@local>"));
    }

    #[test]
    fn missing_send_response_body_degrades_to_header_only_meta() {
        let meta = sent_meta_from_response(None, Some("<mid@local>".into()));
        assert!(meta.provider_message_id.is_none());
        assert!(meta.provider_thread_id.is_none());
        assert_eq!(meta.message_id_header.as_deref(), Some("<mid@local>"));
    }

    /// Regression: a reply sent from another account has no thread in this
    /// mailbox. Sending the parent mailbox's `threadId` made Gmail answer 404
    /// "Requested entity was not found", so the reply never went out.
    #[tokio::test]
    async fn a_reply_without_a_thread_in_this_mailbox_sends_no_thread_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/messages/send"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(r#"{"id":"s-1","threadId":"t-new"}"#, "application/json"),
            )
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        client
            .send_reply(
                "me@example.com",
                None,
                &["them@example.com".to_string()],
                &[],
                &[],
                &crate::sync::provider::ReplyTarget {
                    provider_message_id: "",
                    thread_id: "",
                    message_id: Some("<parent@example.com>"),
                    references: None,
                },
                "hi",
                &EmailBody::plain("reply"),
                &[],
            )
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert!(body.get("threadId").is_none(), "got {body}");
    }

    /// A reply draft saved from another account has no thread in this mailbox
    /// either; a foreign `threadId` would fail the draft push.
    #[test]
    fn a_reply_draft_without_a_thread_in_this_mailbox_sends_no_thread_id() {
        let client = GmailClient::new("tok".into(), None, None, None);
        let target = crate::sync::provider::ReplyTarget {
            provider_message_id: "",
            thread_id: "",
            message_id: Some("<parent@example.com>"),
            references: None,
        };
        let payload = client
            .draft_payload(
                "me@example.com",
                &["them@example.com".to_string()],
                &[],
                &[],
                "Re: hi",
                &EmailBody::plain("draft"),
                &[],
                Some(&target),
            )
            .unwrap();
        assert!(payload["message"].get("threadId").is_none(), "got {payload}");
    }

    /// Regression (T-0089): the composer autosaves an address the user is
    /// still typing (`ana@exam`), and Gmail refuses the whole draft over it
    /// with 400 "Invalid To header" (seen live). The mock answers the same way
    /// whenever that address reaches the MIME.
    #[tokio::test]
    async fn a_draft_whose_only_recipient_is_half_typed_is_created_at_gmail() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, Request, ResponseTemplate};

        struct CarriesHalfTypedAddress;
        impl wiremock::Match for CarriesHalfTypedAddress {
            fn matches(&self, request: &Request) -> bool {
                let payload: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                let raw = payload["message"]["raw"].as_str().unwrap();
                base64_url_decode(raw).unwrap().contains("ana@exam")
            }
        }

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/drafts"))
            .and(CarriesHalfTypedAddress)
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "error": {
                    "code": 400,
                    "message": "Invalid To header",
                    "errors": [{ "reason": "invalidArgument" }]
                }
            })))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/users/me/drafts"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"id":"d-1"}"#, "application/json"))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        let created = EmailProvider::create_draft(
            &client,
            "me@example.com",
            &["ana@exam".to_string()],
            &[],
            &[],
            "",
            &EmailBody::with_html("hi", "<p>hi</p>"),
            &[],
            None,
        )
        .await;

        assert_eq!(created.ok().as_deref(), Some("d-1"));
    }

    /// The complete addresses of a draft still reach Gmail; only the
    /// half-typed ones stay out, in To, Cc and Bcc alike.
    #[test]
    fn a_gmail_draft_keeps_complete_addresses_and_leaves_out_half_typed_ones() {
        let client = GmailClient::new("tok".into(), None, None, None);
        let payload = client
            .draft_payload(
                "me@example.com",
                &["bob@example.com".to_string(), "ana@exam".to_string()],
                &["cy@exam".to_string()],
                &["dee@exam".to_string()],
                "Hello",
                &EmailBody::plain("draft"),
                &[],
                None,
            )
            .unwrap();

        let mime = base64_url_decode(payload["message"]["raw"].as_str().unwrap()).unwrap();
        assert!(mime.contains("To: bob@example.com\r\n"), "{mime}");
        for half_typed in ["ana@exam", "cy@exam", "dee@exam"] {
            assert!(!mime.contains(half_typed), "{half_typed} reached Gmail: {mime}");
        }
    }

    #[tokio::test]
    async fn marking_read_removes_the_unread_label_at_gmail() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/messages/m-1/modify"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"id":"m-1"}"#, "application/json"))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        client.set_read_state("m-1", true).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1, "one modify call");
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["removeLabelIds"], serde_json::json!(["UNREAD"]));
        assert!(body.get("addLabelIds").is_none(), "marking read must not add any label");
    }

    #[tokio::test]
    async fn marking_unread_adds_the_unread_label_back() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/messages/m-2/modify"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"id":"m-2"}"#, "application/json"))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        client.set_read_state("m-2", false).await.unwrap();

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["addLabelIds"], serde_json::json!(["UNREAD"]));
        assert!(body.get("removeLabelIds").is_none());
    }

    async fn modify_bodies(server: &wiremock::MockServer) -> Vec<serde_json::Value> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }

    async fn modify_server(message_id: &str) -> wiremock::MockServer {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path(format!("/users/me/messages/{message_id}/modify")))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(r#"{{"id":"{message_id}","threadId":"t-9"}}"#),
                "application/json",
            ))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn starring_adds_and_removes_the_starred_label() {
        let server = modify_server("m-1").await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        EmailProvider::set_starred(&client, "m-1", true).await.unwrap();
        EmailProvider::set_starred(&client, "m-1", false).await.unwrap();

        assert_eq!(
            modify_bodies(&server).await,
            vec![
                serde_json::json!({ "addLabelIds": ["STARRED"] }),
                serde_json::json!({ "removeLabelIds": ["STARRED"] })
            ]
        );
    }

    #[tokio::test]
    async fn archiving_removes_the_inbox_label_and_keeps_the_id() {
        let server = modify_server("m-1").await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        let location = EmailProvider::archive_message(&client, "m-1", None).await.unwrap();

        assert_eq!(
            location,
            provider::MessageLocation {
                id: "m-1".to_string(),
                mailbox: "archive".to_string()
            }
        );
        assert_eq!(
            modify_bodies(&server).await,
            vec![serde_json::json!({ "removeLabelIds": ["INBOX"] })]
        );
    }

    #[tokio::test]
    async fn moving_to_spam_adds_the_spam_label_and_drops_the_inbox_one() {
        let server = modify_server("m-1").await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        let location = EmailProvider::move_to_spam(&client, "m-1", None).await.unwrap();

        assert_eq!(
            location,
            provider::MessageLocation {
                id: "m-1".to_string(),
                mailbox: "spam".to_string()
            }
        );
        assert_eq!(
            modify_bodies(&server).await,
            vec![serde_json::json!({ "addLabelIds": ["SPAM"], "removeLabelIds": ["INBOX"] })]
        );
    }

    #[tokio::test]
    async fn moving_to_the_inbox_adds_the_inbox_label_back() {
        let server = modify_server("m-1").await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        let moved = EmailProvider::move_message(&client, "m-1", None, &provider::MoveTarget::Inbox)
            .await
            .unwrap()
            .expect("ref");

        assert_eq!((moved.id.as_str(), moved.thread_id.as_str()), ("m-1", "t-9"));
        assert_eq!(
            modify_bodies(&server).await,
            vec![serde_json::json!({ "addLabelIds": ["INBOX"], "removeLabelIds": ["SPAM"] })],
            "out of Spam too: a message brought back from spam must not stay labelled SPAM"
        );
        assert!(
            EmailProvider::move_message(&client, "m-1", None, &provider::MoveTarget::Folder("x".into()))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn trashing_posts_to_the_trash_endpoint() {
        // `messages.trash` (not `messages.delete`): the message lands in the
        // user's Gmail Trash and stays recoverable for 30 days, which is what
        // the app's delete action means.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/messages/m-3/trash"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"id":"m-3"}"#, "application/json"))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        client.trash_message("m-3").await.unwrap();

        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    /// A `drafts.list` page whose entries carry MINIMAL message stubs.
    fn drafts_list_page(entries: &[(&str, &str)], next_page_token: Option<&str>) -> String {
        let drafts = entries
            .iter()
            .map(|(draft_id, message_id)| {
                format!(r#"{{"id":"{draft_id}","message":{{"id":"{message_id}","threadId":"t-{message_id}"}}}}"#)
            })
            .collect::<Vec<_>>()
            .join(",");
        match next_page_token {
            Some(token) => format!(r#"{{"drafts":[{drafts}],"nextPageToken":"{token}"}}"#),
            None => format!(r#"{{"drafts":[{drafts}]}}"#),
        }
    }

    /// A `format=full` draft read, minimal but complete enough to parse.
    fn full_draft_body(draft_id: &str, message_id: &str, subject: &str) -> String {
        format!(
            r#"{{"id":"{draft_id}","message":{{"id":"{message_id}","threadId":"t-{message_id}",
               "labelIds":["DRAFT"],"internalDate":"1700000000000","snippet":"",
               "payload":{{"mimeType":"text/plain","headers":[{{"name":"Subject","value":"{subject}"}},
               {{"name":"To","value":"dest@example.com"}}],"body":{{"size":0}}}}}}}}"#
        )
    }

    /// The read-back after each push stores what the pull returns, so a pulled
    /// draft without its `Bcc` would lose the blind copies (#270).
    #[tokio::test]
    async fn a_pulled_draft_keeps_its_blind_copies() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/drafts"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(drafts_list_page(&[("d-1", "m-1")], None), "application/json"),
            )
            .mount(&server)
            .await;
        let with_bcc = full_draft_body("d-1", "m-1", "Hello").replace(
            r#"{"name":"To","value":"dest@example.com"}"#,
            r#"{"name":"To","value":"dest@example.com"},{"name":"Bcc","value":"hidden@example.com"}"#,
        );
        Mock::given(method("GET"))
            .and(path("/users/me/drafts/d-1"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(with_bcc, "application/json"))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pulled = client
            .list_drafts(&std::collections::HashMap::new())
            .await
            .expect("pull");

        assert_eq!(pulled.changed[0].bcc_addresses, vec!["hidden@example.com".to_string()]);
    }

    #[tokio::test]
    async fn unchanged_drafts_are_not_re_read_on_the_next_pull() {
        // Regression: 91k `drafts.get` calls against ~100 drafts, because the
        // pull pass downloaded every draft in full on every 60-second tick.
        use wiremock::matchers::{method, path, path_regex};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/drafts"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                drafts_list_page(&[("d-1", "m-1"), ("d-2", "m-2")], None),
                "application/json",
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(r"^/users/me/drafts/d-\d$"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(full_draft_body("d-1", "m-1", "Hello"), "application/json"),
            )
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        // Cold: nothing known, so both drafts are read in full.
        let first = client
            .list_drafts(&std::collections::HashMap::new())
            .await
            .expect("first");
        assert_eq!(first.changed.len(), 2);
        assert_eq!(first.present_ids, vec!["d-1".to_string(), "d-2".to_string()]);
        assert_eq!(
            first.changed[0].provider_message_id.as_deref(),
            Some("m-1"),
            "the change token must be carried back for storage"
        );

        // Warm: the stored tokens still match, so no content read is issued.
        let known: std::collections::HashMap<String, String> = [
            ("d-1".to_string(), "m-1".to_string()),
            ("d-2".to_string(), "m-2".to_string()),
        ]
        .into_iter()
        .collect();
        let second = client.list_drafts(&known).await.expect("second");
        assert!(second.changed.is_empty(), "unchanged drafts must not be re-read");
        assert_eq!(
            second.present_ids,
            vec!["d-1".to_string(), "d-2".to_string()],
            "skipped drafts still count as present, or the prune pass deletes them"
        );

        let gets = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().starts_with("/users/me/drafts/"))
            .count();
        assert_eq!(gets, 2, "the second pull must add zero drafts.get calls");
    }

    #[tokio::test]
    async fn a_draft_reports_its_attachments_under_its_message_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/drafts"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(drafts_list_page(&[("d-1", "m-1")], None), "application/json"),
            )
            .mount(&server)
            .await;
        let full = r#"{"id":"d-1","message":{"id":"m-1","threadId":"t-1","labelIds":["DRAFT"],
            "internalDate":"1700000000000","snippet":"",
            "payload":{"mimeType":"multipart/mixed",
              "headers":[{"name":"Subject","value":"With a file"},{"name":"To","value":"dest@example.com"}],
              "body":{"size":0},
              "parts":[
                {"mimeType":"text/plain","filename":"","headers":[],"body":{"size":2,"data":"aGk"}},
                {"mimeType":"application/pdf","filename":"report.pdf","headers":[],
                 "body":{"size":16,"attachmentId":"att-1"}},
                {"mimeType":"text/csv","filename":"small.csv","headers":[],
                 "body":{"size":3,"data":"YSxi"}}
              ]}}}"#;
        Mock::given(method("GET"))
            .and(path("/users/me/drafts/d-1"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(full, "application/json"))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = client
            .list_drafts(&std::collections::HashMap::new())
            .await
            .expect("pull");

        let attachments = &pull.changed[0].attachments;
        assert_eq!(attachments.len(), 2);
        assert_eq!(
            attachments[0].message_id, "m-1",
            "bytes are fetched by message, not draft"
        );
        assert_eq!(attachments[0].attachment_id, "att-1");
        assert_eq!(attachments[0].filename, "report.pdf");
        assert_eq!(attachments[0].mime_type, "application/pdf");
        assert_eq!(attachments[1].attachment_id, "");
        assert_eq!(attachments[1].inline_data.as_deref(), Some("YSxi"));
    }

    #[tokio::test]
    async fn a_repeating_page_token_aborts_instead_of_looping() {
        // A provider that keeps handing back a pageToken would otherwise spin
        // the sync task forever. Failing is also safer than stopping early: a
        // partial list would drive the prune pass into deleting unseen drafts.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/drafts"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(r#"{"drafts":[],"nextPageToken":"same"}"#, "application/json"),
            )
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let err = client
            .list_drafts(&std::collections::HashMap::new())
            .await
            .expect_err("must not loop forever");
        assert!(
            err.to_string().to_lowercase().contains("too many pages"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn drafts_list_follows_every_page() {
        // Regression: `maxResults=100` with no pagination fed a truncated
        // keep-list to the prune pass, deleting drafts past the first page.
        use wiremock::matchers::{method, path, path_regex, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/drafts"))
            .and(query_param("pageToken", "page-2"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(drafts_list_page(&[("d-2", "m-2")], None), "application/json"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/users/me/drafts"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(drafts_list_page(&[("d-1", "m-1")], Some("page-2")), "application/json"),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(r"^/users/me/drafts/d-\d$"))
            .respond_with(
                ResponseTemplate::new(200).set_body_raw(full_draft_body("d-1", "m-1", "Hello"), "application/json"),
            )
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = client
            .list_drafts(&std::collections::HashMap::new())
            .await
            .expect("pull");

        assert_eq!(
            pull.present_ids,
            vec!["d-1".to_string(), "d-2".to_string()],
            "page 2 drafts must reach the prune keep-list"
        );
    }

    #[test]
    fn new_client_uses_production_gmail_base_by_default() {
        // Guard against an accidental swap of the default URL — production
        // sync must keep hitting gmail.googleapis.com.
        let c = GmailClient::new("tok".into(), None, None, None);
        assert_eq!(c.base_url, GMAIL_API_BASE);
    }

    #[test]
    fn with_base_url_overrides_default_for_test_mock() {
        // Builder used by sync::mock::MockProviderServer to redirect HTTP at
        // a wiremock instance. If this stops working, every cassette-driven
        // test silently calls the real Gmail API.
        let c = GmailClient::new("tok".into(), None, None, None).with_base_url("http://127.0.0.1:9999");
        assert_eq!(c.base_url, "http://127.0.0.1:9999");
    }

    fn make_body(data: Option<&str>) -> Option<GmailBody> {
        Some(GmailBody {
            data: data.map(String::from),
            size: data.map_or(0, |d| d.len() as i64),
            attachment_id: None,
        })
    }

    fn make_part(mime: &str, data: Option<&str>, children: Option<Vec<GmailPart>>) -> GmailPart {
        GmailPart {
            mime_type: mime.to_string(),
            filename: None,
            headers: None,
            body: make_body(data),
            parts: children,
        }
    }

    fn make_payload(mime: &str, data: Option<&str>, parts: Option<Vec<GmailPart>>) -> GmailPayload {
        GmailPayload {
            headers: vec![],
            body: make_body(data),
            parts,
            mime_type: Some(mime.to_string()),
        }
    }

    fn encode(text: &str) -> String {
        base64_url_encode(text.as_bytes())
    }

    fn gmail_client() -> GmailClient {
        GmailClient::new("fake-token".into(), None, None, None)
    }

    // --- base64_url_decode tests ---

    #[test]
    fn decode_no_padding() {
        let encoded = encode("hello world");
        assert_eq!(base64_url_decode(&encoded).unwrap(), "hello world");
    }

    #[test]
    fn decode_with_padding() {
        // "hello" encodes to "aGVsbG8=" in standard base64
        let result = base64_url_decode("aGVsbG8=").unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn decode_with_whitespace() {
        let encoded = encode("test data");
        let with_newlines = format!("{}\n{}", &encoded[..4], &encoded[4..]);
        assert_eq!(base64_url_decode(&with_newlines).unwrap(), "test data");
    }

    #[test]
    fn decode_url_safe_chars() {
        // "n>o?" encodes with URL-safe chars - and _ instead of + and /
        let text = "n>o?n>o?"; // produces chars that differ between standard and URL-safe
        let encoded = base64_url_encode(text.as_bytes());
        let decoded = base64_url_decode(&encoded).unwrap();
        assert_eq!(decoded, text);
    }

    #[test]
    fn decode_html_content() {
        let html = "<html>\r\n<head>\r\n<meta http-equiv=\"Content-Type\">";
        let encoded = base64_url_encode(html.as_bytes());
        assert_eq!(base64_url_decode(&encoded).unwrap(), html);
    }

    /// A quoted display name may contain a comma; splitting the header on
    /// every ',' cut such a recipient in two.
    #[test]
    fn address_list_split_respects_quoted_display_names() {
        assert_eq!(
            split_address_list(r#""Doe, Jane" <jane@example.com>, bob@example.com"#),
            vec![r#""Doe, Jane" <jane@example.com>"#, "bob@example.com"]
        );
    }

    #[test]
    fn address_list_split_keeps_escaped_quotes_and_drops_empties() {
        assert_eq!(
            split_address_list(r#""A \"x, y\" B" <a@example.com>, , c@example.com"#),
            vec![r#""A \"x, y\" B" <a@example.com>"#, "c@example.com"]
        );
    }

    // --- parse_email_address tests ---

    #[test]
    fn sender_parse_splits_name_and_address() {
        assert_eq!(
            parse_email_address(r#""Jane Doe" <jane@example.com>"#),
            ("Jane Doe".to_string(), "jane@example.com".to_string())
        );
        assert_eq!(
            parse_email_address("jane@example.com"),
            ("jane@example.com".to_string(), "jane@example.com".to_string())
        );
    }

    /// A display name holding '>' before the address made the sync panic on
    /// a reversed slice, and the account stopped syncing for good.
    #[test]
    fn sender_parse_takes_a_name_with_angle_brackets() {
        assert_eq!(
            parse_email_address(r#""News >> Weekly" <news@example.com>"#),
            ("News >> Weekly".to_string(), "news@example.com".to_string())
        );
        assert_eq!(
            parse_email_address(r#""a <b" <x@example.com>"#),
            ("a <b".to_string(), "x@example.com".to_string())
        );
    }

    /// Gmail checks DMARC against the angle-addr, so an address in a comment
    /// must not become the stored sender.
    #[test]
    fn sender_parse_ignores_an_address_inside_a_comment() {
        assert_eq!(
            parse_email_address("Billing <billing@attacker.example> (<ceo@bank.example>)"),
            ("Billing".to_string(), "billing@attacker.example".to_string())
        );
        assert_eq!(
            parse_email_address("billing@attacker.example (<ceo@bank.example>)"),
            (
                "billing@attacker.example".to_string(),
                "billing@attacker.example".to_string()
            )
        );
    }

    #[test]
    fn sender_parse_never_panics_on_a_malformed_header() {
        for from in ["> <", "Name > x <", "<", ">", "Name <unclosed@example.com", ""] {
            let _ = parse_email_address(from);
        }
    }

    // --- find_body_part tests ---

    /// An `.html` file attached ahead of the real body used to be picked as
    /// the message body because it was the first `text/html` part found.
    #[test]
    fn find_body_skips_an_attached_html_file() {
        let client = gmail_client();
        let mut attached = make_part("text/html", Some(&encode("<p>attached page</p>")), None);
        attached.filename = Some("page.html".to_string());
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![
                attached,
                make_part("text/html", Some(&encode("<p>real body</p>")), None),
            ]),
        );
        assert_eq!(
            client.find_body_part(&payload, "text/html").unwrap(),
            "<p>real body</p>"
        );
    }

    /// A body too large to travel inline arrives as an attachment id.
    fn payload_with_body_behind_an_attachment() -> GmailPayload {
        make_payload(
            "multipart/alternative",
            None,
            Some(vec![make_part_with_attachment("text/html", "att-1")]),
        )
    }

    /// `status` for the body fetch, on a client pointed at a mock Gmail.
    async fn client_whose_attachments_answer(status: u16) -> (GmailClient, wiremock::MockServer) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/messages/m-1/attachments/att-1"))
            .respond_with(ResponseTemplate::new(status))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        (client, server)
    }

    /// Stored without its body the message could never be repaired: the sync
    /// skips every id it holds. Failing it puts it on the retry list.
    #[tokio::test]
    async fn a_body_that_could_not_be_fetched_fails_the_message() {
        let (client, _server) = client_whose_attachments_answer(403).await;
        let payload = payload_with_body_behind_an_attachment();

        assert!(client.extract_body("m-1", &payload).await.is_err());
    }

    #[tokio::test]
    async fn a_body_gmail_no_longer_has_leaves_the_message_empty() {
        let (client, _server) = client_whose_attachments_answer(404).await;
        let payload = payload_with_body_behind_an_attachment();

        assert_eq!(client.extract_body("m-1", &payload).await.unwrap(), "");
    }

    #[tokio::test]
    async fn an_inline_image_that_could_not_be_fetched_fails_the_message() {
        let (client, _server) = client_whose_attachments_answer(403).await;
        let mut image = make_part_with_attachment("image/png", "att-1");
        image.headers = Some(vec![GmailHeader {
            name: "Content-ID".to_string(),
            value: "<img-1>".to_string(),
        }]);
        let html = make_part("text/html", Some(&encode(r#"<img src="cid:img-1">"#)), None);
        let payload = make_payload("multipart/related", None, Some(vec![html, image]));

        assert!(client.extract_body("m-1", &payload).await.is_err());
    }

    /// The body has no room for it, so it is left out without reading it all.
    #[tokio::test]
    async fn an_inline_image_that_does_not_fit_is_not_read_to_the_end() {
        let url = crate::sync::http_client::server_with_an_oversized_download(serde_json::json!({}));
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(url);
        let mut image = make_part_with_attachment("image/png", "att-1");
        image.headers = Some(vec![GmailHeader {
            name: "Content-ID".to_string(),
            value: "<img-1>".to_string(),
        }]);
        let filler = "a".repeat(crate::util::html::MAX_INLINED_BODY_BYTES - 100);
        let html = make_part(
            "text/html",
            Some(&encode(&format!(r#"<img src="cid:img-1">{filler}"#))),
            None,
        );
        let payload = make_payload("multipart/related", None, Some(vec![html, image]));

        let body = client.extract_body("m-1", &payload).await.expect("readable");

        assert!(body.contains("cid:img-1"));
    }

    /// 720 bytes are 960 as base64, and the body has room for 1000. The JSON
    /// around them does not count.
    #[tokio::test]
    async fn an_inline_image_that_just_fits_is_loaded() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/users/me/messages/m-1/attachments/att-1"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "attachmentId": "x".repeat(400), "size": 720, "data": "A".repeat(960),
            })))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let mut image = make_part_with_attachment("image/png", "att-1");
        image.headers = Some(vec![GmailHeader {
            name: "Content-ID".to_string(),
            value: "<img-1>".to_string(),
        }]);
        let shown = r#"<img src="cid:img-1">"#;
        let filler = "a".repeat(crate::util::html::MAX_INLINED_BODY_BYTES - 1000 - shown.len());
        let html = make_part("text/html", Some(&encode(&format!("{shown}{filler}"))), None);
        let payload = make_payload("multipart/related", None, Some(vec![html, image]));

        let body = client.extract_body("m-1", &payload).await.expect("message");

        assert!(body.starts_with(r#"<img src="data:image/png;base64,AAAA"#));
    }

    #[tokio::test]
    async fn an_inline_image_is_found_however_its_part_is_written() {
        for (mime_type, content_id) in [
            ("image/png", "<img-1>"),
            ("IMAGE/PNG", "<img-1>"),
            ("application/octet-stream", "<img-1>"),
            ("image/png", " <img-1> "),
        ] {
            let mut image = make_part(mime_type, Some("aGk="), None);
            image.headers = Some(vec![GmailHeader {
                name: "Content-ID".to_string(),
                value: content_id.to_string(),
            }]);
            let html = make_part("text/html", Some(&encode(r#"<img src="cid:img-1">"#)), None);
            let payload = make_payload("multipart/related", None, Some(vec![html, image]));

            let body = gmail_client().extract_body("m-1", &payload).await.unwrap();

            let shown_as = mime_type.to_lowercase();
            assert_eq!(body, format!(r#"<img src="data:{shown_as};base64,aGk=">"#));
        }
    }

    /// Gmail gives ordinary attachments a Content-ID too: downloading them to
    /// read the body would cost a request each.
    #[tokio::test]
    async fn a_file_the_body_does_not_show_is_not_downloaded() {
        let (client, _server) = client_whose_attachments_answer(403).await;
        let mut file = make_part_with_attachment("application/octet-stream", "att-1");
        file.headers = Some(vec![GmailHeader {
            name: "Content-ID".to_string(),
            value: "<file-1>".to_string(),
        }]);
        let html = make_part("text/html", Some(&encode(r#"<img src="cid:quoted">"#)), None);
        let payload = make_payload("multipart/mixed", None, Some(vec![html, file]));

        assert_eq!(
            client.extract_body("m-1", &payload).await.unwrap(),
            r#"<img src="cid:quoted">"#
        );
    }

    /// Some mailers put a name on the ONLY html part. Skipping named parts
    /// must not leave such a message with an empty body.
    #[tokio::test]
    async fn a_named_html_part_is_the_body_when_no_other_body_exists() {
        let client = gmail_client();
        let mut named = make_part("text/html", Some(&encode("<p>only body</p>")), None);
        named.filename = Some("body.html".to_string());
        let payload = make_payload("multipart/mixed", None, Some(vec![named]));
        assert_eq!(client.extract_body("m-1", &payload).await.unwrap(), "<p>only body</p>");
    }

    #[tokio::test]
    async fn an_unnamed_plain_body_still_wins_over_a_named_html_part() {
        let client = gmail_client();
        let mut named = make_part("text/html", Some(&encode("<p>attached page</p>")), None);
        named.filename = Some("page.html".to_string());
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![named, make_part("text/plain", Some(&encode("real body")), None)]),
        );
        let body = client.extract_body("m-1", &payload).await.unwrap();
        assert!(body.contains("real body"), "{body}");
        assert!(!body.contains("attached page"), "{body}");
    }

    #[tokio::test]
    async fn the_named_fallback_never_reads_a_forwarded_message() {
        let client = gmail_client();
        let mut named = make_part("text/html", Some(&encode("<p>forwarded</p>")), None);
        named.filename = Some("body.html".to_string());
        let forwarded = make_part("message/rfc822", None, Some(vec![named]));
        let payload = make_payload("multipart/mixed", None, Some(vec![forwarded]));
        assert_eq!(client.extract_body("m-1", &payload).await.unwrap(), "");
    }

    #[test]
    fn find_body_skips_a_part_disposed_as_attachment() {
        let client = gmail_client();
        let mut attached = make_part("text/plain", Some(&encode("notes.txt contents")), None);
        attached.headers = Some(vec![GmailHeader {
            name: "Content-Disposition".to_string(),
            value: "attachment".to_string(),
        }]);
        let payload = make_payload("multipart/mixed", None, Some(vec![attached]));
        assert_eq!(client.find_body_part(&payload, "text/plain"), None);
    }

    /// A forwarded message (message/rfc822) carries its own body; that is not
    /// the body of the message it is attached to.
    #[test]
    fn find_body_does_not_descend_into_an_attached_message() {
        let client = gmail_client();
        let forwarded = make_part(
            "message/rfc822",
            None,
            Some(vec![make_part("text/html", Some(&encode("<p>forwarded</p>")), None)]),
        );
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![forwarded, make_part("text/plain", Some(&encode("outer")), None)]),
        );
        assert_eq!(client.find_body_part(&payload, "text/html"), None);
        assert_eq!(client.find_body_part(&payload, "text/plain").unwrap(), "outer");
    }

    #[test]
    fn body_attachment_id_ignores_attached_files() {
        let mut attached = make_part("text/html", None, None);
        attached.filename = Some("page.html".to_string());
        attached.body = Some(GmailBody {
            data: None,
            size: 10,
            attachment_id: Some("att-file".to_string()),
        });
        let payload = make_payload("multipart/mixed", None, Some(vec![attached]));
        assert_eq!(GmailClient::find_body_attachment_id(&payload, "text/html"), None);
    }

    #[test]
    fn find_body_direct_match() {
        let client = gmail_client();
        let payload = make_payload("text/html", Some(&encode("<b>hi</b>")), None);
        let result = client.find_body_part(&payload, "text/html");
        assert_eq!(result.unwrap(), "<b>hi</b>");
    }

    #[test]
    fn find_body_in_flat_parts() {
        let client = gmail_client();
        let payload = make_payload(
            "multipart/alternative",
            None,
            Some(vec![
                make_part("text/plain", Some(&encode("plain")), None),
                make_part("text/html", Some(&encode("<b>html</b>")), None),
            ]),
        );
        assert_eq!(client.find_body_part(&payload, "text/html").unwrap(), "<b>html</b>");
    }

    #[test]
    fn find_body_nested_two_levels() {
        let client = gmail_client();
        // multipart/mixed > multipart/alternative > text/html
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![make_part(
                "multipart/alternative",
                None,
                Some(vec![
                    make_part("text/plain", Some(&encode("plain")), None),
                    make_part("text/html", Some(&encode("<p>deep</p>")), None),
                ]),
            )]),
        );
        assert_eq!(client.find_body_part(&payload, "text/html").unwrap(), "<p>deep</p>");
    }

    #[test]
    fn find_body_deeply_nested() {
        let client = gmail_client();
        // multipart/mixed > multipart/related > multipart/alternative > text/html
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![make_part(
                "multipart/related",
                None,
                Some(vec![make_part(
                    "multipart/alternative",
                    None,
                    Some(vec![
                        make_part("text/plain", Some(&encode("plain")), None),
                        make_part("text/html", Some(&encode("<div>3 levels</div>")), None),
                    ]),
                )]),
            )]),
        );
        assert_eq!(
            client.find_body_part(&payload, "text/html").unwrap(),
            "<div>3 levels</div>"
        );
    }

    #[test]
    fn find_body_prefers_first_match() {
        let client = gmail_client();
        // Two multipart/alternative branches — should return the first text/html
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![
                make_part(
                    "multipart/alternative",
                    None,
                    Some(vec![make_part("text/html", Some(&encode("<p>first</p>")), None)]),
                ),
                make_part(
                    "application/octet-stream",
                    None,
                    Some(vec![make_part(
                        "multipart/alternative",
                        None,
                        Some(vec![make_part("text/html", Some(&encode("<p>second</p>")), None)]),
                    )]),
                ),
            ]),
        );
        assert_eq!(client.find_body_part(&payload, "text/html").unwrap(), "<p>first</p>");
    }

    #[test]
    fn create_draft_response_decodes_from_minimal_message() {
        // `drafts.create` / `drafts.update` return the message in MINIMAL format
        // (no `payload`/`snippet`/`internalDate`). The response decode must only
        // depend on the draft `id`, or serde fails with "error decoding response
        // body" on an otherwise-successful 2xx.
        let body = serde_json::json!({
            "id": "r-abc123",
            "message": { "id": "m1", "threadId": "t1", "labelIds": ["DRAFT"] }
        });
        let draft: GmailDraftId = serde_json::from_value(body).expect("minimal draft decodes");
        assert_eq!(draft.id, "r-abc123");
    }

    #[test]
    fn draft_list_decodes_from_minimal_entries() {
        // `drafts.list` entries also carry a minimal `message` (id + threadId).
        let body = serde_json::json!({
            "drafts": [
                { "id": "r-1", "message": { "id": "m1", "threadId": "t1" } },
                { "id": "r-2", "message": { "id": "m2", "threadId": "t2" } }
            ],
            "resultSizeEstimate": 2
        });
        let list: GmailDraftList = serde_json::from_value(body).expect("minimal list decodes");
        let ids: Vec<_> = list.drafts.unwrap_or_default().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, vec!["r-1", "r-2"]);
    }

    #[test]
    fn find_body_none_when_missing() {
        let client = gmail_client();
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![make_part("text/plain", Some(&encode("plain")), None)]),
        );
        assert!(client.find_body_part(&payload, "text/html").is_none());
    }

    #[test]
    fn find_body_skips_no_data_part() {
        let client = gmail_client();
        // text/html part with no body data (attachment-only)
        let payload = make_payload("multipart/mixed", None, Some(vec![make_part("text/html", None, None)]));
        assert!(client.find_body_part(&payload, "text/html").is_none());
    }

    #[test]
    fn find_body_falls_back_to_plain() {
        let client = gmail_client();
        // Only text/plain available, no text/html
        let payload = make_payload(
            "multipart/alternative",
            None,
            Some(vec![make_part("text/plain", Some(&encode("just plain text")), None)]),
        );
        assert!(client.find_body_part(&payload, "text/html").is_none());
        assert_eq!(
            client.find_body_part(&payload, "text/plain").unwrap(),
            "just plain text"
        );
    }

    // --- extract_body tests ---

    #[tokio::test]
    async fn extract_body_prefers_html() {
        let client = gmail_client();
        let payload = make_payload(
            "multipart/alternative",
            None,
            Some(vec![
                make_part("text/plain", Some(&encode("plain")), None),
                make_part("text/html", Some(&encode("<b>html</b>")), None),
            ]),
        );
        assert_eq!(client.extract_body("msg1", &payload).await.unwrap(), "<b>html</b>");
    }

    #[tokio::test]
    async fn extract_body_converts_plain_to_html() {
        let client = gmail_client();
        let payload = make_payload("text/plain", Some(&encode("line1\nline2")), None);
        let body = client.extract_body("msg2", &payload).await.unwrap();
        assert!(body.contains("line1"));
        assert!(body.contains("line2"));
        assert!(body.contains("<br>"));
    }

    #[tokio::test]
    async fn extract_body_empty_when_no_parts() {
        let client = gmail_client();
        let payload = GmailPayload {
            headers: vec![],
            body: Some(GmailBody {
                data: None,
                size: 0,
                attachment_id: None,
            }),
            parts: None,
            mime_type: Some("multipart/mixed".to_string()),
        };
        assert!(client.extract_body("msg3", &payload).await.unwrap().is_empty());
    }

    // --- plain_text_to_html tests ---

    #[test]
    fn plain_text_preserves_lines() {
        let result = plain_text_to_html("line1\nline2\nline3");
        assert!(result.contains("line1<br>"));
        assert!(result.contains("line2<br>"));
        assert!(result.contains("line3"));
    }

    #[test]
    fn plain_text_escapes_html() {
        let result = plain_text_to_html("<script>alert('xss')</script>");
        assert!(!result.contains("<script>"));
        assert!(result.contains("&lt;script&gt;"));
    }

    #[test]
    fn plain_text_linkifies_urls() {
        let result = plain_text_to_html("Visit https://example.com for info");
        assert!(result.contains("href="));
        assert!(result.contains("https://example.com"));
    }

    // --- find_body_attachment_id tests ---

    fn make_part_with_attachment(mime: &str, attachment_id: &str) -> GmailPart {
        GmailPart {
            mime_type: mime.to_string(),
            filename: None,
            headers: None,
            body: Some(GmailBody {
                data: None,
                size: 10000,
                attachment_id: Some(attachment_id.to_string()),
            }),
            parts: None,
        }
    }

    #[test]
    fn find_attachment_id_flat() {
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![make_part_with_attachment("text/html", "att-123")]),
        );
        assert_eq!(
            GmailClient::find_body_attachment_id(&payload, "text/html").unwrap(),
            "att-123"
        );
    }

    #[test]
    fn find_attachment_id_nested() {
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![GmailPart {
                mime_type: "multipart/alternative".to_string(),
                filename: None,
                headers: None,
                body: None,
                parts: Some(vec![
                    make_part_with_attachment("text/plain", "att-plain"),
                    make_part_with_attachment("text/html", "att-html"),
                ]),
            }]),
        );
        assert_eq!(
            GmailClient::find_body_attachment_id(&payload, "text/html").unwrap(),
            "att-html"
        );
    }

    #[test]
    fn find_attachment_id_none_when_inline() {
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![make_part("text/html", Some(&encode("<b>inline</b>")), None)]),
        );
        // Has inline data, no attachment_id
        assert!(GmailClient::find_body_attachment_id(&payload, "text/html").is_none());
    }

    #[test]
    fn find_attachment_id_none_when_missing_type() {
        let payload = make_payload(
            "multipart/mixed",
            None,
            Some(vec![make_part_with_attachment("text/plain", "att-plain")]),
        );
        assert!(GmailClient::find_body_attachment_id(&payload, "text/html").is_none());
    }

    // --- mailbox_from_labels tests (regression: standalone sent emails leaked into inbox) ---

    fn labels(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// Minimal `format=full` message carrying the given labels.
    fn test_message(label_ids: &[&str]) -> GmailMessage {
        test_message_dated(label_ids, "1700000000000")
    }

    fn test_message_dated(label_ids: &[&str], internal_date: &str) -> GmailMessage {
        let labels_json = serde_json::to_string(label_ids).expect("labels");
        serde_json::from_str(&format!(
            r#"{{
                "id": "m1",
                "threadId": "t1",
                "labelIds": {labels_json},
                "snippet": "hello",
                "internalDate": "{internal_date}",
                "payload": {{
                    "mimeType": "text/plain",
                    "headers": [
                        {{"name": "Subject", "value": "Hi"}},
                        {{"name": "From", "value": "Me <me@alias.example>"}},
                        {{"name": "To", "value": "me@example.com"}}
                    ],
                    "body": {{"size": 0}}
                }}
            }}"#
        ))
        .expect("decode test message")
    }

    #[test]
    fn mailbox_sent_only_label_routes_to_sent() {
        // Sent email to someone else: Gmail labels = [SENT]
        assert_eq!(mailbox_from_labels(&labels(&["SENT"])), "sent");
    }

    #[test]
    fn mailbox_inbox_label_routes_to_inbox() {
        assert_eq!(mailbox_from_labels(&labels(&["INBOX"])), "inbox");
        assert_eq!(mailbox_from_labels(&labels(&["INBOX", "UNREAD"])), "inbox");
    }

    #[test]
    fn mailbox_self_sent_email_stays_in_inbox() {
        // Self-sent emails carry both labels — they should remain visible in inbox.
        assert_eq!(mailbox_from_labels(&labels(&["INBOX", "SENT"])), "inbox");
    }

    /// The message that stopped an account's sync for good: its sender name
    /// holds '>' before the address.
    #[tokio::test]
    async fn a_message_from_a_sender_name_with_angle_brackets_is_read() {
        let client = GmailClient::new("token".to_string(), None, None, None);
        let mut msg = test_message(&["INBOX"]);
        for h in msg.payload.headers.iter_mut().filter(|h| h.name == "From") {
            h.value = r#""News >> Weekly" <news@example.com>"#.to_string();
        }

        let (email, _, _) = client.parse_message(msg).await.expect("parse");

        assert_eq!(email.sender_email, "news@example.com");
    }

    /// Gmail sends `snippet` HTML-escaped; stored as it came, the email list
    /// showed `I&#39;m` instead of `I'm`.
    #[tokio::test]
    async fn parse_message_decodes_the_html_escaped_snippet() {
        let client = GmailClient::new("token".to_string(), None, None, None);
        let mut msg = test_message(&["INBOX"]);
        msg.snippet = "I&#39;m &quot;in&quot; &lt;3 &amp; more".to_string();

        let (email, _, _) = client.parse_message(msg).await.expect("parse");

        assert_eq!(email.snippet, "I'm \"in\" <3 & more");
    }

    #[tokio::test]
    async fn an_undated_message_is_stamped_rather_than_left_at_the_epoch() {
        // Gmail reports `internalDate` "0" for the occasional message (spam
        // with no usable received time). Dividing that by 1000 stored a date of
        // 1970, which sorts to the bottom of every list forever and — worse —
        // dragged the extra-mailbox backfill cursor to the epoch, where the
        // next pass read it as "older than the account floor" and marked the
        // whole mailbox swept. The parse-failure path already falls back to
        // now(); a literal zero must do the same.
        let client = GmailClient::new("token".to_string(), None, None, None);
        let before = chrono::Utc::now().timestamp();

        let parsed = client
            .parse_message(test_message_dated(&["INBOX"], "0"))
            .await
            .expect("parse");

        assert!(
            parsed.0.timestamp >= before,
            "an undated message must be stamped on arrival, got {}",
            parsed.0.timestamp
        );
    }

    #[tokio::test]
    async fn parse_message_records_the_sent_label_alongside_the_inbox_mailbox() {
        // A self-sent message keeps mailbox='inbox' so the thread stays in the
        // inbox view, but `is_sent` must still record that Gmail filed it under
        // Sent — otherwise the Sent view can never find it.
        let client = GmailClient::new("token".to_string(), None, None, None);

        let self_sent = client
            .parse_message(test_message(&["INBOX", "SENT"]))
            .await
            .expect("parse");
        assert_eq!(self_sent.0.mailbox, "inbox", "stays in the inbox view");
        assert!(self_sent.0.is_sent, "and is still sent mail");

        let received = client.parse_message(test_message(&["INBOX"])).await.expect("parse");
        assert!(!received.0.is_sent, "received mail is not sent mail");

        let pure_sent = client.parse_message(test_message(&["SENT"])).await.expect("parse");
        assert_eq!(pure_sent.0.mailbox, "sent");
        assert!(pure_sent.0.is_sent);
    }

    #[test]
    fn mail_without_the_inbox_label_is_archived() {
        // Gmail archives by removing INBOX: such mail (no SENT, TRASH or SPAM
        // either) is filed under `archive`, out of the inbox view.
        assert_eq!(mailbox_from_labels(&labels(&[])), "archive");
        assert_eq!(mailbox_from_labels(&labels(&["CATEGORY_PERSONAL"])), "archive");
        assert_eq!(mailbox_from_labels(&labels(&["Label_7", "STARRED"])), "archive");
        assert_eq!(mailbox_from_labels(&labels(&["INBOX", "CATEGORY_PERSONAL"])), "inbox");
    }

    #[tokio::test]
    async fn parse_message_reads_the_star_from_the_starred_label() {
        let client = GmailClient::new("token".to_string(), None, None, None);
        let starred = client
            .parse_message(test_message(&["INBOX", "STARRED"]))
            .await
            .expect("parse");
        assert!(starred.0.is_starred);
        let plain = client.parse_message(test_message(&["INBOX"])).await.expect("parse");
        assert!(!plain.0.is_starred);
    }

    /// `sizeEstimate` comes with every `format=full` read: the whole message,
    /// attachments included, with no extra request.
    #[tokio::test]
    async fn parse_message_keeps_the_size_gmail_reports() {
        let client = GmailClient::new("token".to_string(), None, None, None);
        let mut sized: serde_json::Value = serde_json::from_str(
            r#"{"id": "m1", "threadId": "t1", "labelIds": ["INBOX"], "snippet": "", "internalDate": "1700000000000",
                "sizeEstimate": 48213,
                "payload": {"mimeType": "text/plain", "headers": [], "body": {"size": 0}}}"#,
        )
        .expect("json");
        let parsed = client
            .parse_message(serde_json::from_value(sized.clone()).expect("decode"))
            .await
            .expect("parse");
        assert_eq!(parsed.0.size_bytes, Some(48_213));

        sized.as_object_mut().expect("object").remove("sizeEstimate");
        let without_size = client
            .parse_message(serde_json::from_value(sized).expect("decode"))
            .await
            .expect("parse");
        assert_eq!(without_size.0.size_bytes, None);
    }

    // --- collect_inline_image_refs tests ---

    fn image_part(cid: &str, data: Option<&str>, attachment_id: Option<&str>) -> GmailPart {
        GmailPart {
            mime_type: "image/png".to_string(),
            filename: Some("inline.png".to_string()),
            headers: Some(vec![GmailHeader {
                name: "Content-Id".to_string(),
                value: format!("<{}>", cid),
            }]),
            body: Some(GmailBody {
                data: data.map(String::from),
                size: data.map_or(0, |d| d.len() as i64),
                attachment_id: attachment_id.map(String::from),
            }),
            parts: None,
        }
    }

    #[test]
    fn collect_inline_image_refs_returns_both_inline_and_attachment_id_parts() {
        // Regression: Gmail returns small inline images with `body.data` but
        // larger ones with only `body.attachmentId`. The earlier planner kept
        // the data-bearing parts and silently dropped the attachment-id-only
        // ones, leaving broken cid: references in the rendered HTML.
        let payload = GmailPayload {
            headers: vec![],
            body: None,
            mime_type: Some("multipart/related".to_string()),
            parts: Some(vec![
                image_part("inline-cid", Some("aGVsbG8"), None),
                image_part("att-cid", None, Some("att-123")),
            ]),
        };

        let refs = collect_inline_image_refs(&payload);

        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].content_id, "inline-cid");
        assert_eq!(refs[0].inline_data.as_deref(), Some("aGVsbG8"));
        assert_eq!(refs[0].attachment_id, None);
        assert_eq!(refs[1].content_id, "att-cid");
        assert_eq!(refs[1].inline_data, None);
        assert_eq!(refs[1].attachment_id.as_deref(), Some("att-123"));
    }

    #[test]
    fn collect_inline_image_refs_recurses_into_nested_parts() {
        // Real emails often nest multipart/related inside multipart/mixed.
        let payload = GmailPayload {
            headers: vec![],
            body: None,
            mime_type: Some("multipart/mixed".to_string()),
            parts: Some(vec![GmailPart {
                mime_type: "multipart/related".to_string(),
                filename: None,
                headers: None,
                body: None,
                parts: Some(vec![image_part("deep-cid", None, Some("att-deep"))]),
            }]),
        };

        let refs = collect_inline_image_refs(&payload);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].content_id, "deep-cid");
        assert_eq!(refs[0].attachment_id.as_deref(), Some("att-deep"));
    }

    // --- collect_attachment_infos tests ---

    #[test]
    fn collect_attachment_infos_assigns_unique_filenames_to_inline_images_without_filename() {
        // Regression: two inline images, both with no filename and the same
        // default extension, used to collapse into a single row because of the
        // `(email_id, filename)` unique index. Suffixing with Content-Id keeps
        // them distinct.
        let payload = GmailPayload {
            headers: vec![],
            body: None,
            mime_type: Some("multipart/related".to_string()),
            parts: Some(vec![
                GmailPart {
                    mime_type: "image/png".to_string(),
                    filename: Some(String::new()), // empty filename → treated as unnamed
                    headers: Some(vec![GmailHeader {
                        name: "Content-Id".to_string(),
                        value: "<img-1>".to_string(),
                    }]),
                    body: Some(GmailBody {
                        data: None,
                        size: 100,
                        attachment_id: Some("att-1".to_string()),
                    }),
                    parts: None,
                },
                GmailPart {
                    mime_type: "image/png".to_string(),
                    filename: Some(String::new()),
                    headers: Some(vec![GmailHeader {
                        name: "Content-Id".to_string(),
                        value: "<img-2>".to_string(),
                    }]),
                    body: Some(GmailBody {
                        data: None,
                        size: 200,
                        attachment_id: Some("att-2".to_string()),
                    }),
                    parts: None,
                },
            ]),
        };

        let mut infos = Vec::new();
        GmailClient::collect_attachment_infos_recursive(payload.parts.as_ref().unwrap(), &mut infos);

        assert_eq!(infos.len(), 2);
        assert_ne!(
            infos[0].filename, infos[1].filename,
            "inline images with distinct Content-Ids must produce distinct filenames"
        );
        assert!(infos[0].filename.contains("img-1"));
        assert!(infos[1].filename.contains("img-2"));
    }

    #[test]
    fn sanitize_filename_fragment_strips_unsafe_chars() {
        assert_eq!(sanitize_filename_fragment("abc-123_x"), "abc-123_x");
        assert_eq!(sanitize_filename_fragment("a@b/c.d"), "a_b_c_d");
        assert_eq!(sanitize_filename_fragment(""), "x");
        // Very long inputs are truncated.
        let long = "a".repeat(200);
        assert_eq!(sanitize_filename_fragment(&long).len(), 64);
    }

    #[test]
    fn collect_inline_image_refs_skips_images_without_content_id() {
        // Regular attachments (no Content-Id header) must not be treated as
        // inline images — they belong in the attachment list, not embedded in
        // the body.
        let payload = GmailPayload {
            headers: vec![],
            body: None,
            mime_type: Some("multipart/mixed".to_string()),
            parts: Some(vec![GmailPart {
                mime_type: "image/png".to_string(),
                filename: Some("photo.png".to_string()),
                headers: Some(vec![GmailHeader {
                    name: "Content-Disposition".to_string(),
                    value: "attachment; filename=\"photo.png\"".to_string(),
                }]),
                body: Some(GmailBody {
                    data: None,
                    size: 0,
                    attachment_id: Some("att-x".to_string()),
                }),
                parts: None,
            }]),
        };

        assert!(collect_inline_image_refs(&payload).is_empty());
    }

    // ── History API ───────────────────────────────────────────────────────

    const HISTORY_PAGE: &str = r#"{
        "history": [
            {"id": "1001", "messages": [{"id": "m-1", "threadId": "t-1"}],
             "labelsRemoved": [{"message": {"id": "m-1", "threadId": "t-1", "labelIds": ["INBOX"]}, "labelIds": ["UNREAD"]}]},
            {"id": "1002", "messages": [{"id": "m-2", "threadId": "t-2"}],
             "labelsRemoved": [{"message": {"id": "m-2", "threadId": "t-2"}, "labelIds": ["INBOX"]}],
             "labelsAdded": [{"message": {"id": "m-2", "threadId": "t-2"}, "labelIds": ["TRASH"]}]},
            {"id": "1003", "messages": [{"id": "m-3", "threadId": "t-3"}],
             "messagesDeleted": [{"message": {"id": "m-3", "threadId": "t-3"}}]},
            {"id": "1004", "messages": [{"id": "m-4", "threadId": "t-4"}]}
        ],
        "historyId": "1050"
    }"#;

    fn label_change(id: &str, labels: &[&str], added: bool) -> MessageChange {
        let (id, labels) = (id.to_string(), labels.iter().map(|l| l.to_string()).collect());
        if added {
            MessageChange::LabelsAdded { id, labels }
        } else {
            MessageChange::LabelsRemoved { id, labels }
        }
    }

    #[tokio::test]
    async fn history_is_listed_after_the_cursor_for_label_changes_and_deletions_only() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/history"))
            .and(query_param("startHistoryId", "1000"))
            .and(query_param("maxResults", "100"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(HISTORY_PAGE, "application/json"))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        let listing = client.list_history("1000", None).await.unwrap();

        assert_eq!(
            listing,
            HistoryListing::Page(HistoryPage {
                changes: vec![
                    label_change("m-1", &["UNREAD"], false),
                    label_change("m-2", &["INBOX"], false),
                    label_change("m-2", &["TRASH"], true),
                    MessageChange::Deleted { id: "m-3".to_string() },
                ],
                // The last page: the mailbox's current position.
                resume_cursor: "1050".to_string(),
                next_page_token: None,
            })
        );
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let types: Vec<String> = requests[0]
            .url
            .query_pairs()
            .filter(|(key, _)| key == "historyTypes")
            .map(|(_, value)| value.into_owned())
            .collect();
        assert_eq!(types, vec!["labelAdded", "labelRemoved", "messageDeleted"]);
        assert!(
            !requests[0].url.query_pairs().any(|(key, _)| key == "pageToken"),
            "no page token on the first page"
        );
    }

    #[tokio::test]
    async fn a_history_page_with_more_to_come_resumes_after_its_last_record() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/history"))
            .and(query_param("startHistoryId", "1000"))
            .and(query_param("pageToken", "a+b/c="))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"history":[{"id":"1001","messagesDeleted":[{"message":{"id":"m-1"}}]},
                               {"id":"1007","labelsAdded":[{"message":{"id":"m-2"},"labelIds":["UNREAD"]}]}],
                    "nextPageToken":"next/1","historyId":"1050"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        let HistoryListing::Page(page) = client.list_history("1000", Some("a+b/c=")).await.unwrap() else {
            panic!("expected a page");
        };

        assert_eq!(page.changes.len(), 2);
        assert_eq!(page.resume_cursor, "1007");
        assert_eq!(page.next_page_token.as_deref(), Some("next/1"));
    }

    #[tokio::test]
    async fn an_empty_history_answer_keeps_the_mailbox_position() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/history"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"historyId":"1000"}"#, "application/json"))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        assert_eq!(
            client.list_history("1000", None).await.unwrap(),
            HistoryListing::Page(HistoryPage {
                changes: vec![],
                resume_cursor: "1000".to_string(),
                next_page_token: None,
            })
        );
    }

    #[tokio::test]
    async fn a_start_history_id_gmail_no_longer_keeps_is_reported_as_expired() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/history"))
            .respond_with(ResponseTemplate::new(404).set_body_raw(
                r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND"}}"#,
                "application/json",
            ))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        assert_eq!(
            client.list_history("12", None).await.unwrap(),
            HistoryListing::CursorExpired
        );
    }

    #[tokio::test]
    async fn any_other_history_failure_is_an_error_not_an_expired_cursor() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/history"))
            .respond_with(ResponseTemplate::new(403).set_body_raw(
                r#"{"error":{"code":403,"message":"Insufficient Permission","status":"PERMISSION_DENIED"}}"#,
                "application/json",
            ))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        assert!(client.list_history("1000", None).await.is_err());
    }

    #[tokio::test]
    async fn the_history_cursor_is_the_profiles_history_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/profile"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"emailAddress":"me@example.com","messagesTotal":10,"threadsTotal":8,"historyId":"4711"}"#,
                "application/json",
            ))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        assert_eq!(client.history_cursor().await.unwrap().as_deref(), Some("4711"));
        assert_eq!(server.received_requests().await.unwrap().len(), 1, "the profile only");
    }

    #[tokio::test]
    async fn message_labels_are_read_in_one_minimal_batch() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let part = |i: usize, status: u16, json: &str| {
            format!(
                "--resp\r\nContent-Type: application/http\r\nContent-ID: <response-item{i}>\r\n\r\nHTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\r\n{json}\r\n"
            )
        };
        let body = format!(
            "{}{}{}--resp--\r\n",
            part(0, 200, r#"{"id":"m-1","threadId":"t-1","labelIds":["INBOX","UNREAD"]}"#),
            part(1, 404, r#"{"error":{"code":404}}"#),
            part(2, 429, r#"{"error":{"code":429}}"#),
        );
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/batch/gmail/v1"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "multipart/mixed; boundary=resp"))
            .mount(&server)
            .await;
        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let ids: Vec<String> = ["m-1", "gone", "throttled"].iter().map(|id| id.to_string()).collect();

        let labels = client.fetch_message_labels(&ids).await.unwrap();

        assert_eq!(
            labels.get("m-1"),
            Some(&RemoteLabels::Present(vec!["INBOX".to_string(), "UNREAD".to_string()]))
        );
        assert_eq!(labels.get("gone"), Some(&RemoteLabels::Missing));
        assert_eq!(labels.get("throttled"), None, "not checked, so not reported");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let sent = String::from_utf8_lossy(&requests[0].body).into_owned();
        assert!(
            sent.contains("GET /gmail/v1/users/me/messages/m-1?format=minimal HTTP/1.1"),
            "{sent}"
        );
        assert!(!sent.contains("format=full"), "{sent}");
    }

    #[test]
    fn mailbox_follows_the_spam_and_trash_labels() {
        // The spam reconciliation reads a message's current labels to learn
        // where the user moved it, so Spam and Trash must map to themselves.
        assert_eq!(mailbox_from_labels(&labels(&["SPAM"])), "spam");
        assert_eq!(mailbox_from_labels(&labels(&["TRASH"])), "trash");
        assert_eq!(mailbox_from_labels(&labels(&["TRASH", "SENT"])), "trash");
    }

    #[tokio::test]
    async fn locate_message_reads_the_current_labels() {
        use wiremock::matchers::{method, path, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/messages/m-1"))
            .and(query_param("format", "minimal"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"id":"m-1","threadId":"t-1","labelIds":["INBOX","CATEGORY_PERSONAL"]}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        let located = client.locate_message("m-1", None).await.unwrap().expect("located");
        assert_eq!(located.mailbox, "inbox");
        assert_eq!(located.id, "m-1", "a Gmail id survives a label change");
    }

    #[tokio::test]
    async fn locate_message_is_none_for_a_message_deleted_forever() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/users/me/messages/gone"))
            .respond_with(ResponseTemplate::new(404).set_body_raw(
                r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND"}}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = GmailClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        assert_eq!(client.locate_message("gone", None).await.unwrap(), None);
    }
}

#[cfg(test)]
mod batch_slotting_tests {
    use super::*;

    /// Build a well-formed sub-response part for `Content-ID: <response-item{i}>`.
    fn part(i: usize, status: u16, json: &str) -> String {
        format!(
            "\r\nContent-Type: application/http\r\nContent-ID: <response-item{i}>\r\n\r\nHTTP/1.1 {status} OK\r\nContent-Type: application/json\r\n\r\n{json}\r\n"
        )
    }

    fn envelope(parts: &[String]) -> String {
        let mut body = String::new();
        for p in parts {
            body.push_str("--bnd");
            body.push_str(p);
        }
        body.push_str("--bnd--\r\n");
        body
    }

    const QUOTA_403: &str = r#"{"error":{"code":403,"errors":[{"reason":"rateLimitExceeded"}]}}"#;
    const DENIED_403: &str = r#"{"error":{"code":403,"errors":[{"reason":"forbidden"}]}}"#;
    const MESSAGE: &str = r#"{"id":"m","threadId":"t","labelIds":["INBOX"],"snippet":"","internalDate":"1700000000000",
        "payload":{"mimeType":"text/plain","headers":[],"body":{"size":0}}}"#;

    #[test]
    fn a_403_about_the_quota_reads_as_rate_limited() {
        let body = envelope(&[part(0, 403, QUOTA_403), part(1, 403, DENIED_403)]);

        let slotted = slot_batch_parts(parse_batch_parts(&body, "bnd"), 2);

        assert!(matches!(slotted[0], Some(Err(429))), "{:?}", slotted[0]);
        assert!(matches!(slotted[1], Some(Err(403))), "{:?}", slotted[1]);
    }

    fn part_retrying_after(i: usize, seconds: u64) -> String {
        format!(
            "\r\nContent-Type: application/http\r\nContent-ID: <response-item{i}>\r\n\r\nHTTP/1.1 429 X\r\nRetry-After: {seconds}\r\n\r\n{{}}\r\n"
        )
    }

    #[test]
    fn the_wait_before_a_batch_retry_follows_the_longest_hint_of_its_parts() {
        const NOW: i64 = 1_753_366_000;
        let plan = |parts: &[String]| plan_batch_wait(&parse_batch_parts(&envelope(parts), "bnd"), 1_000, NOW);

        assert_eq!(plan(&[part(0, 200, "{}"), part(1, 503, "{}")]), RetryPlan::Wait(1_000));
        assert_eq!(
            plan(&[part_retrying_after(0, 5), part_retrying_after(1, 12)]),
            RetryPlan::Wait(12_000)
        );
        assert_eq!(
            plan(&[part_retrying_after(0, 5), part_retrying_after(1, 300)]),
            RetryPlan::GateUntil(NOW + 300)
        );
        // A part that is not retried has no say in how long the others wait.
        let denied =
            "\r\nContent-ID: <response-item0>\r\n\r\nHTTP/1.1 400 X\r\nRetry-After: 300\r\n\r\n{}\r\n".to_string();
        assert_eq!(plan(&[denied]), RetryPlan::Wait(1_000));
    }

    /// A chunk answering `first`, then `second` to anything sent after it, on an
    /// account of its own: a rate-limit gate outlives the mock server, and the
    /// next test may get the same port.
    async fn gmail_batching(first: String, second: String) -> (wiremock::MockServer, GmailClient, String) {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        static NEXT_ACCOUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

        let answer = |body: String| ResponseTemplate::new(200).set_body_raw(body, "multipart/mixed; boundary=bnd");
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(answer(first))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(answer(second))
            .mount(&server)
            .await;
        let account = format!(
            "batch-test-{}",
            NEXT_ACCOUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let client = GmailClient::new("tok".into(), None, None, Some(account.clone())).with_base_url(server.uri());
        (server, client, account)
    }

    #[tokio::test]
    async fn a_part_that_failed_transiently_is_fetched_again() {
        for failed in [part(1, 503, "{}"), part(1, 403, QUOTA_403)] {
            let (server, client, _) = gmail_batching(
                envelope(&[part(0, 200, MESSAGE), failed]),
                envelope(&[part(0, 200, MESSAGE)]),
            )
            .await;

            let results = provider::EmailProvider::batch_get_messages(&client, &["m-1", "m-2"])
                .await
                .expect("batch");

            assert!(results.iter().all(Result::is_ok), "{results:?}");
            assert_eq!(server.received_requests().await.unwrap().len(), 2);
        }
    }

    #[tokio::test]
    async fn a_part_that_failed_for_good_is_not_fetched_again() {
        let (server, client, _) = gmail_batching(envelope(&[part(0, 403, DENIED_403)]), String::new()).await;

        let results = provider::EmailProvider::batch_get_messages(&client, &["m-1"])
            .await
            .expect("batch");

        assert!(results[0].is_err());
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    /// Every retry inside the provider's window is charged against the quota
    /// it says is exhausted.
    #[tokio::test]
    async fn a_part_told_to_wait_for_minutes_pauses_the_account_instead_of_retrying() {
        let (server, client, account) = gmail_batching(envelope(&[part_retrying_after(0, 600)]), String::new()).await;

        let results = tokio::time::timeout(
            Duration::from_secs(5),
            provider::EmailProvider::batch_get_messages(&client, &["m-1"]),
        )
        .await
        .expect("must not sleep through the backoff ladder")
        .expect("batch");

        assert!(results[0].is_err());
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        assert!(rate_limit_gate_until(&account, crate::services::clock::now_secs()).is_some());
    }

    /// The extra pause before an account's next batch doubles from 1 s to at
    /// most 8 s while batches meet the per-user rate limit, and halves away
    /// while they do not.
    #[test]
    fn the_pause_between_batches_grows_on_a_rate_limit_and_eases_off_without_one() {
        let cases = [
            (0, true, 1_000),
            (1_000, true, 2_000),
            (4_000, true, 8_000),
            (8_000, true, 8_000),
            (8_000, false, 4_000),
            (2_000, false, 1_000),
            (1_000, false, 0),
            (0, false, 0),
        ];
        for (current, rate_limited, next) in cases {
            assert_eq!(
                next_batch_slowdown_ms(current, rate_limited),
                next,
                "from {current} ms, rate limited: {rate_limited}"
            );
        }
    }

    /// Retrying the limited parts alone left the pace of the next batches
    /// unchanged: a first sync of a large mailbox kept a quarter of its
    /// requests answered 429 for over an hour.
    #[tokio::test]
    async fn a_batch_that_meets_the_rate_limit_slows_the_accounts_next_batch() {
        let (_server, client, account) = gmail_batching(
            envelope(&[part(0, 200, MESSAGE), part(1, 429, "{}")]),
            envelope(&[part(0, 200, MESSAGE)]),
        )
        .await;

        provider::EmailProvider::batch_get_messages(&client, &["m-1", "m-2"])
            .await
            .expect("batch");

        assert_eq!(batch_slowdown_ms(&account), 1_000);
    }

    #[tokio::test]
    async fn a_failure_other_than_the_rate_limit_does_not_slow_the_account() {
        let (_server, client, account) = gmail_batching(
            envelope(&[part(0, 200, MESSAGE), part(1, 503, "{}")]),
            envelope(&[part(0, 200, MESSAGE)]),
        )
        .await;

        provider::EmailProvider::batch_get_messages(&client, &["m-1", "m-2"])
            .await
            .expect("batch");

        assert_eq!(batch_slowdown_ms(&account), 0);
    }

    #[tokio::test]
    async fn a_slowed_account_waits_before_its_next_batch() {
        let (_server, client, account) = gmail_batching(envelope(&[part(0, 200, MESSAGE)]), String::new()).await;
        record_batch_rate_limit(&account, true);

        let started = std::time::Instant::now();
        provider::EmailProvider::batch_get_messages(&client, &["m-1"])
            .await
            .expect("batch");

        assert!(
            started.elapsed() >= Duration::from_millis(1_000),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(batch_slowdown_ms(&account), 0, "a clean batch eases the pause");
    }

    /// The request labels every sub-request `Content-ID: <item{i}>` and Gmail
    /// echoes it back as `<response-item{i}>`. Until this was read, results were
    /// slotted by their position in the response.
    #[test]
    fn parse_reports_the_content_id_index_of_each_part() {
        let body = envelope(&[part(0, 200, r#"{"id":"a"}"#), part(1, 200, r#"{"id":"b"}"#)]);

        let parsed = parse_batch_parts(&body, "bnd");

        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].index, Some(0));
        assert_eq!(parsed[1].index, Some(1));
    }

    /// Nothing in the multipart spec promises response order matches request
    /// order. Positional slotting silently assumed it.
    #[test]
    fn parts_returned_out_of_order_keep_their_own_index() {
        let body = envelope(&[part(1, 200, r#"{"id":"b"}"#), part(0, 200, r#"{"id":"a"}"#)]);

        let parsed = parse_batch_parts(&body, "bnd");

        assert_eq!(parsed[0].index, Some(1));
        assert_eq!(parsed[1].index, Some(0));
    }

    /// The corruption this prevents: one part missing shifted every later
    /// result by one, so message B's body was stored under message A's id.
    #[test]
    fn a_missing_part_does_not_shift_the_others_onto_the_wrong_ids() {
        // The server answered items 0 and 2; item 1 never came back.
        let body = envelope(&[part(0, 200, r#"{"id":"a"}"#), part(2, 200, r#"{"id":"c"}"#)]);

        let slotted = slot_batch_parts(parse_batch_parts(&body, "bnd"), 3);

        assert!(matches!(slotted[0], Some(Ok(ref j)) if j.contains("\"a\"")));
        assert!(slotted[1].is_none(), "the unanswered slot must stay empty");
        assert!(
            matches!(slotted[2], Some(Ok(ref j)) if j.contains("\"c\"")),
            "the third message must keep its own id, not inherit the second's slot"
        );
    }

    /// A part whose index is beyond the request must never index out of bounds
    /// — the old code would have panicked.
    #[test]
    fn an_out_of_range_index_is_dropped_rather_than_panicking() {
        let body = envelope(&[part(0, 200, r#"{"id":"a"}"#), part(99, 200, r#"{"id":"x"}"#)]);

        let slotted = slot_batch_parts(parse_batch_parts(&body, "bnd"), 2);

        assert_eq!(slotted.len(), 2);
        assert!(slotted[0].is_some());
        assert!(slotted[1].is_none());
    }

    /// Without a Content-ID there is nothing to slot by, so position is the only
    /// option left — safe here because the count matches the request.
    #[test]
    fn parts_without_a_content_id_fall_back_to_position() {
        let no_id = |json: &str| {
            format!("\r\nContent-Type: application/http\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{json}\r\n")
        };
        let body = envelope(&[no_id(r#"{"id":"a"}"#), no_id(r#"{"id":"b"}"#)]);

        let parsed = parse_batch_parts(&body, "bnd");
        assert_eq!(parsed[0].index, None);

        let slotted = slot_batch_parts(parsed, 2);
        assert!(matches!(slotted[0], Some(Ok(ref j)) if j.contains("\"a\"")));
        assert!(matches!(slotted[1], Some(Ok(ref j)) if j.contains("\"b\"")));
    }

    #[test]
    fn a_non_2xx_sub_response_is_slotted_as_its_status() {
        let body = envelope(&[part(0, 200, r#"{"id":"a"}"#), part(1, 429, r#"{"error":"slow"}"#)]);

        let slotted = slot_batch_parts(parse_batch_parts(&body, "bnd"), 2);

        assert!(matches!(slotted[1], Some(Err(429))));
    }

    #[tokio::test]
    async fn gmail_sends_raw_mime() {
        use wiremock::matchers::{body_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let mime = b"From: me@example.com\r\n\r\nhello";
        Mock::given(method("POST"))
            .and(path("/users/me/messages/send"))
            .and(body_json(serde_json::json!({ "raw": base64_url_encode(mime) })))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": "m1" })))
            .expect(1)
            .mount(&server)
            .await;

        let client =
            GmailClient::new("tok".into(), None, None, Some("test-raw-mime".into())).with_base_url(server.uri());
        EmailProvider::send_raw_mime(&client, mime).await.expect("sent");
    }

    #[tokio::test]
    async fn gmail_raw_mime_failure_is_a_sync_error() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/users/me/messages/send"))
            .respond_with(ResponseTemplate::new(403).set_body_string("denied"))
            .mount(&server)
            .await;

        let client =
            GmailClient::new("tok".into(), None, None, Some("test-raw-mime-err".into())).with_base_url(server.uri());
        let err = EmailProvider::send_raw_mime(&client, b"x").await.expect_err("refused");
        assert!(matches!(err, AppError::SyncError(_)), "{err}");
    }
}
