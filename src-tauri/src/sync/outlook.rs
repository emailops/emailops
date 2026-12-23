//! Microsoft Graph (Outlook / Office 365) email provider.
//!
//! Mirrors the Gmail provider's responsibilities against Microsoft Graph v1.0
//! so the rest of the app can treat Outlook accounts the same way:
//!   - OAuth access token held in an interior-mutable mutex so the client can
//!     transparently refresh on a mid-sync 401 without requiring `&mut self`.
//!   - Sync paths return `(Email, EmailCategory, Vec<AttachmentInfo>)` matching
//!     the shape services/emails.rs expects.
//!   - Retryable transport errors and HTTP 429 / 5xx responses are retried with
//!     exponential backoff and the provider emits `app-log` warnings for
//!     visibility.
//!
//! Differences from Gmail worth flagging:
//!   - Graph does not expose Gmail-style category labels (primary / social /
//!     promotions / updates / forums). We instead map `inferenceClassification`
//!     (`focused` | `other`) to Primary / Updates so the existing UI filters
//!     keep working. The `label_filter` parameter on `list_messages` is
//!     ignored — it is a Gmail query fragment that would not apply here.
//!   - Sending uses `/me/sendMail` with a JSON message (no raw MIME). Replies
//!     use `/me/messages/{id}/reply` which preserves threading automatically.
//!   - Attachments under 3 MB arrive inline as base64 `contentBytes`; larger
//!     ones only surface as metadata and are fetched on demand via
//!     `/attachments/{id}/$value`.

use crate::services::app_handle::AppHandle;
use async_trait::async_trait;
use reqwest::{Client, Response, StatusCode};
use serde::Deserialize;
use std::time::Duration;
#[cfg(feature = "desktop")]
use tauri::Emitter;
use tokio::time::sleep;

use crate::models::error::{AppError, Result};
use crate::models::{AppLogEvent, Email};
use crate::sync::http_retry::RetryPolicy;
use crate::sync::outlook_payload::{self, OutlookSendParams};
use crate::sync::outlook_upload::{self, AttachmentPlan, AttachmentRoute, EncodedContent, UPLOAD_CHUNK_SIZE};
use crate::sync::provider::{self, AttachmentInfo, EmailBody, EmailCategory, EmailProvider, MessageRef};

pub use crate::sync::provider::EmailAttachment;

pub(crate) const GRAPH_API_BASE: &str = "https://graph.microsoft.com/v1.0";
const MAX_RETRIES: u32 = 5;
const INITIAL_BACKOFF_MS: u64 = 1_000;
const MAX_BACKOFF_MS: u64 = 30_000;

/// Fields fetched on the single-message get so we can build a full `Email`
/// without a second round-trip. List queries use their own, much narrower
/// projection ([`GraphMessageRef`]).
///
/// `internetMessageHeaders` is the only way to get RFC 5322 headers out of
/// Graph, and Graph omits the property entirely unless it is explicitly
/// selected — unlike Gmail and IMAP, where the headers already arrive with the
/// message. It is requested only on the single-message get (this constant's one
/// caller), never on list queries, because it is bulky.
///
/// Graph caps the returned header list (~256 entries) and some tenants omit it
/// altogether. That is why an absent header set must degrade to `Unknown`
/// rather than to a confident `Clean`.
/// Graph caps one `$batch` at 20 sub-requests, which is also the sync loop's
/// chunk size — kept as its own constant so the two can move independently.
const GRAPH_BATCH_LIMIT: usize = 20;

/// Pages read of one message's attachment listing.
const MAX_ATTACHMENT_PAGES: usize = 50;

const MESSAGE_SELECT_FIELDS: &str = "id,conversationId,internetMessageId,subject,bodyPreview,\
    body,from,toRecipients,ccRecipients,receivedDateTime,isRead,hasAttachments,inferenceClassification,\
    internetMessageHeaders,flag";

// ── Deserialization types ─────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct GraphUser {
    #[serde(rename = "userPrincipalName")]
    user_principal_name: Option<String>,
    mail: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

const MAX_PAGINATION_PAGES: usize = 500;

/// Verify that a pagination URL (`@odata.nextLink` / `page_token`) shares the
/// exact scheme, host, and port of `base_url` and carries no embedded
/// credentials, so an untrusted link can never redirect our `Authorization:
/// Bearer` header to an attacker origin.
pub(crate) fn validate_same_origin(base_url: &str, candidate: &str, context: &str) -> Result<String> {
    let base = reqwest::Url::parse(base_url)
        .map_err(|e| AppError::SyncError(format!("Invalid Outlook base URL ({context}): {e}")))?;
    let next = reqwest::Url::parse(candidate)
        .map_err(|e| AppError::SyncError(format!("Invalid Outlook pagination URL ({context}): {e}")))?;
    if !next.username().is_empty() || next.password().is_some() {
        return Err(AppError::SyncError(format!(
            "Outlook returned a pagination link with embedded credentials ({context})"
        )));
    }
    if next.origin() != base.origin() {
        return Err(AppError::SyncError(format!(
            "Outlook returned an off-origin pagination link ({context})"
        )));
    }
    Ok(candidate.to_string())
}

#[derive(Debug, Deserialize)]
struct GraphMessageList {
    value: Vec<GraphMessageRef>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphMessageRef {
    id: String,
    #[serde(rename = "conversationId")]
    conversation_id: Option<String>,
}

/// Drafts-folder listing: full `Message` resources (with body + recipients),
/// unlike [`GraphMessageList`] which carries only lightweight refs.
#[derive(Debug, Deserialize)]
struct GraphMessageDraftList {
    value: Vec<GraphMessage>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphMessage {
    id: String,
    /// The version of the message. Feeds the draft pull's change tokens.
    #[serde(rename = "changeKey")]
    change_key: Option<String>,
    #[serde(rename = "conversationId")]
    conversation_id: Option<String>,
    #[serde(rename = "internetMessageId")]
    internet_message_id: Option<String>,
    subject: Option<String>,
    #[serde(rename = "bodyPreview")]
    body_preview: Option<String>,
    body: Option<GraphBody>,
    from: Option<GraphRecipientWrapper>,
    #[serde(rename = "toRecipients")]
    to_recipients: Option<Vec<GraphRecipientWrapper>>,
    #[serde(rename = "ccRecipients")]
    cc_recipients: Option<Vec<GraphRecipientWrapper>>,
    /// Only a draft or a sent copy has any.
    #[serde(rename = "bccRecipients", default)]
    bcc_recipients: Option<Vec<GraphRecipientWrapper>>,
    #[serde(rename = "receivedDateTime")]
    received_date_time: Option<String>,
    #[serde(rename = "isRead")]
    is_read: Option<bool>,
    #[serde(rename = "hasAttachments")]
    has_attachments: Option<bool>,
    #[serde(rename = "inferenceClassification")]
    inference_classification: Option<String>,
    /// Only present when `internetMessageHeaders` is in `$select`, and even
    /// then some tenants withhold it.
    #[serde(rename = "internetMessageHeaders")]
    internet_message_headers: Option<Vec<GraphHeader>>,
    /// The follow-up flag — Outlook's star.
    flag: Option<GraphFlag>,
}

#[derive(Debug, Deserialize)]
struct GraphFlag {
    #[serde(rename = "flagStatus")]
    flag_status: Option<String>,
}

/// Outlook's "flagged" is the star; `complete` (a finished follow-up) and
/// `notFlagged` are not.
fn graph_flag_is_starred(flag_status: Option<&str>) -> bool {
    flag_status == Some("flagged")
}

#[derive(Debug, Deserialize)]
struct GraphHeader {
    name: Option<String>,
    value: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphBody {
    #[serde(rename = "contentType")]
    content_type: Option<String>,
    content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphRecipientWrapper {
    #[serde(rename = "emailAddress")]
    email_address: Option<GraphEmailAddress>,
}

#[derive(Debug, Deserialize, Clone)]
struct GraphEmailAddress {
    name: Option<String>,
    address: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphAttachmentList {
    value: Vec<GraphAttachment>,
    #[serde(rename = "@odata.nextLink", default)]
    next_link: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphAttachment {
    id: String,
    name: Option<String>,
    #[serde(rename = "contentType")]
    content_type: Option<String>,
    size: Option<i64>,
    #[serde(rename = "@odata.type")]
    odata_type: Option<String>,
    #[serde(rename = "contentBytes")]
    content_bytes: Option<String>,
    /// Set for inline images referenced from the HTML body via `cid:<value>`.
    /// Graph strips the angle brackets, e.g. body says `cid:abc` and this
    /// field returns `"abc"`.
    #[serde(rename = "contentId")]
    content_id: Option<String>,
}

/// Pure: whether `msg` is known to have no attachments, so listing them can be
/// skipped. `hasAttachments` leaves out inline attachments, so `false` only
/// settles it for a body that references none.
fn has_no_attachments(msg: &GraphMessage) -> bool {
    let references_inline = msg
        .body
        .as_ref()
        .and_then(|body| body.content.as_deref())
        .is_some_and(crate::util::html::has_cid_url);
    msg.has_attachments == Some(false) && !references_inline
}

#[derive(Debug)]
struct GraphInlineImage {
    attachment_id: String,
    content_id: String,
    mime_type: String,
    size: i64,
    /// Base64. `None` for a large file, which Graph lists without its bytes.
    data: Option<String>,
}

/// What a message's attachment listing holds.
#[derive(Debug, Default)]
struct GraphAttachments {
    /// Every fileAttachment (inline or not), to be saved to
    /// `email_attachment_meta` and shown in the UI.
    files: Vec<AttachmentInfo>,
    /// The attachments with a `contentId`, so `cid:` references in the HTML
    /// body can be substituted with data URIs.
    inline_images: Vec<GraphInlineImage>,
    /// Names of the attachments that are not files (referenceAttachment,
    /// itemAttachment): there are no bytes to download for them.
    unsupported: Vec<String>,
    /// Why the pages after the ones read here are missing, if any are.
    cut_short: Option<AppError>,
}

#[derive(Debug, Deserialize)]
struct GraphErrorEnvelope {
    error: Option<GraphError>,
}

#[derive(Debug, Deserialize)]
struct GraphError {
    code: Option<String>,
    message: Option<String>,
}

// ── Client ────────────────────────────────────────────────────────────────────

pub struct OutlookClient {
    client: Client,
    access_token: std::sync::Mutex<String>,
    refresh_token: std::sync::Mutex<Option<String>>,
    app: Option<AppHandle>,
    account_id: Option<String>,
    /// Base URL for the Microsoft Graph API. Defaults to [`GRAPH_API_BASE`];
    /// override via [`OutlookClient::with_base_url`] in tests so the client
    /// can be pointed at a `MockProviderServer` (see `sync::mock`).
    base_url: String,
}

impl OutlookClient {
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
            base_url: GRAPH_API_BASE.to_string(),
        }
    }

    /// Override the Graph API base URL. Production code never calls this —
    /// the `MockProviderServer` test harness uses it to redirect HTTP traffic
    /// at a `wiremock` instance loaded from a recorded cassette.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Refresh access token on a transparent mid-sync 401 via per-account
    /// singleflight, updating both access and rotated refresh tokens in place.
    async fn refresh_access_token(&self) -> Result<()> {
        let Some(account_id) = &self.account_id else {
            return Err(AppError::AuthError(
                "Outlook token refresh failed: account ID unknown.".to_string(),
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
                "Outlook session expired and no refresh token is stored. Please re-authenticate.".to_string(),
            ));
        }
        let mut new_tokens = crate::services::accounts::refresh_oauth_tokens_singleflight(
            account_id,
            "outlook",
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

    // ── Profile ──────────────────────────────────────────────────────────────

    pub async fn get_profile(&self) -> Result<(String, String)> {
        let url = format!("{}/me", self.base_url);
        let response = self.send_get_with_retry(&url, "get profile").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to get profile: {}", error_text)));
        }
        let user: GraphUser = response.json().await?;
        // Work/school tenants use `mail`; personal accounts sometimes only
        // populate `userPrincipalName`. Prefer whichever is present.
        let email = user
            .mail
            .clone()
            .or(user.user_principal_name.clone())
            .ok_or_else(|| AppError::SyncError("Graph profile missing email address".to_string()))?;
        let name = user.display_name.clone().unwrap_or_else(|| email.clone());
        Ok((email, name))
    }

    // ── List messages ────────────────────────────────────────────────────────

    /// Graph equivalent of Gmail's `list_messages`. Timestamps are applied as
    /// `$filter=receivedDateTime ge/le <iso8601>`. `label_filter` is ignored
    /// (Gmail-only query syntax). Paginates via `@odata.nextLink`.
    async fn list_messages(
        &self,
        max_results: u32,
        page_token: Option<&str>,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
        _label_filter: Option<&str>,
    ) -> Result<(Vec<GraphMessageRef>, Option<String>)> {
        // When a page_token is present it IS a full next_link URL returned by
        // the previous page — validate it stays on `self.base_url`'s origin so
        // Bearer credentials are never sent off-origin.
        let url = match page_token {
            Some(token) => validate_same_origin(&self.base_url, token, "list messages")?,
            None => build_inbox_list_url(&self.base_url, max_results, after_timestamp, before_timestamp),
        };

        let response = self.send_get_with_retry(&url, "list messages").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to list messages: {}", error_text)));
        }
        let list: GraphMessageList = response.json().await?;
        let next_link = match list.next_link.filter(|l| !l.is_empty()) {
            Some(link) => Some(validate_same_origin(&self.base_url, &link, "list messages")?),
            None => None,
        };
        Ok((list.value, next_link))
    }

    // ── Get message ──────────────────────────────────────────────────────────

    pub async fn get_message(&self, message_id: &str) -> Result<(Email, EmailCategory, Vec<AttachmentInfo>)> {
        let url = format!(
            "{}/me/messages/{}?$select={}",
            self.base_url,
            urlencoding::encode(message_id),
            MESSAGE_SELECT_FIELDS
        );
        let response = self.send_get_with_retry(&url, "get message").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to get message: {}", error_text)));
        }
        let msg: GraphMessage = response.json().await?;
        self.finalize_message(msg).await
    }

    /// Turn a fetched `GraphMessage` into a stored email: attachments, parse,
    /// and inline-image substitution. Shared by the single-message path and the
    /// `$batch` path so both produce identical rows.
    /// One message that panics here is an error for that message only; the
    /// sync skips it and carries on (see `util::panic_guard`).
    async fn finalize_message(&self, msg: GraphMessage) -> Result<(Email, EmailCategory, Vec<AttachmentInfo>)> {
        let what = format!("Reading Outlook message {}", msg.id);
        crate::util::panic_guard::run_isolated(&what, self.finalize_message_unguarded(msg)).await
    }

    async fn finalize_message_unguarded(
        &self,
        msg: GraphMessage,
    ) -> Result<(Email, EmailCategory, Vec<AttachmentInfo>)> {
        // Only skip the attachments call when Graph explicitly reports `false`
        // and the body references no inline image. Some Outlook mailboxes
        // return `hasAttachments` as `null` even when attachments exist;
        // defaulting that to "no attachments" silently drops them from the UI.
        // `list_attachments` is cheap and returns empty when there really are
        // none.
        let GraphAttachments {
            files: attachments,
            inline_images,
            cut_short,
            ..
        } = if has_no_attachments(&msg) {
            GraphAttachments::default()
        } else {
            match self.list_attachments(&msg.id).await {
                Ok(found) => found,
                // Transient failures (transport, auth expiry, 429 throttling,
                // 5xx server outages) MUST propagate so the message is retried
                // on the next sync pass instead of being persisted permanently
                // without its attachments or inline `cid:` images. Item-level
                // permanent refusals (e.g. 403/404) still fall back to empty
                // so the message itself is not lost.
                Err(e) if is_transient_attachment_error(&e) => return Err(e),
                Err(e) => {
                    self.log(&format!("Graph: could not list attachments for {}: {e}", msg.id));
                    GraphAttachments::default()
                }
            }
        };

        if let Some(e) = cut_short {
            self.log(&format!(
                "Graph: only part of the attachments of {} listed: {e}",
                msg.id
            ));
        }

        let message_id = msg.id.clone();
        let (mut email, category) = parse_message(msg);

        // Replace `cid:<id>` references in the HTML body with data URIs so
        // inline images render in the WebView. Outlook's HTML bodies reference
        // attached images by content-id (e.g. <img src="cid:abc"/>); without
        // this substitution they show as broken images.
        for image in inline_images {
            if !crate::util::html::references_content_id(&email.body, &image.content_id) {
                continue;
            }
            // The largest image that, as base64, still fits in the body.
            let room = crate::util::html::MAX_INLINED_BODY_BYTES.saturating_sub(email.body.len()) / 4 * 3;
            let data = match image.data {
                Some(data) => data,
                None if image.size > room as i64 => continue,
                None => match self.fetch_inline_image(&message_id, &image.attachment_id, room).await {
                    Ok(None) => {
                        self.log(&format!(
                            "Graph: an inline image of {message_id} is larger than listed and does not fit"
                        ));
                        continue;
                    }
                    Ok(Some(bytes)) => {
                        use base64::{engine::general_purpose::STANDARD, Engine};
                        STANDARD.encode(bytes)
                    }
                    // A 500 is about this image and not worth a retry (see
                    // `is_retryable_graph_status`): the message goes in without
                    // it, and opening it asks for the image again.
                    Err(e) if is_transient_attachment_error(&e) && !e.to_string().contains("HTTP 500") => {
                        return Err(e)
                    }
                    Err(e) => {
                        self.log(&format!("Graph: could not get an inline image of {message_id}: {e}"));
                        continue;
                    }
                },
            };
            let data_uri = crate::util::html::image_data_uri(&image.mime_type, &data);
            email.body = crate::util::html::replace_cid_reference(&email.body, &image.content_id, &data_uri);
        }

        Ok((email, category, attachments))
    }

    async fn list_attachments(&self, message_id: &str) -> Result<GraphAttachments> {
        // Don't use `$select` here: `contentBytes` and `contentId` live on the
        // derived type `microsoft.graph.fileAttachment`, not on the base
        // `microsoft.graph.attachment`, so Graph returns HTTP 400 when they
        // are named in `$select` against the base resource. The full payload
        // is small enough — Graph already omits `contentBytes` for files
        // larger than ~3 MB by default.
        let mut listed = Vec::new();
        let mut next_url = Some(format!(
            "{}/me/messages/{}/attachments",
            self.base_url,
            urlencoding::encode(message_id),
        ));
        let mut cut_short = None;
        let mut seen_urls = std::collections::HashSet::new();
        for _ in 0..MAX_ATTACHMENT_PAGES {
            let Some(url) = next_url.take() else { break };
            if !seen_urls.insert(url.clone()) {
                cut_short = Some(AppError::SyncError("The attachment list repeats a page".to_string()));
                break;
            }
            let response = match self.send_get_with_retry(&url, "list attachments").await {
                Ok(response) => response,
                Err(e) if seen_urls.len() > 1 && !is_transient_attachment_error(&e) => {
                    cut_short = Some(e);
                    break;
                }
                Err(e) => return Err(e),
            };
            let list: GraphAttachmentList = response.json().await?;
            listed.extend(list.value);
            match self.next_attachment_page(list.next_link) {
                Ok(next) => next_url = next,
                Err(e) => cut_short = Some(e),
            }
        }
        if next_url.is_some() {
            cut_short = Some(AppError::SyncError(
                "The attachment list has too many pages".to_string(),
            ));
        }
        let mut found = GraphAttachments {
            cut_short,
            ..Default::default()
        };
        for att in listed {
            // Skip non-file attachments (referenceAttachment, itemAttachment).
            // We only know how to download bytes for fileAttachment.
            let is_file = att
                .odata_type
                .as_deref()
                .map(|t| t.eq_ignore_ascii_case("#microsoft.graph.fileAttachment"))
                .unwrap_or(false);
            if !is_file {
                found
                    .unsupported
                    .push(att.name.unwrap_or_else(|| "attachment".to_string()));
                continue;
            }
            let mime_type = att
                .content_type
                .clone()
                .unwrap_or_else(|| "application/octet-stream".to_string());

            // We rely on the presence of `contentId` (not the `isInline` flag,
            // which Outlook sets unreliably for paperclip attachments).
            let content_id = crate::util::html::trim_content_id(att.content_id.as_deref().unwrap_or_default());
            if !content_id.is_empty() {
                found.inline_images.push(GraphInlineImage {
                    attachment_id: att.id.clone(),
                    content_id: content_id.to_string(),
                    mime_type: mime_type.clone(),
                    size: att.size.unwrap_or(0),
                    data: att.content_bytes.clone().filter(|bytes| !bytes.is_empty()),
                });
            }

            // Don't filter on `isInline`. Microsoft Graph marks many real
            // paperclip attachments as inline (especially for items sent from
            // Outlook desktop/OWA), so filtering here silently drops them.
            // Inline images embedded in the body are still listed as
            // attachments so users can download the original file if they want.
            found.files.push(AttachmentInfo {
                attachment_id: att.id,
                filename: att.name.unwrap_or_else(|| "attachment".to_string()),
                mime_type,
                size: att.size.unwrap_or(0),
                inline_data: att.content_bytes, // None for large attachments; caller fetches on demand
            });
        }
        Ok(found)
    }

    // ── Send ─────────────────────────────────────────────────────────────────

    pub async fn send_reply(
        &self,
        _from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        item_id: &str,
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        // Graph's `/reply` endpoint auto-preserves subject prefix, In-Reply-To,
        // References, and (with the `comment` form) the quoted thread history.
        //
        // It addresses the parent by *item id* — the opaque `AQMkAD…` handle we
        // store as `emails.id`. Passing `internetMessageId` (`<abc@host>`) here
        // is not a slower path, it is a different resource: Graph rejects it,
        // and it is `NULL` on many rows besides, which turned a perfectly
        // replyable message into a hard error before it reached the network.
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err(AppError::InvalidInput(
                "send_reply requires the Graph item id of the message being answered".to_string(),
            ));
        }

        let outgoing = outgoing_attachments(body, attachments);
        let plan = plan_outgoing(&outgoing)?;
        if !plan.single_request {
            // Too much for one request: a reply draft, filled, then sent.
            let bare = body_without_inline_images(body);
            let payload = outlook_payload::build_reply_payload(&OutlookSendParams {
                to_emails,
                cc_emails,
                bcc_emails,
                subject,
                body: &bare,
                attachments: &[],
            });
            let url = format!(
                "{}/me/messages/{}/createReply",
                self.base_url,
                urlencoding::encode(item_id)
            );
            let draft_id = self.create_message(&url, &payload, "create reply draft").await?;
            return self.fill_and_send(&draft_id, &outgoing, &plan).await;
        }

        let payload =
            crate::sync::outlook_payload::build_reply_payload(&crate::sync::outlook_payload::OutlookSendParams {
                to_emails,
                cc_emails,
                bcc_emails,
                subject,
                body,
                attachments,
            });
        let url = format!("{}/me/messages/{}/reply", self.base_url, urlencoding::encode(item_id),);
        let response = self.send_post_json_no_resend(&url, &payload, "send reply").await?;
        // /reply returns 202 Accepted with no body on success — Graph reports
        // nothing about the created Sent message, so the meta stays empty and
        // the optimistic local row is reconciled heuristically at sync time.
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to send reply: {}", error_text)));
        }
        Ok(crate::sync::provider::SentMessageMeta::default())
    }

    pub async fn send_new_email(
        &self,
        _from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        let outgoing = outgoing_attachments(body, attachments);
        let plan = plan_outgoing(&outgoing)?;
        if !plan.single_request {
            // Too much for one request: a draft, filled, then sent.
            let draft_id = self
                .create_bare_draft(to_emails, cc_emails, bcc_emails, subject, body, "create draft to send")
                .await?;
            return self.fill_and_send(&draft_id, &outgoing, &plan).await;
        }

        let payload =
            crate::sync::outlook_payload::build_send_mail_payload(&crate::sync::outlook_payload::OutlookSendParams {
                to_emails,
                cc_emails,
                bcc_emails,
                subject,
                body,
                attachments,
            });

        let url = format!("{}/me/sendMail", self.base_url);
        let response = self.send_post_json_no_resend(&url, &payload, "send new email").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to send email: {}", error_text)));
        }
        // /sendMail returns 202 Accepted with no body — no meta available.
        Ok(crate::sync::provider::SentMessageMeta::default())
    }

    /// Send an already-built MIME message: Graph takes it as base64 text on
    /// `/me/sendMail` and answers 202. Never resent after the request left.
    pub async fn send_raw_mime(&self, mime: &[u8]) -> Result<()> {
        use base64::Engine as _;
        let body = base64::engine::general_purpose::STANDARD.encode(mime);
        let url = format!("{}/me/sendMail", self.base_url);
        self.send_request_with_policy("send raw mime", RetryPolicy::NoRetryAfterSend, |client, token| {
            client
                .post(&url)
                .bearer_auth(token)
                .header(reqwest::header::CONTENT_TYPE, "text/plain")
                .body(body.clone())
        })
        .await?;
        Ok(())
    }

    // ── Drafts ───────────────────────────────────────────────────────────────

    pub async fn create_draft(
        &self,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<String> {
        let outgoing = outgoing_attachments(body, attachments);
        let plan = plan_outgoing(&outgoing)?;
        if !plan.single_request {
            let draft_id = self
                .create_bare_draft(to_emails, cc_emails, bcc_emails, subject, body, "create draft")
                .await?;
            // A draft that could not be filled is not recorded by the caller,
            // which would create another one on the next save: remove it.
            if let Err(e) = self.add_attachments(&draft_id, &outgoing, &plan).await {
                self.discard_draft(&draft_id).await;
                return Err(e);
            }
            return Ok(draft_id);
        }

        let payload =
            crate::sync::outlook_payload::build_draft_payload(&crate::sync::outlook_payload::OutlookSendParams {
                to_emails,
                cc_emails,
                bcc_emails,
                subject,
                body,
                attachments,
            });
        // POST to /me/messages creates the message as a draft.
        let url = format!("{}/me/messages", self.base_url);
        let response = self.send_post_json_no_resend(&url, &payload, "create draft").await?;
        let msg: GraphMessage = response.json().await?;
        Ok(msg.id)
    }

    pub async fn update_draft(
        &self,
        provider_draft_id: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<String> {
        let outgoing = outgoing_attachments(body, attachments);
        let plan = plan_outgoing(&outgoing)?;
        // The text goes in the update, and the draft's attachments are replaced
        // one by one after it, whatever their size: `attachments` is not a
        // property Graph documents for this PATCH, and a payload without any
        // would leave at the provider a file removed here.
        let bare = body_without_inline_images(body);
        let payload =
            crate::sync::outlook_payload::build_draft_payload(&crate::sync::outlook_payload::OutlookSendParams {
                to_emails,
                cc_emails,
                bcc_emails,
                subject,
                body: &bare,
                attachments: &[],
            });
        let url = format!(
            "{}/me/messages/{}",
            self.base_url,
            urlencoding::encode(provider_draft_id)
        );
        let response = self
            .send_request_with_retry("update draft", |client, token| {
                client.patch(&url).bearer_auth(token).json(&payload)
            })
            .await?;
        let msg: GraphMessage = response.json().await?;
        // Snapshot the existing server attachment IDs, upload all replacement
        // attachments first, and only remove the old IDs once every upload
        // succeeds — so a failed upload never leaves the server draft stripped
        // of its previous files.
        let existing_ids = self.list_draft_attachment_ids(&msg.id).await?;
        self.add_attachments(&msg.id, &outgoing, &plan).await?;
        self.delete_attachment_ids(&msg.id, &existing_ids).await?;
        Ok(msg.id)
    }

    // ── Attachments that do not fit in one request ───────────────────────────
    //
    // Graph takes an attachment inline only under 3 MB and a request only up to
    // about 4 MB (see `outlook_upload`). Past that the message has to exist as
    // a draft first; each attachment is then added to it on its own — a small
    // one with one POST, a large one through an upload session — and the draft
    // is sent.

    /// `POST` a message payload that creates a draft and return the draft's id.
    /// Not re-sent on a 5xx: it may have created the draft already.
    async fn create_message(&self, url: &str, payload: &serde_json::Value, operation: &str) -> Result<String> {
        let response = self.send_post_json_no_resend(url, payload, operation).await?;
        let msg: GraphMessage = response.json().await?;
        Ok(msg.id)
    }

    /// Create a draft carrying the message without any attachment.
    async fn create_bare_draft(
        &self,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        operation: &str,
    ) -> Result<String> {
        let bare = body_without_inline_images(body);
        let payload = outlook_payload::build_draft_payload(&OutlookSendParams {
            to_emails,
            cc_emails,
            bcc_emails,
            subject,
            body: &bare,
            attachments: &[],
        });
        self.create_message(&format!("{}/me/messages", self.base_url), &payload, operation)
            .await
    }

    /// Add the attachments to a draft and send it.
    ///
    /// - An attachment that cannot be added: the draft is removed, nothing was
    ///   sent.
    /// - A send that fails: the draft is **kept**. A 5xx or a dropped
    ///   connection may have sent it all the same (which is why the send is
    ///   never repeated), and deleting it then could take a message out of the
    ///   Outbox; when it really was not sent, the draft still holds the
    ///   uploaded attachments and can be sent from Outlook.
    async fn fill_and_send(
        &self,
        draft_id: &str,
        outgoing: &[OutgoingAttachment<'_>],
        plan: &AttachmentPlan,
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        if let Err(e) = self.add_attachments(draft_id, outgoing, plan).await {
            self.discard_draft(draft_id).await;
            return Err(e);
        }
        let url = format!("{}/me/messages/{}/send", self.base_url, urlencoding::encode(draft_id));
        let sent = self
            .send_request_with_policy("send message", RetryPolicy::NoRetryAfterSend, |client, token| {
                client
                    .post(&url)
                    .bearer_auth(token)
                    .header(reqwest::header::CONTENT_LENGTH, 0)
            })
            .await;
        match sent {
            // 202 Accepted with no body, like /sendMail: no meta available.
            Ok(_) => Ok(crate::sync::provider::SentMessageMeta::default()),
            Err(e) => {
                let message = format!(
                    "{}. The message and its attachments were left in the account's Drafts folder; \
                     check Sent before sending it again",
                    error_detail(&e)
                );
                crate::services::logger::log("error", "sync", message.clone());
                Err(AppError::SyncError(message))
            }
        }
    }

    /// Add each attachment to an existing draft by the route planned for it.
    async fn add_attachments(
        &self,
        draft_id: &str,
        outgoing: &[OutgoingAttachment<'_>],
        plan: &AttachmentPlan,
    ) -> Result<()> {
        for (item, route) in outgoing.iter().zip(&plan.routes) {
            match route {
                AttachmentRoute::Inline => {
                    let url = format!(
                        "{}/me/messages/{}/attachments",
                        self.base_url,
                        urlencoding::encode(draft_id)
                    );
                    let payload = outlook_payload::build_attachment_json(item.attachment, item.force_inline);
                    // Not re-sent on a 5xx: a second copy would be attached.
                    self.send_post_json_no_resend(&url, &payload, "add attachment").await?;
                }
                AttachmentRoute::UploadSession => self.upload_in_session(draft_id, item).await?,
            }
        }
        Ok(())
    }

    /// The next page of an attachment listing, refused when it leaves
    /// `self.base_url`'s origin: the request carries the access token.
    fn next_attachment_page(&self, link: Option<String>) -> Result<Option<String>> {
        link.filter(|link| !link.is_empty())
            .map(|link| validate_same_origin(&self.base_url, &link, "list attachments"))
            .transpose()
    }

    /// List every attachment ID currently on a draft, following `@odata.nextLink`
    /// pagination while staying on `self.base_url`'s origin. `Err` when the list
    /// is not complete: the caller removes these files once it has added theirs,
    /// and one left out would stay on the draft.
    async fn list_draft_attachment_ids(&self, draft_id: &str) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        let mut next_url = Some(format!(
            "{}/me/messages/{}/attachments?$select=id",
            self.base_url,
            urlencoding::encode(draft_id)
        ));
        let mut seen_urls = std::collections::HashSet::new();
        while let Some(url) = next_url {
            if seen_urls.len() == MAX_ATTACHMENT_PAGES || !seen_urls.insert(url.clone()) {
                return Err(AppError::SyncError(
                    "The draft's attachment list repeats a page or has too many".to_string(),
                ));
            }
            let response = self.send_get_with_retry(&url, "list draft attachments").await?;
            let listed: GraphAttachmentIds = response.json().await?;
            ids.extend(listed.value.into_iter().map(|a| a.id));
            next_url = self.next_attachment_page(listed.next_link)?;
        }
        Ok(ids)
    }

    /// Delete the given attachment IDs from a draft at the provider.
    async fn delete_attachment_ids(&self, draft_id: &str, attachment_ids: &[String]) -> Result<()> {
        for attachment_id in attachment_ids {
            let url = format!(
                "{}/me/messages/{}/attachments/{}",
                self.base_url,
                urlencoding::encode(draft_id),
                urlencoding::encode(attachment_id)
            );
            match self
                .send_request_with_retry("delete draft attachment", |client, token| {
                    client.delete(&url).bearer_auth(token)
                })
                .await
            {
                // Already gone: that is the state asked for.
                Ok(_) | Err(AppError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Remove a draft this client created and could not complete. Best effort:
    /// the failure that led here is the one reported, and a draft that could
    /// not be removed is logged.
    async fn discard_draft(&self, draft_id: &str) {
        match self.delete_draft(draft_id).await {
            Ok(()) | Err(AppError::NotFound(_)) => {}
            Err(e) => crate::services::logger::log(
                "error",
                "sync",
                format!("An incomplete draft could not be removed from Outlook's Drafts folder: {e}"),
            ),
        }
    }

    /// Attach one file to a draft through an upload session: create the
    /// session, then `PUT` the content range by range to its pre-authenticated
    /// URL. A session that cannot be completed is cancelled.
    async fn upload_in_session(&self, draft_id: &str, item: &OutgoingAttachment<'_>) -> Result<()> {
        use crate::services::logger::log;

        let name = item.attachment.filename.as_str();
        let content = EncodedContent::new(&item.attachment.data);
        log(
            "info",
            "sync",
            format!(
                "Uploading attachment \"{name}\" ({:.1} MB) to Outlook",
                megabytes(content.len())
            ),
        );

        let session_url = format!(
            "{}/me/messages/{}/attachments/createUploadSession",
            self.base_url,
            urlencoding::encode(draft_id)
        );
        let payload = outlook_upload::upload_session_payload(item.attachment, content.len(), item.force_inline);
        let uploaded = async {
            // Safe to repeat: a session nothing was uploaded to simply expires.
            let response = self
                .send_post_json_with_retry(&session_url, &payload, "create upload session")
                .await?;
            let session: GraphUploadSession = response.json().await?;
            self.check_upload_url(&session.upload_url)?;
            if let Err(e) = self.put_ranges(&session.upload_url, &content, name).await {
                self.cancel_upload_session(&session.upload_url).await;
                return Err(e);
            }
            Ok(())
        }
        .await;

        match uploaded {
            Ok(()) => {
                log("success", "sync", format!("Uploaded attachment \"{name}\" to Outlook"));
                Ok(())
            }
            Err(e) => {
                let message = format!(
                    "Could not upload attachment \"{name}\" to Outlook: {}",
                    error_detail(&e)
                );
                log("error", "sync", message.clone());
                Err(match e {
                    AppError::InvalidInput(_) => AppError::InvalidInput(message),
                    _ => AppError::SyncError(message),
                })
            }
        }
    }

    /// The upload URL comes from Graph and receives the file's bytes: it has
    /// to be HTTPS. (A test server's own origin is accepted too.)
    fn check_upload_url(&self, upload_url: &str) -> Result<()> {
        let refuse = || AppError::SyncError("Graph returned an upload URL that cannot be used".to_string());
        let url = reqwest::Url::parse(upload_url).map_err(|_| refuse())?;
        let same_origin_as_api = reqwest::Url::parse(&self.base_url)
            .map(|base| base.origin() == url.origin())
            .unwrap_or(false);
        if url.scheme() == "https" || same_origin_as_api {
            Ok(())
        } else {
            Err(refuse())
        }
    }

    /// `PUT` the content to an upload session, [`UPLOAD_CHUNK_SIZE`] bytes at a
    /// time and in order, without an `Authorization` header (the URL carries
    /// its own token). Graph answers 200 with where it expects the upload to
    /// continue, and 201 once the last byte is in. A range that fails with a
    /// retryable status, a transport error, or an answer that does not move
    /// the upload forward is sent again — a range is idempotent — up to
    /// [`MAX_RETRIES`] times in a row.
    async fn put_ranges(&self, upload_url: &str, content: &EncodedContent<'_>, name: &str) -> Result<()> {
        let total = content.len();
        let mut offset: u64 = 0;
        let mut failures: u32 = 0;
        let mut delay_ms = INITIAL_BACKOFF_MS;
        loop {
            let end = (offset + UPLOAD_CHUNK_SIZE).min(total);
            let bytes = content.range(offset, end)?;
            let response = self
                .client
                .put(upload_url)
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .header(
                    reqwest::header::CONTENT_RANGE,
                    outlook_upload::content_range(offset, end, total),
                )
                .body(bytes)
                .send()
                .await;

            let problem = match response {
                Ok(response) if response.status() == StatusCode::CREATED => return Ok(()),
                Ok(response) if response.status().is_success() => {
                    let progress: GraphUploadProgress = response.json().await?;
                    let next = outlook_upload::next_offset(&progress.next_expected_ranges).unwrap_or(end);
                    if next > offset && next < total {
                        offset = next;
                        failures = 0;
                        delay_ms = INITIAL_BACKOFF_MS;
                        crate::services::logger::log(
                            "debug",
                            "sync",
                            format!(
                                "Uploaded {:.1} of {:.1} MB of \"{name}\"",
                                megabytes(offset),
                                megabytes(total)
                            ),
                        );
                        continue;
                    }
                    format!(
                        "Graph expects byte {next} next, after bytes {offset}-{} of {total}",
                        end - 1
                    )
                }
                Ok(response) => {
                    let status = response.status();
                    let retry_after = retry_after_ms(response.headers());
                    let body = response.text().await.unwrap_or_default();
                    let problem = format_graph_error(status, &body);
                    if !is_retryable_graph_status(status) {
                        return Err(AppError::SyncError(problem));
                    }
                    if let Some(wait_ms) = retry_after {
                        delay_ms = wait_ms;
                    }
                    problem
                }
                // Strip the pre-authenticated upload URL (which carries an
                // auth token in its query string) before logging or returning
                // the transport error.
                Err(error) if is_retryable_transport_error(&error) => error.without_url().to_string(),
                Err(error) => return Err(error.without_url().into()),
            };

            failures += 1;
            if failures > MAX_RETRIES {
                return Err(AppError::SyncError(format!("{problem} (after {MAX_RETRIES} retries)")));
            }
            crate::services::logger::log(
                "debug",
                "sync",
                format!("Retrying a part of \"{name}\" ({failures}/{MAX_RETRIES}): {problem}"),
            );
            sleep(Duration::from_millis(delay_ms.min(MAX_BACKOFF_MS))).await;
            delay_ms = (delay_ms * 2).min(MAX_BACKOFF_MS);
        }
    }

    /// Cancel an upload session that will not be completed. Best effort: an
    /// abandoned session expires by itself.
    async fn cancel_upload_session(&self, upload_url: &str) {
        let cancelled = self.client.delete(upload_url).send().await;
        let failure = match cancelled {
            Ok(response) if response.status().is_success() => return,
            Ok(response) => format!("HTTP {}", response.status().as_u16()),
            // Strip the pre-authenticated upload URL before logging.
            Err(e) => e.without_url().to_string(),
        };
        crate::services::logger::log(
            "debug",
            "sync",
            format!("An abandoned Outlook upload session could not be cancelled and will expire: {failure}"),
        );
    }

    pub async fn delete_draft(&self, provider_draft_id: &str) -> Result<()> {
        let url = format!(
            "{}/me/messages/{}",
            self.base_url,
            urlencoding::encode(provider_draft_id)
        );
        self.send_request_with_retry("delete draft", |client, token| client.delete(&url).bearer_auth(token))
            .await?;
        Ok(())
    }

    pub async fn list_drafts(
        &self,
        known_change_tokens: &std::collections::HashMap<String, String>,
    ) -> Result<crate::sync::draft_plan::ProviderDraftPull> {
        // Enumerate the whole Drafts folder. This must be exhaustive: the ids
        // become the keep-list for `prune_provider_drafts`, so stopping at the
        // first page would delete every draft past it on each sync.
        let mut next_url = Some(format!("{}/me/mailFolders/drafts/messages?$top=100", self.base_url));
        let mut messages = Vec::new();
        let mut pages = 0usize;
        while let Some(url) = next_url.take() {
            // Bail rather than truncate: a partial list would make the prune
            // pass delete every draft it never got to see.
            pages += 1;
            if pages > crate::sync::draft_plan::MAX_DRAFT_PAGES {
                return Err(AppError::SyncError(format!(
                    "Outlook drafts listing returned too many pages (over {}); refusing a partial list.",
                    crate::sync::draft_plan::MAX_DRAFT_PAGES
                )));
            }
            let response = self.send_get_with_retry(&url, "list drafts").await?;
            let list: GraphMessageDraftList = response.json().await?;
            messages.extend(list.value);
            // `@odata.nextLink` is a complete URL carrying $skiptoken state —
            // validate same-origin before following it.
            next_url = match list.next_link.filter(|link| !link.is_empty()) {
                Some(link) => Some(validate_same_origin(&self.base_url, &link, "list drafts")?),
                None => None,
            };
        }

        // The listing carries full bodies, but attachments take a call each,
        // so only drafts whose `changeKey` moved are looked at.
        let listed: Vec<crate::sync::draft_plan::ListedDraft> = messages
            .iter()
            .map(|msg| crate::sync::draft_plan::ListedDraft {
                provider_draft_id: msg.id.clone(),
                change_token: msg.change_key.clone(),
            })
            .collect();
        let plan = crate::sync::draft_plan::plan_draft_fetches(&listed, known_change_tokens);
        let mut changed = Vec::with_capacity(plan.to_fetch.len());
        for msg in messages {
            if !plan.to_fetch.contains(&msg.id) {
                continue;
            }
            let provider_draft_id = msg.id.clone();
            let change_token = msg.change_key.clone();
            // Its attachments are unknown, and a draft stored without them
            // would lose them upstream on the next edit. It stays listed, so
            // it is neither imported nor pruned this pass.
            let attachments = match self.draft_attachments(&msg).await {
                Ok(attachments) => attachments,
                Err(e) => {
                    self.log(&format!(
                        "Graph: could not list the attachments of draft {}: {e}",
                        msg.id
                    ));
                    continue;
                }
            };
            let bcc = flatten_recipients(msg.bcc_recipients.as_deref());
            let (email, _cat) = parse_message(msg);
            // Graph draft bodies are HTML; split so the composer renders the
            // rich source instead of escaping it as literal text.
            let (body, body_html) = crate::util::html::split_draft_body(&email.body);
            changed.push(crate::models::ProviderDraft {
                provider_draft_id,
                to_addresses: email.recipients,
                cc_addresses: email.cc,
                bcc_addresses: bcc,
                subject: email.subject,
                body,
                body_html,
                // Graph stamps `receivedDateTime` on a draft when it is saved.
                updated_at: Some(email.timestamp),
                provider_message_id: change_token,
                in_reply_to: None,
                attachments,
            });
        }
        Ok(crate::sync::draft_plan::ProviderDraftPull {
            changed,
            present_ids: plan.present_ids,
        })
    }

    /// Every attachment of a draft, the ones Graph has no bytes for included.
    /// Skipping those, as mail does, would make the draft look complete, and
    /// updating a draft removes every attachment it has upstream.
    async fn draft_attachments(&self, msg: &GraphMessage) -> Result<Vec<crate::models::ProviderDraftAttachment>> {
        if has_no_attachments(msg) {
            return Ok(Vec::new());
        }
        let found = self.list_attachments(&msg.id).await?;
        // Part of a listing must not pass for all of it: updating the draft
        // would remove upstream what is missing here.
        if let Some(e) = found.cut_short {
            return Err(e);
        }
        let files = found
            .files
            .into_iter()
            .map(|att| crate::models::ProviderDraftAttachment {
                message_id: msg.id.clone(),
                attachment_id: att.attachment_id,
                filename: att.filename,
                mime_type: att.mime_type,
                inline_data: att.inline_data,
            });
        let unsupported = found
            .unsupported
            .into_iter()
            .map(|filename| crate::models::ProviderDraftAttachment {
                message_id: msg.id.clone(),
                attachment_id: String::new(),
                filename,
                mime_type: "application/octet-stream".to_string(),
                inline_data: None,
            });
        Ok(files.chain(unsupported).collect())
    }

    // ── Attachment bytes ─────────────────────────────────────────────────────

    pub async fn fetch_attachment_bytes(&self, message_id: &str, attachment_id: &str) -> Result<Vec<u8>> {
        let response = self.request_attachment(message_id, attachment_id).await?;
        Ok(response.bytes().await?.to_vec())
    }

    /// An attachment of at most `max_bytes`; `None` when it is larger.
    async fn fetch_inline_image(
        &self,
        message_id: &str,
        attachment_id: &str,
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>> {
        let response = self.request_attachment(message_id, attachment_id).await?;
        Ok(crate::sync::http_client::read_body_up_to(response, max_bytes).await?)
    }

    async fn request_attachment(&self, message_id: &str, attachment_id: &str) -> Result<Response> {
        // `$value` returns the raw binary payload of a fileAttachment without
        // the base64 JSON wrapper — cheaper for large files than fetching the
        // full attachment resource.
        let url = format!(
            "{}/me/messages/{}/attachments/{}/$value",
            self.base_url,
            urlencoding::encode(message_id),
            urlencoding::encode(attachment_id),
        );
        let response = self.send_get_with_retry(&url, "get attachment bytes").await?;
        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(AppError::SyncError(format!("Failed to get attachment: {}", error_text)));
        }
        Ok(response)
    }

    // ── HTTP helpers ─────────────────────────────────────────────────────────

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
    /// `POST /me/messages/{id}/move` to a well-known folder. Not resent after
    /// a 5xx: the move may have happened, and the message would then answer
    /// 404 under its old id. Graph answers with the moved message, re-keyed.
    async fn move_to_well_known_folder(&self, message_id: &str, folder: &str, operation: &str) -> Result<MessageRef> {
        let url = format!("{}/me/messages/{}/move", self.base_url, urlencoding::encode(message_id));
        let payload = serde_json::json!({ "destinationId": folder });
        let response = self.send_post_json_no_resend(&url, &payload, operation).await?;
        let moved: GraphMessageRef = response.json().await?;
        Ok(MessageRef {
            thread_id: moved.conversation_id.unwrap_or_else(|| moved.id.clone()),
            id: moved.id,
        })
    }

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
        let mut delay_ms = INITIAL_BACKOFF_MS;
        let mut auth_retried = false;

        for attempt in 0..=MAX_RETRIES {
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

                    if status == StatusCode::UNAUTHORIZED && !auth_retried {
                        auth_retried = true;
                        match self.refresh_access_token().await {
                            Ok(()) => continue,
                            Err(e) => return Err(e),
                        }
                    }

                    let retry_after = retry_after_ms(response.headers());
                    let body = response.text().await.unwrap_or_default();
                    // Typed so callers can tell "the resource is gone" from a
                    // failure — a draft push re-creates a draft that was sent
                    // or deleted elsewhere. Same message text as every other
                    // failure.
                    if status == StatusCode::NOT_FOUND {
                        return Err(AppError::NotFound(format!(
                            "Failed to {}: {}",
                            operation,
                            format_graph_error(status, &body)
                        )));
                    }
                    let should_retry = is_retryable_graph_status(status) && policy.may_retry_status(status.as_u16());

                    if should_retry && attempt < MAX_RETRIES {
                        let wait_ms = retry_after.unwrap_or(delay_ms).min(MAX_BACKOFF_MS);
                        self.emit_retry_log(operation, attempt + 1, wait_ms, status);
                        sleep(Duration::from_millis(wait_ms)).await;
                        delay_ms = (delay_ms * 2).min(MAX_BACKOFF_MS);
                        continue;
                    }

                    let message = format!("Failed to {}: {}", operation, format_graph_error(status, &body));
                    // Typed so callers can tell "Graph no longer has this id"
                    // (a moved or deleted message) from an outage.
                    return Err(if status == StatusCode::NOT_FOUND {
                        AppError::NotFound(message)
                    } else {
                        AppError::SyncError(message)
                    });
                }
                Err(error) => {
                    if is_retryable_transport_error(&error)
                        && policy.may_retry_transport(error.is_connect())
                        && attempt < MAX_RETRIES
                    {
                        self.emit_transport_retry_log(operation, attempt + 1, delay_ms, &error);
                        sleep(Duration::from_millis(delay_ms.min(MAX_BACKOFF_MS))).await;
                        delay_ms = (delay_ms * 2).min(MAX_BACKOFF_MS);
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

    // ── Logging ──────────────────────────────────────────────────────────────

    fn log(&self, message: &str) {
        let Some(app) = &self.app else {
            println!("{}", message);
            return;
        };
        let _ = app.emit(
            "app-log",
            AppLogEvent {
                level: "debug".to_string(),
                source: "sync".to_string(),
                message: message.to_string(),
            },
        );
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
                    "Outlook rate limited {} for {} (HTTP {}). Retrying in {}s (attempt {}/{})...",
                    operation,
                    account,
                    status.as_u16(),
                    seconds,
                    attempt + 1,
                    MAX_RETRIES + 1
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
                    "Transient Outlook error during {} for {}: {}. Retrying in {}s (attempt {}/{})...",
                    operation,
                    account,
                    error,
                    seconds,
                    attempt + 1,
                    MAX_RETRIES + 1
                ),
            },
        );
    }
}

// ── EmailProvider trait impl ──────────────────────────────────────────────────

#[async_trait]
impl EmailProvider for OutlookClient {
    async fn get_profile(&self) -> Result<(String, String)> {
        self.get_profile().await
    }

    async fn list_message_ids_with_attachments(&self) -> Result<Option<Vec<String>>> {
        let mut ids = Vec::new();
        let mut url = Some(build_attachments_list_url(&self.base_url));
        let mut seen_urls = std::collections::HashSet::new();
        let mut pages = 0usize;
        while let Some(current) = url {
            pages += 1;
            if pages > MAX_PAGINATION_PAGES || !seen_urls.insert(current.clone()) {
                return Err(AppError::SyncError(format!(
                    "Outlook attachment listing exceeded pagination safety limit ({MAX_PAGINATION_PAGES} pages or repeated cursor)"
                )));
            }
            let response = self
                .send_get_with_retry(&current, "list messages with attachments")
                .await?;
            if !response.status().is_success() {
                let error_text = response.text().await.unwrap_or_default();
                return Err(AppError::SyncError(format!(
                    "Failed to list messages with attachments: {error_text}"
                )));
            }
            let list: GraphMessageList = response.json().await?;
            ids.extend(list.value.into_iter().map(|r| r.id));
            // `@odata.nextLink` is a complete URL carrying the $skiptoken.
            url = match list.next_link.filter(|link| !link.is_empty()) {
                Some(link) => Some(validate_same_origin(
                    &self.base_url,
                    &link,
                    "list messages with attachments",
                )?),
                None => None,
            };
        }
        Ok(Some(ids))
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
                // Graph messages without a conversationId (very rare — drafts,
                // single-participant loops) fall back to their own ID so the
                // rest of the app still has something to thread by.
                thread_id: r.conversation_id.unwrap_or_else(|| r.id.clone()),
                id: r.id,
            })
            .collect();
        Ok((message_refs, token))
    }

    async fn get_message(
        &self,
        message_id: &str,
    ) -> Result<(Email, provider::EmailCategory, Vec<provider::AttachmentInfo>)> {
        self.get_message(message_id).await
    }

    /// Fetch a chunk of messages with **one** Graph `$batch` request.
    ///
    /// The trait default calls [`Self::get_message`] per ID — twenty sequential
    /// HTTPS round trips for a twenty-message chunk. Graph's `$batch` endpoint
    /// takes up to [`GRAPH_BATCH_LIMIT`] sub-requests in a single POST, so the
    /// same chunk costs one round trip plus (only for messages that have them)
    /// the per-message attachment call.
    ///
    /// Per-message throttling is normal inside a batch: Graph answers those
    /// sub-requests with 429 while the rest succeed. Those slots are retried on
    /// their own with the same exponential backoff the single-message path
    /// uses, rather than re-fetching the whole chunk.
    async fn batch_get_messages(
        &self,
        message_ids: &[&str],
    ) -> Result<Vec<Result<(Email, provider::EmailCategory, Vec<provider::AttachmentInfo>)>>> {
        type ProviderResult = Result<(Email, provider::EmailCategory, Vec<provider::AttachmentInfo>)>;

        let mut slots: Vec<Option<ProviderResult>> = (0..message_ids.len()).map(|_| None).collect();

        for (chunk_index, chunk) in message_ids.chunks(GRAPH_BATCH_LIMIT).enumerate() {
            let offset = chunk_index * GRAPH_BATCH_LIMIT;
            // Slots of this chunk still waiting for an answer, as indices into
            // `chunk`. Shrinks as sub-responses land; whatever is left after
            // the retries becomes a per-message error.
            let mut pending: Vec<usize> = (0..chunk.len()).collect();
            let mut delay_ms = INITIAL_BACKOFF_MS;

            for attempt in 0..=MAX_RETRIES {
                if pending.is_empty() {
                    break;
                }

                // The longest `Retry-After` of the throttled sub-responses:
                // the next request carries them all.
                let mut asked_wait_ms = 0;

                let ids: Vec<&str> = pending.iter().map(|i| chunk[*i]).collect();
                let payload = build_message_batch_payload(&ids);
                let url = format!("{}/$batch", self.base_url);
                let response = self
                    .send_post_json_with_retry(&url, &payload, "batch get messages")
                    .await?;
                let envelope: serde_json::Value = response.json().await?;

                let mut still_pending: Vec<usize> = Vec::new();
                let mut answered = vec![false; pending.len()];

                for sub in parse_batch_response(&envelope) {
                    let Some(chunk_slot) = pending.get(sub.index).copied() else {
                        continue; // an id outside the request we sent
                    };
                    answered[sub.index] = true;

                    if sub.status == 200 {
                        let parsed = match sub.body {
                            Some(body) => match serde_json::from_value::<GraphMessage>(body) {
                                Ok(msg) => self.finalize_message(msg).await,
                                Err(e) => Err(AppError::SyncError(format!("Malformed message in $batch: {e}"))),
                            },
                            None => Err(AppError::SyncError("Batch sub-response had no body".to_string())),
                        };
                        slots[offset + chunk_slot] = Some(parsed);
                    } else if StatusCode::from_u16(sub.status).is_ok_and(is_retryable_graph_status)
                        && attempt < MAX_RETRIES
                    {
                        asked_wait_ms = asked_wait_ms.max(sub.retry_after_ms.unwrap_or(0));
                        still_pending.push(chunk_slot);
                    } else {
                        slots[offset + chunk_slot] = Some(Err(AppError::SyncError(format!(
                            "Batch sub-request failed with HTTP {}",
                            sub.status
                        ))));
                    }
                }

                // A slot Graph never answered: treat it like a retryable gap
                // rather than silently dropping the message.
                for (position, chunk_slot) in pending.iter().enumerate() {
                    if !answered[position] {
                        still_pending.push(*chunk_slot);
                    }
                }

                pending = still_pending;
                if !pending.is_empty() && attempt < MAX_RETRIES {
                    sleep(Duration::from_millis(delay_ms.max(asked_wait_ms).min(MAX_BACKOFF_MS))).await;
                    delay_ms = (delay_ms * 2).min(MAX_BACKOFF_MS);
                }
            }

            for chunk_slot in pending {
                slots[offset + chunk_slot] = Some(Err(AppError::SyncError(
                    "Batch sub-request still throttled after retries".to_string(),
                )));
            }
        }

        Ok(slots
            .into_iter()
            .enumerate()
            .map(|(index, slot)| {
                slot.unwrap_or_else(|| {
                    Err(AppError::SyncError(format!(
                        "Batch returned no result for {}",
                        message_ids[index]
                    )))
                })
            })
            .collect())
    }

    /// Find a message the app already stores. Graph re-keys a message when it
    /// is moved between folders, so the stored id stops resolving and the
    /// Message-ID header is the only handle that survives the move. Checks the
    /// folders a message can reach from Junk, and reports the id it now has.
    async fn locate_message(
        &self,
        _message_id: &str,
        message_id_header: Option<&str>,
    ) -> Result<Option<provider::MessageLocation>> {
        let Some(header) = message_id_header.map(str::trim).filter(|h| !h.is_empty()) else {
            return Ok(None);
        };
        // OData escapes a single quote inside a string literal by doubling it.
        let escaped = header.replace('\'', "''");
        for (folder, mailbox) in [
            ("inbox", "inbox"),
            ("deleteditems", "trash"),
            ("archive", "archive"),
            ("junkemail", "spam"),
        ] {
            let filter = format!("internetMessageId eq '{escaped}'");
            let url = format!(
                "{}/me/mailFolders/{}/messages?$top=1&$select=id,conversationId&$filter={}",
                self.base_url,
                folder,
                urlencoding::encode(&filter)
            );
            let response = self.send_get_with_retry(&url, "locate message").await?;
            if !response.status().is_success() {
                let body = response.text().await.unwrap_or_default();
                return Err(AppError::SyncError(format!(
                    "Failed to locate message in {folder}: {body}"
                )));
            }
            let list: GraphMessageList = response.json().await?;
            if let Some(found) = list.value.into_iter().next() {
                return Ok(Some(provider::MessageLocation {
                    id: found.id,
                    mailbox: mailbox.to_string(),
                }));
            }
        }
        Ok(None)
    }

    /// One `$batch` of `GET /me/messages/{id}?$select=id,isRead,flag` per
    /// [`GRAPH_BATCH_LIMIT`] ids. Asking by id rather than listing folders
    /// needs no "was the listing complete?" reasoning: every answer is about
    /// exactly one stored message.
    async fn fetch_message_states(
        &self,
        message_ids: &[String],
    ) -> Result<Option<std::collections::HashMap<String, provider::RemoteMessageState>>> {
        let mut states = std::collections::HashMap::with_capacity(message_ids.len());
        let url = format!("{}/$batch", self.base_url);
        for chunk in message_ids.chunks(GRAPH_BATCH_LIMIT) {
            let ids: Vec<&str> = chunk.iter().map(String::as_str).collect();
            let payload = build_batch_payload(&ids, "id,isRead,flag");
            let response = self
                .send_post_json_with_retry(&url, &payload, "refresh message states")
                .await?;
            let envelope: serde_json::Value = response.json().await?;
            states.extend(states_from_batch(chunk, &envelope));
        }
        Ok(Some(states))
    }

    /// `PATCH /me/messages/{id}` with `isRead` (`Mail.ReadWrite`). Setting
    /// the same value twice is a no-op at Graph, so it is safe to retry.
    async fn set_read_state(&self, message_id: &str, read: bool) -> Result<()> {
        let url = format!("{}/me/messages/{}", self.base_url, urlencoding::encode(message_id));
        let payload = serde_json::json!({ "isRead": read });
        self.send_request_with_retry("set read state", |client, token| {
            client.patch(&url).bearer_auth(token).json(&payload)
        })
        .await?;
        Ok(())
    }

    /// `PATCH /me/messages/{id}` with the follow-up flag — Outlook's star.
    /// Idempotent, so safe to retry.
    async fn set_starred(&self, message_id: &str, starred: bool) -> Result<()> {
        let url = format!("{}/me/messages/{}", self.base_url, urlencoding::encode(message_id));
        let status = if starred { "flagged" } else { "notFlagged" };
        let payload = serde_json::json!({ "flag": { "flagStatus": status } });
        self.send_request_with_retry("set star", |client, token| {
            client.patch(&url).bearer_auth(token).json(&payload)
        })
        .await?;
        Ok(())
    }

    /// Move the message to the well-known `archive` folder (`Mail.ReadWrite`).
    /// Graph re-keys a moved message; the answer is its new id.
    async fn archive_message(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
    ) -> Result<provider::MessageLocation> {
        let moved = self
            .move_to_well_known_folder(message_id, "archive", "archive message")
            .await?;
        Ok(provider::MessageLocation {
            id: moved.id,
            mailbox: "archive".to_string(),
        })
    }

    /// Move the message to the well-known `junkemail` folder
    /// (`Mail.ReadWrite`). Graph re-keys a moved message.
    async fn move_to_spam(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
    ) -> Result<provider::MessageLocation> {
        let moved = self
            .move_to_well_known_folder(message_id, "junkemail", "move message to junk")
            .await?;
        Ok(provider::MessageLocation {
            id: moved.id,
            mailbox: "spam".to_string(),
        })
    }

    /// Only the inbox is a move target on Outlook: the app syncs no custom
    /// Graph folders. Used to bring archived mail back.
    async fn move_message(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
        target: &provider::MoveTarget,
    ) -> Result<Option<MessageRef>> {
        match target {
            provider::MoveTarget::Inbox => self
                .move_to_well_known_folder(message_id, "inbox", "move message to inbox")
                .await
                .map(Some),
            provider::MoveTarget::Folder(_) => Err(AppError::InvalidInput(
                "moving to a folder is not supported for Outlook accounts".to_string(),
            )),
        }
    }

    /// Move the message to Deleted Items (`Mail.ReadWrite`). Deliberately not
    /// `DELETE /me/messages/{id}`: the app's delete action is the reversible
    /// one, so the message stays recoverable from the account's own clients.
    ///
    /// Graph re-keys the moved message too, but its new id is not followed
    /// yet: `None` keeps the row under the old one.
    async fn trash_message(
        &self,
        message_id: &str,
        _message_id_header: Option<&str>,
    ) -> Result<Option<provider::MessageLocation>> {
        let url = format!("{}/me/messages/{}/move", self.base_url, urlencoding::encode(message_id));
        let payload = serde_json::json!({ "destinationId": "deleteditems" });
        self.send_post_json_no_resend(&url, &payload, "trash message").await?;
        Ok(None)
    }

    /// `POST /me/messages/{id}/permanentDelete` (`Mail.ReadWrite`), one per
    /// message. Graph gives a message a new id whenever it changes folder,
    /// so an id stored from Deleted Items or Junk names a message that is
    /// still there or none at all (404): this cannot reach another folder.
    ///
    /// Resending is safe — a second call answers 404. After a transport or
    /// sign-in failure the rest of the batch is not sent and is reported as
    /// failed.
    async fn delete_forever(
        &self,
        _folder: provider::DeleteForeverFolder,
        messages: &[provider::DeleteForeverTarget],
    ) -> Result<Vec<Result<()>>> {
        let mut results = Vec::with_capacity(messages.len());
        let mut stopped: Option<String> = None;
        for message in messages {
            if let Some(reason) = &stopped {
                results.push(Err(AppError::SyncError(reason.clone())));
                continue;
            }
            let url = format!(
                "{}/me/messages/{}/permanentDelete",
                self.base_url,
                urlencoding::encode(&message.id)
            );
            let sent = self
                .send_request_with_retry("delete message forever", |client, token| {
                    client
                        .post(&url)
                        .bearer_auth(token)
                        .header(reqwest::header::CONTENT_LENGTH, 0)
                })
                .await;
            match sent {
                Ok(_) => results.push(Ok(())),
                Err(e @ (AppError::NotFound(_) | AppError::SyncError(_))) => results.push(Err(e)),
                Err(e) => {
                    stopped = Some(e.to_string());
                    results.push(Err(e));
                }
            }
        }
        Ok(results)
    }

    async fn list_mailbox_messages(
        &self,
        mailbox: provider::ExtraMailbox,
        max_results: u32,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
    ) -> Result<Vec<MessageRef>> {
        // Graph exposes well-known folder names as path segments so we can list
        // each secondary mailbox directly without resolving its folder id.
        let folder = match mailbox {
            provider::ExtraMailbox::Sent => "sentitems",
            provider::ExtraMailbox::Spam => "junkemail",
            provider::ExtraMailbox::Trash => "deleteditems",
        };

        let mut collected: Vec<MessageRef> = Vec::new();
        let mut next_url: Option<String> = None;
        loop {
            if collected.len() as u32 >= max_results {
                break;
            }
            let remaining = max_results - collected.len() as u32;
            let top = remaining.min(100);

            let url = if let Some(n) = next_url.as_ref() {
                n.clone()
            } else {
                let mut u = format!(
                    "{}/me/mailFolders/{}/messages?$top={}&$select=id,conversationId&$orderby=receivedDateTime desc",
                    self.base_url, folder, top
                );
                // Combine the incremental watermark (`receivedDateTime gt …`) and
                // the backfill upper bound (`receivedDateTime lt …`) into a
                // single `$filter` expression — Graph rejects multiple `$filter`
                // query params on the same request.
                let mut filter_clauses: Vec<String> = Vec::new();
                if let Some(ts) = after_timestamp {
                    filter_clauses.push(format!("receivedDateTime gt {}", unix_to_iso(ts)));
                }
                if let Some(ts) = before_timestamp {
                    filter_clauses.push(format!("receivedDateTime lt {}", unix_to_iso(ts)));
                }
                if !filter_clauses.is_empty() {
                    let filter = filter_clauses.join(" and ");
                    u.push_str(&format!("&$filter={}", urlencoding::encode(&filter)));
                }
                u
            };

            let response = self.send_get_with_retry(&url, "list mailbox messages").await?;
            if !response.status().is_success() {
                let body = response.text().await.unwrap_or_default();
                return Err(AppError::SyncError(format!(
                    "Failed to list {} folder: {}",
                    folder, body
                )));
            }
            let list: GraphMessageList = response.json().await?;
            for r in list.value {
                collected.push(MessageRef {
                    thread_id: r.conversation_id.unwrap_or_else(|| r.id.clone()),
                    id: r.id,
                });
                if collected.len() as u32 >= max_results {
                    break;
                }
            }
            match list.next_link.filter(|l| !l.is_empty()) {
                Some(link) => {
                    let validated = validate_same_origin(&self.base_url, &link, "list mailbox messages")?;
                    if validated == url {
                        break;
                    }
                    next_url = Some(validated);
                }
                None => break,
            }
        }
        Ok(collected)
    }

    async fn send_reply(
        &self,
        from_email: &str,
        _from_name: Option<&str>,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        // Graph writes In-Reply-To/References itself from the message being
        // replied to, so the parent's RFC headers are not ours to send; only
        // the item id matters here.
        target: &crate::sync::provider::ReplyTarget<'_>,
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        // No item id: the parent lives in another mailbox (a reply sent from a
        // different account), which `/reply` cannot address. `/sendMail` cannot
        // set In-Reply-To either, so the reply goes out unthreaded.
        if target.provider_message_id.is_empty() {
            return self
                .send_new_email(from_email, to_emails, cc_emails, bcc_emails, subject, body, attachments)
                .await;
        }
        self.send_reply(
            from_email,
            to_emails,
            cc_emails,
            bcc_emails,
            target.provider_message_id,
            subject,
            body,
            attachments,
        )
        .await
    }

    async fn send_new_email(
        &self,
        from_email: &str,
        _from_name: Option<&str>,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
    ) -> Result<crate::sync::provider::SentMessageMeta> {
        self.send_new_email(from_email, to_emails, cc_emails, bcc_emails, subject, body, attachments)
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
        _from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
        // Graph has no way to set In-Reply-To on a plain draft; a threaded
        // draft needs `createReply`, which is not wired yet. Outlook reply
        // drafts are therefore linked to their thread on this device only.
        _reply: Option<&crate::sync::provider::ReplyTarget<'_>>,
    ) -> Result<String> {
        self.create_draft(to_emails, cc_emails, bcc_emails, subject, body, attachments)
            .await
    }

    async fn update_draft(
        &self,
        provider_draft_id: &str,
        _from_email: &str,
        to_emails: &[String],
        cc_emails: &[String],
        bcc_emails: &[String],
        subject: &str,
        body: &EmailBody,
        attachments: &[EmailAttachment],
        _reply: Option<&crate::sync::provider::ReplyTarget<'_>>,
    ) -> Result<String> {
        self.update_draft(
            provider_draft_id,
            to_emails,
            cc_emails,
            bcc_emails,
            subject,
            body,
            attachments,
        )
        .await
    }

    async fn delete_draft(&self, provider_draft_id: &str) -> Result<()> {
        self.delete_draft(provider_draft_id).await
    }

    async fn list_drafts(
        &self,
        known_change_tokens: &std::collections::HashMap<String, String>,
    ) -> Result<crate::sync::draft_plan::ProviderDraftPull> {
        self.list_drafts(known_change_tokens).await
    }
}

// ── Parsing helpers ───────────────────────────────────────────────────────────

fn parse_message(msg: GraphMessage) -> (Email, EmailCategory) {
    let (sender_name, sender_email) = recipient_name_email(msg.from.as_ref());
    let recipients = flatten_recipients(msg.to_recipients.as_deref());
    let cc = flatten_recipients(msg.cc_recipients.as_deref());

    let (body_html, snippet) = extract_body(msg.body.as_ref(), msg.body_preview.as_deref());

    // Map Outlook's focused-inbox signal to Gmail-style categories so the
    // existing UI filter chips ("Primary" / "Updates") remain meaningful.
    let category = match msg.inference_classification.as_deref() {
        Some("other") => EmailCategory::Updates,
        _ => EmailCategory::Primary,
    };

    let timestamp = msg
        .received_date_time
        .as_deref()
        .and_then(parse_iso_to_unix)
        .unwrap_or_else(|| chrono::Utc::now().timestamp());

    // `None` (property withheld, or fetched before it was selected) must stay
    // distinguishable from "captured and empty": the detector treats the former
    // as Unknown, not as Clean.
    let headers = msg.internet_message_headers.as_ref().map(|list| {
        let pairs: Vec<(String, String)> = list
            .iter()
            .filter_map(|h| Some((h.name.clone()?, h.value.clone().unwrap_or_default())))
            .collect();
        crate::sync::header_capture::capture(&pairs)
    });

    // Only present when `internetMessageHeaders` was selected. Graph writes the
    // threading headers itself on `/reply`, so this is stored for completeness
    // (and for any future non-Graph send path) rather than read back today.
    let references = msg.internet_message_headers.as_ref().and_then(|list| {
        list.iter()
            .find(|h| h.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case("References")))
            .and_then(|h| h.value.clone())
    });

    let email = Email {
        id: msg.id.clone(),
        account_id: String::new(), // set by caller
        thread_id: msg.conversation_id.unwrap_or_else(|| msg.id.clone()),
        message_id: msg.internet_message_id,
        references,
        subject: msg.subject.unwrap_or_default(),
        sender: sender_name,
        sender_email,
        recipients,
        cc,
        body: body_html,
        snippet,
        timestamp,
        is_read: msg.is_read.unwrap_or(false),
        triage_status: None,
        category: category.as_str().to_string(),
        // Caller (sync_folder) overrides per mailbox pass.
        mailbox: "inbox".to_string(),
        // Graph reports no per-message sent marker on this projection — a
        // message is sent iff it came from the Sent folder, which the insert
        // derives from the caller's `mailbox` value.
        is_sent: false,
        is_starred: graph_flag_is_starred(msg.flag.as_ref().and_then(|f| f.flag_status.as_deref())),
        // Graph's message resource has no size: unknown.
        size_bytes: None,
        has_attachments: None,
        headers,
    };

    (email, category)
}

fn recipient_name_email(from: Option<&GraphRecipientWrapper>) -> (String, String) {
    match from.and_then(|w| w.email_address.as_ref()) {
        Some(addr) => {
            let email = addr.address.clone().unwrap_or_default();
            let name = addr
                .name
                .clone()
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| email.clone());
            (name, email)
        }
        None => (String::new(), String::new()),
    }
}

fn flatten_recipients(recipients: Option<&[GraphRecipientWrapper]>) -> Vec<String> {
    recipients
        .unwrap_or(&[])
        .iter()
        .filter_map(|w| w.email_address.as_ref())
        .filter_map(|addr| addr.address.clone())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Return (html_body, snippet). Graph returns either HTML or text — always
/// promote text to HTML so the frontend renderer (which assumes HTML) still
/// displays line breaks correctly.
fn extract_body(body: Option<&GraphBody>, preview: Option<&str>) -> (String, String) {
    let snippet = preview.unwrap_or("").to_string();
    let Some(body) = body else {
        return (String::new(), snippet);
    };
    let content = body.content.clone().unwrap_or_default();
    let html = match body.content_type.as_deref() {
        Some(ct) if ct.eq_ignore_ascii_case("html") => content,
        _ => plain_text_to_html(&content),
    };
    (html, snippet)
}

fn plain_text_to_html(text: &str) -> String {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut out = String::with_capacity(escaped.len() + 64);
    out.push_str("<div style=\"white-space:pre-wrap;\">");
    for line in escaped.lines() {
        out.push_str(line);
        out.push_str("<br>");
    }
    out.push_str("</div>");
    out
}

/// Parse RFC 3339 / ISO 8601 (`2025-01-02T15:04:05Z`) into a Unix timestamp.
fn parse_iso_to_unix(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.timestamp())
}

/// Format a Unix timestamp as RFC 3339 / ISO 8601 UTC for Graph `$filter`.
fn unix_to_iso(ts: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

/// Build the Graph URL for one page of the inbox message list.
///
/// Scopes to the Inbox **folder** (`/me/mailFolders/inbox/messages`) rather
/// than the whole-mailbox `/me/messages` collection, for two reasons:
///   1. `/me/messages` spans every folder (Archive, Deleted, custom folders),
///      so a fresh sync pulled decade-old archived mail into the inbox view.
///   2. It lets us sort by `receivedDateTime` without filtering on
///      `parentFolderId`. Graph rejects `$orderby` combined with a `$filter`
///      on any property absent from the `$orderby` (error `InefficientFilter`),
///      which silently drops the sort order and interleaves ancient mail. The
///      only filter we attach here is `receivedDateTime`, matching the sort.
fn build_inbox_list_url(base: &str, top: u32, after_timestamp: Option<i64>, before_timestamp: Option<i64>) -> String {
    let top = top.min(1000); // Graph caps $top at 1000
    let mut url = format!(
        "{}/me/mailFolders/inbox/messages?$top={}&$select=id,conversationId&$orderby=receivedDateTime desc",
        base, top
    );
    let mut filters: Vec<String> = Vec::new();
    if let Some(ts) = after_timestamp {
        filters.push(format!("receivedDateTime ge {}", unix_to_iso(ts)));
    }
    if let Some(ts) = before_timestamp {
        filters.push(format!("receivedDateTime le {}", unix_to_iso(ts)));
    }
    if !filters.is_empty() {
        url.push_str(&format!("&$filter={}", urlencoding::encode(&filters.join(" and "))));
    }
    url
}

/// Every message with attachments, in any folder, ids only — the backfill
/// candidates. `hasAttachments` is filterable without an `$orderby`.
fn build_attachments_list_url(base: &str) -> String {
    format!(
        "{}/me/messages?$top=1000&$select=id&$filter={}",
        base,
        urlencoding::encode("hasAttachments eq true")
    )
}

/// One sub-response of a `$batch`, resolved back to the slot it answers.
#[derive(Debug)]
struct GraphBatchSubResponse {
    /// Index in the caller's `message_ids` slice.
    index: usize,
    status: u16,
    /// `None` for a non-200: Graph puts an error object there, not a message.
    body: Option<serde_json::Value>,
    /// The sub-response's own `Retry-After`, in milliseconds.
    retry_after_ms: Option<u64>,
}

/// Build the JSON body for a `$batch` of message GETs.
///
/// Each sub-request is identified by its **index** in `message_ids`, because
/// Graph does not promise to answer in request order — the id is how a body
/// finds its way back to the right slot. The `$select` projection matches the
/// single-message path so both produce the same `GraphMessage`.
fn build_message_batch_payload(message_ids: &[&str]) -> serde_json::Value {
    build_batch_payload(message_ids, MESSAGE_SELECT_FIELDS)
}

/// A `$batch` of message GETs projecting `select`, one sub-request per id.
fn build_batch_payload(message_ids: &[&str], select: &str) -> serde_json::Value {
    let requests: Vec<serde_json::Value> = message_ids
        .iter()
        .enumerate()
        .map(|(index, message_id)| {
            serde_json::json!({
                "id": index.to_string(),
                "method": "GET",
                "url": format!(
                    "/me/messages/{}?$select={}",
                    urlencoding::encode(message_id),
                    select
                ),
            })
        })
        .collect();
    serde_json::json!({ "requests": requests })
}

/// Read one chunk's answers out of a state-refresh `$batch`: 200 is the
/// message's read flag, 404 means Graph no longer has that id (deleted, or
/// moved and re-keyed). Any other status — a throttled sub-request above all —
/// says nothing about the message and is left out.
fn states_from_batch(chunk: &[String], envelope: &serde_json::Value) -> Vec<(String, provider::RemoteMessageState)> {
    parse_batch_response(envelope)
        .into_iter()
        .filter_map(|sub| {
            let id = chunk.get(sub.index)?;
            let state = match sub.status {
                200 => {
                    let body = sub.body.as_ref()?;
                    provider::RemoteMessageState::Present {
                        is_read: body.get("isRead")?.as_bool()?,
                        is_starred: body
                            .get("flag")
                            .and_then(|flag| flag.get("flagStatus"))
                            .and_then(|status| status.as_str())
                            .map(|status| graph_flag_is_starred(Some(status))),
                    }
                }
                404 => provider::RemoteMessageState::Missing,
                _ => return None,
            };
            Some((id.clone(), state))
        })
        .collect()
}

/// Pull the sub-responses out of a `$batch` envelope.
///
/// Anything that does not match the documented shape is skipped rather than
/// failing the chunk: the caller turns a missing slot into a per-message error,
/// which is how one malformed entry stays one malformed message.
fn parse_batch_response(payload: &serde_json::Value) -> Vec<GraphBatchSubResponse> {
    let Some(responses) = payload.get("responses").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    responses
        .iter()
        .filter_map(|entry| {
            let index = entry.get("id")?.as_str()?.parse::<usize>().ok()?;
            let status = entry.get("status")?.as_u64()? as u16;
            let body = if status == 200 {
                entry.get("body").cloned()
            } else {
                None
            };
            let retry_after_ms = entry
                .get("headers")
                .and_then(|headers| headers.get("Retry-After"))
                .and_then(|value| value.as_str())
                .and_then(|value| value.parse::<u64>().ok())
                .map(|secs| secs.saturating_mul(1000));
            Some(GraphBatchSubResponse {
                index,
                status,
                body,
                retry_after_ms,
            })
        })
        .collect()
}

fn is_retryable_graph_status(status: StatusCode) -> bool {
    // 429 = throttled, 503 = service unavailable, 504 = gateway timeout,
    // 509 = bandwidth (rare). Graph docs also call out 500 occasionally but
    // retrying a real server error doesn't help and masks outages.
    matches!(status.as_u16(), 429 | 503 | 504 | 509)
}

fn is_retryable_transport_error(err: &reqwest::Error) -> bool {
    err.is_timeout() || err.is_connect() || err.is_request()
}

fn retry_after_ms(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get("Retry-After")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .map(|secs| secs.saturating_mul(1000))
}

fn is_transient_attachment_error(err: &AppError) -> bool {
    match err {
        AppError::HttpError(_) | AppError::AuthError(_) | AppError::NeedsReauth { .. } => true,
        AppError::SyncError(msg) => {
            msg.contains("HTTP 429")
                || msg.contains("HTTP 500")
                || msg.contains("HTTP 502")
                || msg.contains("HTTP 503")
                || msg.contains("HTTP 504")
                || msg.contains("HTTP 509")
                || msg.contains("after retries exhausted")
        }
        _ => false,
    }
}

fn format_graph_error(status: StatusCode, body: &str) -> String {
    let parsed: Option<GraphErrorEnvelope> = serde_json::from_str(body).ok();
    let message = parsed
        .and_then(|e| e.error)
        .and_then(|err| match (err.code, err.message) {
            (Some(code), Some(msg)) => Some(format!("{}: {}", code, msg)),
            (_, Some(msg)) => Some(msg),
            (Some(code), _) => Some(code),
            _ => None,
        });
    // The status always goes in: `is_transient_attachment_error` reads it.
    let status = status.as_u16();
    match message.filter(|m| !m.trim().is_empty()) {
        Some(message) => format!("{message} (HTTP {status})"),
        None => format!("HTTP {status} {body}"),
    }
}

// ── Attachments of an outgoing message ────────────────────────────────────────

/// `createUploadSession` response.
#[derive(Debug, Deserialize)]
struct GraphUploadSession {
    #[serde(rename = "uploadUrl")]
    upload_url: String,
}

/// What a `PUT` of a byte range answers while more is expected. The upload
/// endpoint is Outlook's own and capitalises differently from Graph.
#[derive(Debug, Deserialize)]
struct GraphUploadProgress {
    #[serde(rename = "nextExpectedRanges", alias = "NextExpectedRanges", default)]
    next_expected_ranges: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct GraphAttachmentIds {
    #[serde(default)]
    value: Vec<GraphAttachmentId>,
    #[serde(rename = "@odata.nextLink", default)]
    next_link: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GraphAttachmentId {
    id: String,
}

/// One attachment of an outgoing message.
struct OutgoingAttachment<'a> {
    attachment: &'a provider::EmailAttachment,
    /// One of the body's inline images, which the payload marks `isInline`
    /// whatever the attachment says.
    force_inline: bool,
    /// Size of the content in bytes.
    size: u64,
}

/// Every attachment of an outgoing message, in the order the JSON payload
/// lists them: the body's inline images, then the files.
fn outgoing_attachments<'a>(
    body: &'a EmailBody,
    attachments: &'a [provider::EmailAttachment],
) -> Vec<OutgoingAttachment<'a>> {
    let with_size = |attachment: &'a provider::EmailAttachment, force_inline: bool| OutgoingAttachment {
        attachment,
        force_inline,
        size: outlook_upload::decoded_len(&attachment.data),
    };
    body.inline_images
        .iter()
        .map(|image| with_size(image, true))
        .chain(attachments.iter().map(|file| with_size(file, false)))
        .collect()
}

fn plan_outgoing(outgoing: &[OutgoingAttachment<'_>]) -> Result<AttachmentPlan> {
    let files: Vec<(&str, u64)> = outgoing
        .iter()
        .map(|item| (item.attachment.filename.as_str(), item.size))
        .collect();
    outlook_upload::plan_attachments(&files)
}

/// The body as the draft is created with when its attachments follow on their
/// own: the inline images are attachments too.
fn body_without_inline_images(body: &EmailBody) -> EmailBody {
    // Field by field: a `clone()` would copy the images only to drop them.
    EmailBody {
        text: body.text.clone(),
        html: body.html.clone(),
        inline_images: Vec::new(),
        language: body.language,
        append_footer: body.append_footer,
    }
}

/// The error's own text, without the variant's prefix, for wrapping it in a
/// message that names what was being done.
fn error_detail(error: &AppError) -> String {
    error
        .params()
        .get("detail")
        .cloned()
        .unwrap_or_else(|| error.to_string())
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_payload_asks_for_every_message_in_one_request() {
        // The win: twenty messages become one HTTP request instead of twenty.
        let payload = build_message_batch_payload(&["msg-a", "msg-b", "msg-c"]);
        let requests = payload["requests"].as_array().expect("requests array");

        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0]["method"], "GET");
        let url = requests[0]["url"].as_str().expect("url");
        assert!(url.starts_with("/me/messages/msg-a"), "got {url}");
        assert!(
            url.contains("$select="),
            "sub-requests must keep the field projection: {url}"
        );
    }

    #[test]
    fn batch_payload_ids_the_sub_requests_by_slot() {
        // Graph may answer in any order, so the id has to carry the position.
        let payload = build_message_batch_payload(&["msg-a", "msg-b"]);
        let requests = payload["requests"].as_array().expect("requests array");
        assert_eq!(requests[0]["id"], "0");
        assert_eq!(requests[1]["id"], "1");
    }

    #[test]
    fn batch_payload_percent_encodes_the_message_id() {
        // Graph message IDs are base64url-ish and can carry characters that
        // would otherwise terminate the path or start a query string.
        let payload = build_message_batch_payload(&["a/b+c=="]);
        let url = payload["requests"][0]["url"].as_str().expect("url");
        assert!(!url.contains("a/b+c=="), "raw id leaked into the path: {url}");
        assert!(url.contains("a%2Fb%2Bc%3D%3D"), "got {url}");
    }

    #[test]
    fn batch_responses_are_matched_by_id_not_by_position() {
        // Graph explicitly does not guarantee response order.
        let body = serde_json::json!({
            "responses": [
                {"id": "1", "status": 200, "body": {"id": "msg-b"}},
                {"id": "0", "status": 200, "body": {"id": "msg-a"}}
            ]
        });
        let parsed = parse_batch_response(&body);

        assert_eq!(parsed.len(), 2);
        let first = parsed.iter().find(|r| r.index == 0).expect("slot 0");
        assert_eq!(first.body.as_ref().expect("body")["id"], "msg-a");
        let second = parsed.iter().find(|r| r.index == 1).expect("slot 1");
        assert_eq!(second.body.as_ref().expect("body")["id"], "msg-b");
    }

    #[test]
    fn a_throttled_sub_response_is_reported_with_its_status() {
        // Per-message 429s are normal in a batch; the caller retries just those
        // rather than re-fetching the whole chunk.
        let body = serde_json::json!({
            "responses": [
                {"id": "0", "status": 200, "body": {"id": "msg-a"}},
                {"id": "1", "status": 429, "headers": {"Retry-After": "3"}}
            ]
        });
        let parsed = parse_batch_response(&body);

        let throttled = parsed.iter().find(|r| r.index == 1).expect("slot 1");
        assert_eq!(throttled.status, 429);
        assert!(throttled.body.is_none());
    }

    #[test]
    fn a_malformed_batch_envelope_yields_no_sub_responses() {
        // Never panic on a shape Graph didn't promise; the caller turns missing
        // slots into per-message errors.
        assert!(parse_batch_response(&serde_json::json!({})).is_empty());
        assert!(parse_batch_response(&serde_json::json!({"responses": "nope"})).is_empty());
    }

    #[test]
    fn unix_to_iso_formats_epoch() {
        assert_eq!(unix_to_iso(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn new_client_uses_production_graph_base_by_default() {
        // Guard against an accidental swap of the default URL — production
        // sync must keep hitting graph.microsoft.com.
        let c = OutlookClient::new("tok".into(), None, None, None);
        assert_eq!(c.base_url, GRAPH_API_BASE);
    }

    #[test]
    fn with_base_url_overrides_default_for_test_mock() {
        // Builder used by sync::mock::MockProviderServer to redirect HTTP at
        // a wiremock instance. If this stops working, every cassette-driven
        // test silently calls the real Graph API.
        let c = OutlookClient::new("tok".into(), None, None, None).with_base_url("http://127.0.0.1:9999");
        assert_eq!(c.base_url, "http://127.0.0.1:9999");
    }

    /// Regression: `/me/messages/{id}/reply` takes the Graph **item id**.
    ///
    /// The service handed every provider `email.message_id`, which for Outlook
    /// is `internetMessageId` (`<abc@host>`) — a different identifier for a
    /// different lookup. Graph rejects it, so replying from an Outlook account
    /// hit a resource that does not exist.
    /// Stored without its attachments the message could never be repaired:
    /// the sync skips every id it holds, and a dropped connection says nothing
    /// about the message. Failing it puts it on the retry list.
    #[tokio::test(start_paused = true)]
    async fn a_connection_lost_while_listing_attachments_fails_the_message() {
        let closed_port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port")
            .port();
        let client =
            OutlookClient::new("tok".into(), None, None, None).with_base_url(format!("http://127.0.0.1:{closed_port}"));
        let msg: GraphMessage = serde_json::from_value(serde_json::json!({
            "id": "m1",
            "hasAttachments": true,
            "receivedDateTime": "2026-09-01T10:00:00Z"
        }))
        .expect("message");

        assert!(client.finalize_message(msg).await.is_err());
    }

    /// Graph says how long to back off inside each throttled sub-response, and
    /// re-sending sooner only extends the throttling.
    #[tokio::test]
    async fn a_batch_waits_as_long_as_a_throttled_sub_response_asked() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/$batch"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "responses": [{ "id": "0", "status": 429, "headers": { "Retry-After": "2" } }]
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/$batch"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "responses": [{ "id": "0", "status": 200, "body": {
                    "id": "m1",
                    "hasAttachments": false,
                    "receivedDateTime": "2026-09-01T10:00:00Z"
                } }]
            })))
            .mount(&server)
            .await;
        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        let started = std::time::Instant::now();
        let results = EmailProvider::batch_get_messages(&client, &["m1"])
            .await
            .expect("batch");

        assert!(results[0].is_ok(), "{:?}", results[0]);
        assert!(started.elapsed() >= Duration::from_secs(2), "{:?}", started.elapsed());
    }

    /// Graph reports `hasAttachments: false` for a message whose only
    /// attachments are inline, so its `cid:` images rendered as empty boxes.
    #[tokio::test]
    async fn an_inline_only_message_gets_its_images() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        for (html, expected, listings) in [
            (
                r#"<img src="cid:logo">"#,
                r#"<img src="data:image/png;base64,aGk=">"#,
                2,
            ),
            ("<p>no images</p>", "<p>no images</p>", 0),
        ] {
            let server = MockServer::start().await;
            let message = serde_json::json!({
                "id": "m-1",
                "hasAttachments": false,
                "body": { "contentType": "html", "content": html },
            });
            Mock::given(method("GET"))
                .and(path("/me/messages/m-1"))
                .respond_with(ResponseTemplate::new(200).set_body_json(&message))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/$batch"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "responses": [{ "id": "0", "status": 200, "body": message }]
                })))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path("/me/messages/m-1/attachments"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "value": [
                    { "@odata.type": "#microsoft.graph.fileAttachment", "id": "att-1", "name": "logo.png",
                      "contentType": "image/png", "contentId": "logo", "isInline": true, "contentBytes": "aGk=" },
                ]})))
                .expect(listings)
                .mount(&server)
                .await;

            let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
            // Opening an old message fetches it alone; the sync goes through `$batch`.
            let (opened, _, files) = client.get_message("m-1").await.expect("message");
            let mut synced = EmailProvider::batch_get_messages(&client, &["m-1"])
                .await
                .expect("batch");
            let (synced, _, synced_files) = synced.remove(0).expect("synced message");

            assert!(opened.body.contains(expected), "{}", opened.body);
            assert!(synced.body.contains(expected), "{}", synced.body);
            assert_eq!(files.len(), listings as usize / 2, "listed as an attachment too");
            assert_eq!(synced_files.len(), files.len());
        }
    }

    fn inline_image(id: &str, content_id: &str, bytes: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "@odata.type": "#microsoft.graph.fileAttachment", "id": id, "name": format!("{id}.png"),
            "contentType": "image/png", "contentId": content_id, "isInline": true, "contentBytes": bytes,
        })
    }

    /// A server holding `m-1`, an inline-only message with `html` as its body
    /// and `listing` as the first page of its attachments.
    async fn serving_inline_message(html: &str, listing: serde_json::Value) -> (OutlookClient, wiremock::MockServer) {
        let server = wiremock::MockServer::start().await;
        mount_get(
            &server,
            "/me/messages/m-1",
            200,
            serde_json::json!({
                "id": "m-1", "hasAttachments": false, "body": { "contentType": "html", "content": html },
            }),
        )
        .await;
        mount_get(&server, "/me/messages/m-1/attachments", 200, listing).await;
        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        (client, server)
    }

    async fn mount_get(server: &wiremock::MockServer, at: &str, status: u16, body: serde_json::Value) {
        use wiremock::matchers::{method, path};
        wiremock::Mock::given(method("GET"))
            .and(path(at))
            .respond_with(wiremock::ResponseTemplate::new(status).set_body_json(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn an_inline_image_is_found_however_its_id_is_written() {
        for (html, content_id) in [
            (r#"<img src="CID:logo@host">"#, "logo@host"),
            (r#"<img src="cid:logo%40host">"#, "logo@host"),
            (r#"<img src="cid:logo@host">"#, " <logo@host> "),
        ] {
            let listing = serde_json::json!({ "value": [inline_image("att-1", content_id, Some("aGk="))] });
            let (client, _server) = serving_inline_message(html, listing).await;

            let (email, _, _) = client.get_message("m-1").await.expect("message");

            assert!(email.body.contains("data:image/png;base64,aGk="), "{}", email.body);
        }
    }

    #[tokio::test]
    async fn inline_images_on_a_later_page_of_the_listing_are_loaded() {
        let server = wiremock::MockServer::start().await;
        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        mount_get(
            &server,
            "/me/messages/m-1",
            200,
            serde_json::json!({
                "id": "m-1", "hasAttachments": false,
                "body": { "contentType": "html", "content": r#"<img src="cid:one"><img src="cid:two">"# },
            }),
        )
        .await;
        mount_get(
            &server,
            "/me/messages/m-1/attachments",
            200,
            serde_json::json!({
                "value": [inline_image("att-1", "one", Some("MQ=="))],
                "@odata.nextLink": format!("{}/page-2", server.uri()),
            }),
        )
        .await;
        mount_get(
            &server,
            "/page-2",
            200,
            serde_json::json!({ "value": [inline_image("att-2", "two", Some("Mg=="))] }),
        )
        .await;

        let (email, _, files) = client.get_message("m-1").await.expect("message");

        assert!(!email.body.contains("cid:"), "{}", email.body);
        assert_eq!(files.len(), 2);
    }

    #[tokio::test]
    async fn the_next_page_of_a_listing_is_only_followed_when_it_is_safe() {
        let client =
            OutlookClient::new("tok".into(), None, None, None).with_base_url("https://graph.example.test/v1.0");
        let next = |link: &str| client.next_attachment_page(Some(link.to_string()));

        assert_eq!(client.next_attachment_page(None).expect("last page"), None);
        assert_eq!(next("").expect("last page"), None);
        assert!(next("https://graph.example.test/v1.0/page-2").expect("page").is_some());
        assert!(next("https://user:pass@graph.example.test/v1.0/page-2").is_err());
        assert!(next("https://elsewhere.example.test/v1.0/page-2").is_err());
    }

    #[tokio::test]
    async fn a_listing_that_points_back_at_itself_is_read_once() {
        let server = wiremock::MockServer::start().await;
        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let listing = serde_json::json!({
            "value": [], "@odata.nextLink": format!("{}/me/messages/m-1/attachments", server.uri()),
        });
        mount_get(&server, "/me/messages/m-1/attachments", 200, listing).await;

        let found = client.list_attachments("m-1").await.expect("first page");
        assert!(found.cut_short.is_some());
        assert_eq!(server.received_requests().await.unwrap_or_default().len(), 1);
    }

    /// Mail keeps what the first page gave; a draft must not, because updating
    /// it removes upstream what its listing left out.
    #[tokio::test]
    async fn a_listing_cut_short_keeps_its_first_page_for_mail_only() {
        for next_page in ["/page-2", "/me/messages/m-1/attachments"] {
            let server = wiremock::MockServer::start().await;
            let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
            let message = serde_json::json!({
                "id": "m-1", "hasAttachments": true,
                "body": { "contentType": "html", "content": r#"<img src="cid:one">"# },
            });
            mount_get(&server, "/me/messages/m-1", 200, message.clone()).await;
            let listing = serde_json::json!({
                "value": [inline_image("att-1", "one", Some("MQ=="))],
                "@odata.nextLink": format!("{}{next_page}", server.uri()),
            });
            mount_get(&server, "/me/messages/m-1/attachments", 200, listing).await;
            mount_get(&server, "/page-2", 403, serde_json::json!({})).await;

            let (email, _, files) = client.get_message("m-1").await.expect("message");
            let draft: GraphMessage = serde_json::from_value(message).expect("draft");

            assert!(email.body.contains("data:image/png;base64,MQ=="), "{}", email.body);
            assert_eq!(files.len(), 1);
            assert!(client.draft_attachments(&draft).await.is_err());
        }
    }

    #[tokio::test]
    async fn an_outage_on_a_later_page_fails_the_message_so_it_is_retried() {
        let server = wiremock::MockServer::start().await;
        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let message = serde_json::json!({ "id": "m-1", "hasAttachments": true });
        mount_get(&server, "/me/messages/m-1", 200, message).await;
        let listing = serde_json::json!({
            "value": [inline_image("att-1", "one", Some("MQ=="))],
            "@odata.nextLink": format!("{}/page-2", server.uri()),
        });
        mount_get(&server, "/me/messages/m-1/attachments", 200, listing).await;
        mount_get(&server, "/page-2", 502, serde_json::json!({})).await;

        assert!(client.get_message("m-1").await.is_err());
    }

    #[tokio::test]
    async fn an_inline_image_with_an_absurd_size_is_not_downloaded() {
        let mut image = inline_image("att-1", "big", None);
        image["size"] = i64::MAX.into();
        let listing = serde_json::json!({ "value": [image] });
        let (client, server) = serving_inline_message(r#"<img src="cid:big">"#, listing).await;

        let (email, _, _) = client.get_message("m-1").await.expect("message");

        assert!(email.body.contains("cid:big"), "{}", email.body);
        let asked = server.received_requests().await.unwrap_or_default();
        assert!(!asked.iter().any(|r| r.url.path().ends_with("$value")), "{asked:?}");
    }

    /// Graph can leave `size` out or understate it.
    #[tokio::test]
    async fn an_inline_image_larger_than_listed_is_not_read_to_the_end() {
        let listing = serde_json::json!({ "value": [inline_image("att-1", "big", None)] });
        let url = crate::sync::http_client::server_with_an_oversized_download(listing);
        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(url);
        let filler = "a".repeat(crate::util::html::MAX_INLINED_BODY_BYTES - 100);
        let message = serde_json::from_value(serde_json::json!({
            "id": "m-1", "hasAttachments": true,
            "body": { "contentType": "html", "content": format!(r#"<img src="cid:big">{filler}"#) },
        }));

        let (email, _, files) = client
            .finalize_message(message.expect("message"))
            .await
            .expect("readable");

        assert!(email.body.contains("cid:big"));
        assert_eq!(files.len(), 1);
    }

    /// 720 bytes are 960 as base64, and the body has room for 1000.
    #[tokio::test]
    async fn an_inline_image_that_just_fits_is_loaded() {
        let filler = "a".repeat(crate::util::html::MAX_INLINED_BODY_BYTES - 1000 - r#"<img src="cid:big">"#.len());
        let listing = serde_json::json!({ "value": [inline_image("att-1", "big", None)] });
        let (client, server) = serving_inline_message(&format!(r#"<img src="cid:big">{filler}"#), listing).await;
        wiremock::Mock::given(wiremock::matchers::path("/me/messages/m-1/attachments/att-1/$value"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(vec![0; 720]))
            .mount(&server)
            .await;

        let (email, _, _) = client.get_message("m-1").await.expect("message");

        assert!(email.body.starts_with(r#"<img src="data:image/png;base64,AAAA"#));
    }

    /// The caller removes upstream what this lists: a partial list would leave
    /// files on the draft that the user took out.
    #[tokio::test]
    async fn a_draft_listing_that_does_not_end_is_an_error() {
        let server = wiremock::MockServer::start().await;
        let base_url = server.uri();
        let endless = move |request: &wiremock::Request| {
            let page: usize = request
                .url
                .path()
                .rsplit('-')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap_or(1);
            wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [{ "id": format!("att-{page}") }], "@odata.nextLink": format!("{base_url}/page-{}", page + 1),
            }))
        };
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(endless)
            .mount(&server)
            .await;
        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        assert!(client.list_draft_attachment_ids("draft").await.is_err());
        let asked = server.received_requests().await.unwrap_or_default().len();
        assert_eq!(asked, MAX_ATTACHMENT_PAGES);
    }

    #[tokio::test]
    async fn a_draft_listing_that_repeats_a_page_is_an_error_at_once() {
        let server = wiremock::MockServer::start().await;
        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let listing = serde_json::json!({
            "value": [{ "id": "att-1" }], "@odata.nextLink": format!("{}/page-2", server.uri()),
        });
        mount_get(&server, "/me/messages/draft/attachments", 200, listing.clone()).await;
        mount_get(&server, "/page-2", 200, listing).await;

        assert!(client.list_draft_attachment_ids("draft").await.is_err());
        assert_eq!(server.received_requests().await.unwrap_or_default().len(), 2);
    }

    /// What the client retries and then gives up on says nothing about the message.
    #[test]
    fn every_retried_status_is_a_transient_attachment_error() {
        for status in (400..600).filter_map(|code| StatusCode::from_u16(code).ok()) {
            if is_retryable_graph_status(status) {
                let error = AppError::SyncError(format_graph_error(status, ""));
                assert!(is_transient_attachment_error(&error), "{status}");
            }
        }
    }

    /// Graph lists a large file without its bytes.
    #[tokio::test]
    async fn a_large_inline_image_is_downloaded_only_when_the_body_shows_it() {
        let listing = serde_json::json!({ "value": [
            inline_image("att-1", "big", None),
            inline_image("att-2", "unused", None),
        ] });
        let (client, server) = serving_inline_message(r#"<img src="cid:big">"#, listing).await;
        mount_get(
            &server,
            "/me/messages/m-1/attachments/att-1/$value",
            200,
            serde_json::json!(1),
        )
        .await;

        let (email, _, _) = client.get_message("m-1").await.expect("message");

        // "MQ==" is the served byte, "1".
        assert!(email.body.contains("data:image/png;base64,MQ=="), "{}", email.body);
        let asked = server.received_requests().await.unwrap_or_default();
        assert!(!asked.iter().any(|r| r.url.path().contains("att-2")), "{asked:?}");
    }

    #[tokio::test]
    async fn a_large_inline_image_that_is_refused_leaves_the_message_readable() {
        // Graph answers 500 every time for an attachment it cannot read.
        let failed = serde_json::json!({ "error": { "code": "ErrorInternalServerError", "message": "failed" } });
        for (status, answer) in [(403, failed.clone()), (500, failed), (500, serde_json::json!({}))] {
            let listing = serde_json::json!({ "value": [inline_image("att-1", "big", None)] });
            let (client, server) = serving_inline_message(r#"<img src="cid:big">"#, listing).await;
            mount_get(&server, "/me/messages/m-1/attachments/att-1/$value", status, answer).await;

            let (email, _, files) = client.get_message("m-1").await.expect("message");

            assert!(email.body.contains("cid:big"), "{}", email.body);
            assert_eq!(files.len(), 1);
        }
    }

    /// A message whose attachments cannot be listed is still stored — with
    /// no attachment rows, and a log line saying so.
    #[tokio::test]
    async fn a_message_whose_attachments_cannot_be_listed_is_still_returned() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/messages/m1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "m1",
                "subject": "Invoice",
                "hasAttachments": true,
                "receivedDateTime": "2026-09-01T10:00:00Z",
                "from": { "emailAddress": { "address": "billing@acme.com", "name": "Acme" } }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me/messages/m1/attachments"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let (email, _, attachments) = EmailProvider::get_message(&client, "m1").await.expect("message");

        assert_eq!(email.id, "m1");
        assert!(attachments.is_empty());
    }

    #[tokio::test]
    async fn attachment_listing_follows_the_next_link_to_the_last_page() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [{ "id": "m1" }],
                "@odata.nextLink": format!("{}/page-2", server.uri())
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/page-2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": [{ "id": "m2" }]
            })))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let ids = EmailProvider::list_message_ids_with_attachments(&client)
            .await
            .expect("listing");

        assert_eq!(ids, Some(vec!["m1".to_string(), "m2".to_string()]));
    }

    #[tokio::test]
    async fn a_send_mail_that_fails_with_a_server_error_is_not_resent() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/sendMail"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/me/sendMail"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let result = client
            .send_new_email(
                "me@example.com",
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

    #[tokio::test]
    async fn reply_addresses_the_graph_item_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/messages/AQMkAD-item-id/reply"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        EmailProvider::send_reply(
            &client,
            "me@example.com",
            None,
            &["them@example.com".to_string()],
            &[],
            &[],
            &crate::sync::provider::ReplyTarget {
                provider_message_id: "AQMkAD-item-id",
                thread_id: "conv-1",
                // Present, and deliberately NOT what the URL must use.
                message_id: Some("<abc@example.com>"),
                references: Some("<root@example.com>"),
            },
            "Re: hi",
            &EmailBody::plain("reply"),
            &[],
        )
        .await
        .expect("the mock only matches the item-id path, so reaching it proves the fix");
    }

    /// A message Graph never gave an `internetMessageId` is still replyable.
    ///
    /// The old code hard-errored on a missing Message-ID before touching the
    /// network, even though the item id it actually needed was right there.
    #[tokio::test]
    async fn reply_works_without_an_internet_message_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/messages/item-without-header/reply"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        EmailProvider::send_reply(
            &client,
            "me@example.com",
            None,
            &["them@example.com".to_string()],
            &[],
            &[],
            &crate::sync::provider::ReplyTarget {
                provider_message_id: "item-without-header",
                thread_id: "conv-2",
                message_id: None,
                references: None,
            },
            "Re: hi",
            &EmailBody::plain("reply"),
            &[],
        )
        .await
        .expect("a missing internetMessageId must not block a reply");
    }

    /// Regression: a reply sent from another account has no parent item in
    /// this mailbox. `/me/messages/{foreign id}/reply` 404s, so it goes out
    /// as a plain `/sendMail` instead.
    #[tokio::test]
    async fn reply_without_a_parent_in_this_mailbox_goes_out_through_send_mail() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/sendMail"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        EmailProvider::send_reply(
            &client,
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
            "Re: hi",
            &EmailBody::plain("reply"),
            &[],
        )
        .await
        .expect("the mock only matches /me/sendMail");

        let requests = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
        assert_eq!(body["message"]["subject"], "Re: hi");
    }

    #[tokio::test]
    async fn updating_a_draft_that_is_gone_reports_not_found() {
        // A draft sent or deleted from another device 404s. The caller has to
        // tell that apart from a transient failure to re-create the draft.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path("/me/messages/gone-1"))
            .respond_with(ResponseTemplate::new(404).set_body_raw(
                r#"{"error":{"code":"ErrorItemNotFound","message":"The specified object was not found in the store."}}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let result = client
            .update_draft(
                "gone-1",
                &["dest@example.com".to_string()],
                &[],
                &[],
                "Subject",
                &EmailBody::plain("body"),
                &[],
            )
            .await;

        assert!(matches!(result, Err(AppError::NotFound(_))), "got {result:?}");
    }

    #[tokio::test]
    async fn list_drafts_follows_every_page() {
        // Regression: `$top=100` with no `@odata.nextLink` follow-up fed a
        // truncated keep-list to `prune_provider_drafts`, so an account with
        // more than a page of drafts lost the overflow on every sync.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let draft = |id: &str, subject: &str| {
            format!(
                r#"{{"id":"{id}","conversationId":"c-{id}","subject":"{subject}",
                   "receivedDateTime":"2026-07-01T10:00:00Z","isRead":false,"hasAttachments":false,
                   "body":{{"contentType":"html","content":"<p>hi</p>"}},
                   "toRecipients":[{{"emailAddress":{{"address":"dest@example.com","name":"D"}}}}]}}"#
            )
        };
        // Page 2 lives at its own path; the client must follow the link verbatim.
        Mock::given(method("GET"))
            .and(path("/drafts-page-2"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(r#"{{"value":[{}]}}"#, draft("d-2", "Second")),
                "application/json",
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/drafts/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(
                    r#"{{"value":[{}],"@odata.nextLink":"{}/drafts-page-2"}}"#,
                    draft("d-1", "First"),
                    server.uri()
                ),
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = EmailProvider::list_drafts(&client, &std::collections::HashMap::new())
            .await
            .expect("pull");

        assert_eq!(
            pull.present_ids,
            vec!["d-1".to_string(), "d-2".to_string()],
            "page 2 drafts must reach the prune keep-list"
        );
        assert_eq!(pull.changed.len(), 2, "both pages' drafts are returned as content");
    }

    /// Mount a one-page Drafts listing.
    async fn mount_drafts(server: &wiremock::MockServer, value: serde_json::Value) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/drafts/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "value": value })))
            .mount(server)
            .await;
    }

    fn draft_json(id: &str, change_key: &str, has_attachments: bool, html: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "changeKey": change_key,
            "conversationId": format!("c-{id}"),
            "subject": "With a file",
            "receivedDateTime": "2026-07-01T10:00:00Z",
            "isRead": false,
            "hasAttachments": has_attachments,
            "body": { "contentType": "html", "content": html },
            "toRecipients": [{ "emailAddress": { "address": "dest@example.com", "name": "D" } }],
        })
    }

    async fn attachment_listings(server: &wiremock::MockServer) -> usize {
        server
            .received_requests()
            .await
            .unwrap_or_default()
            .iter()
            .filter(|r| r.url.path().ends_with("/attachments"))
            .count()
    }

    /// The read-back after each push stores what the pull returns, so a pulled
    /// draft without its blind copies would lose them (#270).
    #[tokio::test]
    async fn a_pulled_draft_keeps_its_blind_copies() {
        let server = wiremock::MockServer::start().await;
        let mut draft = draft_json("d-1", "ck-1", false, "<p>hi</p>");
        draft["bccRecipients"] = serde_json::json!([{ "emailAddress": { "address": "hidden@example.com" } }]);
        mount_drafts(&server, serde_json::json!([draft])).await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = EmailProvider::list_drafts(&client, &std::collections::HashMap::new())
            .await
            .expect("pull");

        assert_eq!(pull.changed[0].bcc_addresses, vec!["hidden@example.com".to_string()]);
    }

    #[tokio::test]
    async fn a_draft_reports_its_attachments_under_its_own_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        mount_drafts(
            &server,
            serde_json::json!([draft_json("d-1", "ck-1", true, "<p>hi</p>")]),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/me/messages/d-1/attachments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "value": [
                { "@odata.type": "#microsoft.graph.fileAttachment", "id": "att-1", "name": "report.pdf",
                  "contentType": "application/pdf", "size": 2048, "contentBytes": "aGk=" },
                { "@odata.type": "#microsoft.graph.fileAttachment", "id": "att-2", "name": "large.zip",
                  "contentType": "application/zip", "size": 9000000 },
            ]})))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = EmailProvider::list_drafts(&client, &std::collections::HashMap::new())
            .await
            .expect("pull");

        let draft = &pull.changed[0];
        assert_eq!(draft.provider_message_id.as_deref(), Some("ck-1"), "the change token");
        assert_eq!(draft.attachments.len(), 2);
        assert_eq!(draft.attachments[0].message_id, "d-1", "a Graph draft is a message");
        assert_eq!(draft.attachments[0].filename, "report.pdf");
        assert_eq!(draft.attachments[0].inline_data.as_deref(), Some("aGk="));
        assert_eq!(draft.attachments[1].attachment_id, "att-2");
        assert_eq!(draft.attachments[1].inline_data, None, "fetched on demand");
    }

    #[tokio::test]
    async fn a_draft_with_no_attachments_costs_no_extra_call() {
        let server = wiremock::MockServer::start().await;
        mount_drafts(
            &server,
            serde_json::json!([draft_json("d-1", "ck-1", false, "<p>hi</p>")]),
        )
        .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = EmailProvider::list_drafts(&client, &std::collections::HashMap::new())
            .await
            .expect("pull");

        assert!(pull.changed[0].attachments.is_empty());
        assert_eq!(attachment_listings(&server).await, 0);
    }

    #[tokio::test]
    async fn an_inline_only_draft_is_asked_for_its_attachments() {
        // `hasAttachments` leaves inline attachments out, and updating a draft
        // removes every attachment it has.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        mount_drafts(
            &server,
            serde_json::json!([draft_json("d-1", "ck-1", false, r#"<img src="cid:logo">"#)]),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/me/messages/d-1/attachments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "value": [
                { "@odata.type": "#microsoft.graph.fileAttachment", "id": "att-1", "name": "logo.png",
                  "contentType": "image/png", "contentId": "logo", "isInline": true, "contentBytes": "aGk=" },
            ]})))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = EmailProvider::list_drafts(&client, &std::collections::HashMap::new())
            .await
            .expect("pull");

        assert_eq!(pull.changed[0].attachments[0].filename, "logo.png");
    }

    #[tokio::test]
    async fn a_non_file_attachment_is_reported_with_no_way_to_download_it() {
        // Mail skips these. A draft must not: it would look complete, and the
        // next edit would delete the attachment upstream.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        mount_drafts(
            &server,
            serde_json::json!([draft_json("d-1", "ck-1", true, "<p>hi</p>")]),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/me/messages/d-1/attachments"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "value": [
                { "@odata.type": "#microsoft.graph.itemAttachment", "id": "att-1", "name": "Forwarded" },
            ]})))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = EmailProvider::list_drafts(&client, &std::collections::HashMap::new())
            .await
            .expect("pull");

        let attachment = &pull.changed[0].attachments[0];
        assert_eq!(attachment.filename, "Forwarded");
        assert_eq!(attachment.attachment_id, "");
        assert_eq!(attachment.inline_data, None);
    }

    #[tokio::test]
    async fn an_unchanged_draft_is_not_asked_for_its_attachments_again() {
        let server = wiremock::MockServer::start().await;
        mount_drafts(
            &server,
            serde_json::json!([draft_json("d-1", "ck-1", true, "<p>hi</p>")]),
        )
        .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let known = [("d-1".to_string(), "ck-1".to_string())].into_iter().collect();
        let pull = EmailProvider::list_drafts(&client, &known).await.expect("pull");

        assert!(pull.changed.is_empty());
        assert_eq!(
            pull.present_ids,
            vec!["d-1".to_string()],
            "still kept by the prune pass"
        );
        assert_eq!(attachment_listings(&server).await, 0);
    }

    #[tokio::test]
    async fn a_draft_listed_without_a_change_key_is_always_read() {
        let server = wiremock::MockServer::start().await;
        let mut draft = draft_json("d-1", "unused", false, "<p>hi</p>");
        draft.as_object_mut().expect("object").remove("changeKey");
        mount_drafts(&server, serde_json::json!([draft])).await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let known = [("d-1".to_string(), "ck-1".to_string())].into_iter().collect();
        let pull = EmailProvider::list_drafts(&client, &known).await.expect("pull");

        assert_eq!(pull.changed.len(), 1);
    }

    #[tokio::test]
    async fn a_draft_whose_attachments_cannot_be_listed_is_left_for_the_next_pull() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        mount_drafts(
            &server,
            serde_json::json!([
                draft_json("d-1", "ck-1", true, "<p>hi</p>"),
                draft_json("d-2", "ck-2", false, "<p>hi</p>")
            ]),
        )
        .await;
        Mock::given(method("GET"))
            .and(path("/me/messages/d-1/attachments"))
            .respond_with(ResponseTemplate::new(403).set_body_string("{}"))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let pull = EmailProvider::list_drafts(&client, &std::collections::HashMap::new())
            .await
            .expect("pull");

        let changed: Vec<&str> = pull.changed.iter().map(|d| d.provider_draft_id.as_str()).collect();
        assert_eq!(changed, vec!["d-2"], "it must not be stored as attachment-free");
        assert_eq!(
            pull.present_ids,
            vec!["d-1".to_string(), "d-2".to_string()],
            "and it is still upstream, so it must not be pruned"
        );
    }

    #[tokio::test]
    async fn a_self_referential_next_link_aborts_instead_of_looping() {
        // A stuck $skiptoken would otherwise spin the sync task forever. Failing
        // is also safer than stopping early: a partial list would drive the
        // prune pass into deleting drafts it simply never saw.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let uri = server.uri();
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/drafts/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                format!(r#"{{"value":[],"@odata.nextLink":"{uri}/me/mailFolders/drafts/messages"}}"#),
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let err = EmailProvider::list_drafts(&client, &std::collections::HashMap::new())
            .await
            .expect_err("must not loop forever");
        assert!(
            err.to_string().to_lowercase().contains("too many pages"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn inbox_list_url_targets_inbox_folder_not_whole_mailbox() {
        // `/me/messages` spans every folder — including Archive, where decade-
        // old mail lives. A fresh inbox sync that queried it surfaced 2007
        // emails. Scope the inbox pass to the Inbox folder instead.
        let url = build_inbox_list_url(GRAPH_API_BASE, 100, Some(0), None);
        assert!(url.contains("/me/mailFolders/inbox/messages"), "got: {url}");
        assert!(
            !url.contains("/me/messages?"),
            "must not query the whole mailbox: {url}"
        );
    }

    #[test]
    fn inbox_list_url_filter_is_orderby_compatible() {
        // Graph rejects `$orderby=receivedDateTime` combined with a `$filter`
        // on any other property (error `InefficientFilter`), silently dropping
        // the sort order and interleaving ancient mail. The only filter allowed
        // alongside the receivedDateTime sort is receivedDateTime itself.
        let url = build_inbox_list_url(GRAPH_API_BASE, 100, Some(0), Some(1_700_000_000));
        assert!(url.contains("$orderby=receivedDateTime desc"), "orderby missing: {url}");
        assert!(
            !url.contains("parentFolderId"),
            "parentFolderId filter breaks the sort order: {url}"
        );
        // The receivedDateTime bound is present (url-encoded space → %20).
        assert!(url.contains("receivedDateTime%20ge"), "got: {url}");
    }

    #[test]
    fn attachments_list_url_filters_on_has_attachments_across_folders() {
        let url = build_attachments_list_url(GRAPH_API_BASE);
        assert!(url.starts_with(&format!("{GRAPH_API_BASE}/me/messages?")), "{url}");
        assert!(url.contains("$select=id"), "{url}");
        assert!(url.contains("$filter=hasAttachments%20eq%20true"), "{url}");
    }

    #[test]
    fn inbox_list_url_omits_filter_when_unbounded() {
        let url = build_inbox_list_url(GRAPH_API_BASE, 50, None, None);
        assert!(!url.contains("$filter="), "no filter expected without bounds: {url}");
        assert!(url.contains("$orderby=receivedDateTime desc"), "got: {url}");
    }

    #[test]
    fn unix_to_iso_round_trips() {
        let ts = 1_700_000_000;
        let iso = unix_to_iso(ts);
        assert_eq!(parse_iso_to_unix(&iso), Some(ts));
    }

    #[test]
    fn parse_iso_handles_offset() {
        // Graph typically returns `Z` but we should still accept `+00:00`.
        assert_eq!(parse_iso_to_unix("2025-01-02T15:04:05+00:00"), Some(1_735_830_245));
    }

    #[test]
    fn plain_text_to_html_escapes_and_breaks() {
        let html = plain_text_to_html("line1\nline2 <script>\n");
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("line1<br>"));
        assert!(html.contains("line2"));
    }

    #[test]
    fn category_maps_focused_to_primary() {
        let msg = GraphMessage {
            id: "m1".to_string(),
            change_key: None,
            conversation_id: Some("c1".to_string()),
            internet_message_id: None,
            subject: Some("hi".to_string()),
            body_preview: None,
            body: None,
            from: None,
            to_recipients: None,
            cc_recipients: None,
            bcc_recipients: None,
            received_date_time: Some("2025-01-02T15:04:05Z".to_string()),
            is_read: Some(true),
            has_attachments: Some(false),
            inference_classification: Some("focused".to_string()),
            internet_message_headers: None,
            flag: None,
        };
        let (email, cat) = parse_message(msg);
        assert_eq!(cat, EmailCategory::Primary);
        assert_eq!(email.category, "primary");
        assert_eq!(email.thread_id, "c1");
        assert!(email.is_read);
    }

    #[test]
    fn only_a_flagged_follow_up_reads_as_starred() {
        for (status, starred) in [
            (Some("flagged"), true),
            (Some("notFlagged"), false),
            (Some("complete"), false),
            (None, false),
        ] {
            assert_eq!(graph_flag_is_starred(status), starred, "{status:?}");
        }
        let msg: GraphMessage = serde_json::from_value(serde_json::json!({
            "id": "m1", "isRead": true, "flag": { "flagStatus": "flagged" }
        }))
        .expect("message");
        assert!(parse_message(msg).0.is_starred);
    }

    #[test]
    fn category_maps_other_to_updates() {
        let msg = GraphMessage {
            id: "m1".to_string(),
            change_key: None,
            conversation_id: None, // also tests thread_id fallback
            internet_message_id: None,
            subject: None,
            body_preview: Some("preview text".to_string()),
            body: Some(GraphBody {
                content_type: Some("text".to_string()),
                content: Some("hello\nworld".to_string()),
            }),
            from: Some(GraphRecipientWrapper {
                email_address: Some(GraphEmailAddress {
                    name: Some("Alice".to_string()),
                    address: Some("alice@example.com".to_string()),
                }),
            }),
            to_recipients: None,
            cc_recipients: None,
            bcc_recipients: None,
            received_date_time: None,
            is_read: None,
            has_attachments: None,
            inference_classification: Some("other".to_string()),
            internet_message_headers: None,
            flag: None,
        };
        let (email, cat) = parse_message(msg);
        assert_eq!(cat, EmailCategory::Updates);
        assert_eq!(email.sender, "Alice");
        assert_eq!(email.sender_email, "alice@example.com");
        assert_eq!(email.thread_id, "m1", "falls back to id when conversationId missing");
        assert_eq!(email.snippet, "preview text");
        assert!(email.body.contains("hello<br>"));
        assert!(!email.is_read);
    }

    #[test]
    fn retry_after_parses_seconds() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("Retry-After", "12".parse().unwrap());
        assert_eq!(retry_after_ms(&headers), Some(12_000));
    }

    #[test]
    fn retryable_statuses() {
        assert!(is_retryable_graph_status(StatusCode::TOO_MANY_REQUESTS));
        assert!(is_retryable_graph_status(StatusCode::SERVICE_UNAVAILABLE));
        assert!(is_retryable_graph_status(StatusCode::GATEWAY_TIMEOUT));
        assert!(!is_retryable_graph_status(StatusCode::BAD_REQUEST));
        assert!(!is_retryable_graph_status(StatusCode::FORBIDDEN));
        assert!(!is_retryable_graph_status(StatusCode::NOT_FOUND));
    }

    #[test]
    fn format_graph_error_extracts_code_message() {
        let body = r#"{"error":{"code":"InvalidAuthenticationToken","message":"Access token has expired"}}"#;
        let msg = format_graph_error(StatusCode::UNAUTHORIZED, body);
        assert!(msg.contains("InvalidAuthenticationToken"));
        assert!(msg.contains("expired"));
    }

    /// Graph names the error without its status, and a throttled download of an
    /// image passed for a refused one: the message was stored without it.
    #[test]
    fn a_throttled_answer_is_transient_whatever_its_body() {
        for body in [r#"{"error":{"code":"TooManyRequests","message":"Slow down"}}"#, "busy"] {
            for (status, transient) in [
                (StatusCode::TOO_MANY_REQUESTS, true),
                (StatusCode::SERVICE_UNAVAILABLE, true),
                (StatusCode::FORBIDDEN, false),
            ] {
                let error = AppError::SyncError(format_graph_error(status, body));
                assert_eq!(is_transient_attachment_error(&error), transient, "{error}");
            }
        }
    }

    #[tokio::test]
    async fn an_attachment_page_on_another_host_is_not_requested() {
        let elsewhere = wiremock::MockServer::start().await;
        let listing = serde_json::json!({
            "value": [], "@odata.nextLink": format!("{}/page-2", elsewhere.uri()),
        });
        let (client, _server) = serving_inline_message(r#"<img src="cid:logo">"#, listing).await;

        let found = client.list_attachments("m-1").await.expect("first page");

        assert!(found.cut_short.is_some());
        assert!(elsewhere.received_requests().await.unwrap_or_default().is_empty());
    }

    #[test]
    fn format_graph_error_falls_back_to_raw_body() {
        let msg = format_graph_error(StatusCode::BAD_GATEWAY, "nginx fail");
        assert!(msg.contains("502"));
        assert!(msg.contains("nginx fail"));
    }

    #[test]
    fn batch_states_read_the_flag_a_missing_id_and_skip_everything_else() {
        let chunk: Vec<String> = ["read", "unread", "gone", "throttled", "unanswered", "malformed"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // Out of order on purpose: Graph does not answer in request order.
        let envelope = serde_json::json!({ "responses": [
            { "id": "2", "status": 404, "body": { "error": { "code": "ErrorItemNotFound" } } },
            { "id": "0", "status": 200, "body": { "id": "read", "isRead": true, "flag": { "flagStatus": "flagged" } } },
            { "id": "3", "status": 429, "body": {} },
            { "id": "1", "status": 200, "body": { "id": "unread", "isRead": false, "flag": { "flagStatus": "notFlagged" } } },
            { "id": "5", "status": 200, "body": { "id": "malformed" } },
            { "id": "9", "status": 404 },
        ]});

        let mut states = states_from_batch(&chunk, &envelope);
        states.sort_by(|a, b| a.0.cmp(&b.0));

        assert_eq!(
            states,
            vec![
                ("gone".to_string(), provider::RemoteMessageState::Missing),
                (
                    "read".to_string(),
                    provider::RemoteMessageState::Present {
                        is_read: true,
                        is_starred: Some(true)
                    }
                ),
                (
                    "unread".to_string(),
                    provider::RemoteMessageState::Present {
                        is_read: false,
                        is_starred: Some(false)
                    }
                ),
            ],
            "a throttled, unanswered or malformed slot says nothing about its message"
        );
    }

    #[tokio::test]
    async fn state_refresh_asks_for_is_read_in_batches_of_twenty() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/$batch"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"responses":[{"id":"0","status":200,"body":{"id":"x","isRead":true}},{"id":"1","status":404}]}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let ids: Vec<String> = (0..25).map(|i| format!("m-{i}")).collect();
        let states = EmailProvider::fetch_message_states(&client, &ids)
            .await
            .expect("refresh")
            .expect("supported");

        let requests = server.received_requests().await.expect("requests");
        assert_eq!(requests.len(), 2, "25 ids = one batch of 20 and one of 5");
        let first: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("json body");
        assert_eq!(first["requests"].as_array().map(Vec::len), Some(20));
        assert_eq!(first["requests"][0]["url"], "/me/messages/m-0?$select=id,isRead,flag");
        // Slot 0 and 1 of each batch were answered; the rest are unknown.
        assert_eq!(states.len(), 4);
        assert_eq!(
            states.get("m-0"),
            Some(&provider::RemoteMessageState::Present {
                is_read: true,
                is_starred: None
            }),
            "an answer without a flag says nothing about the star"
        );
        assert_eq!(states.get("m-21"), Some(&provider::RemoteMessageState::Missing));
        assert_eq!(states.get("m-5"), None);
    }

    #[tokio::test]
    async fn marking_read_patches_is_read_on_the_message() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path("/me/messages/m-1"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"id":"m-1"}"#, "application/json"))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        EmailProvider::set_read_state(&client, "m-1", true)
            .await
            .expect("mark read");
        EmailProvider::set_read_state(&client, "m-1", false)
            .await
            .expect("mark unread");

        let requests = server.received_requests().await.expect("requests");
        let bodies: Vec<serde_json::Value> = requests
            .iter()
            .map(|r| serde_json::from_slice(&r.body).expect("json body"))
            .collect();
        assert_eq!(
            bodies,
            vec![
                serde_json::json!({ "isRead": true }),
                serde_json::json!({ "isRead": false })
            ]
        );
    }

    #[tokio::test]
    async fn starring_patches_the_follow_up_flag() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .and(path("/me/messages/m-1"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"id":"m-1"}"#, "application/json"))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        EmailProvider::set_starred(&client, "m-1", true).await.expect("star");
        EmailProvider::set_starred(&client, "m-1", false).await.expect("unstar");

        let requests = server.received_requests().await.expect("requests");
        let bodies: Vec<serde_json::Value> = requests
            .iter()
            .map(|r| serde_json::from_slice(&r.body).expect("json body"))
            .collect();
        assert_eq!(
            bodies,
            vec![
                serde_json::json!({ "flag": { "flagStatus": "flagged" } }),
                serde_json::json!({ "flag": { "flagStatus": "notFlagged" } })
            ]
        );
    }

    #[tokio::test]
    async fn archiving_moves_to_the_archive_folder_and_reports_the_new_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/messages/m-3/move"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_raw(r#"{"id":"m-3-archived","conversationId":"c-1"}"#, "application/json"),
            )
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let location = EmailProvider::archive_message(&client, "m-3", None)
            .await
            .expect("archive");

        assert_eq!(
            location,
            provider::MessageLocation {
                id: "m-3-archived".to_string(),
                mailbox: "archive".to_string(),
            }
        );
        let requests = server.received_requests().await.expect("requests");
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("json body");
        assert_eq!(body, serde_json::json!({ "destinationId": "archive" }));
    }

    #[tokio::test]
    async fn moving_to_spam_moves_to_the_junk_folder_and_reports_the_new_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/messages/m-5/move"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_raw(r#"{"id":"m-5-junk","conversationId":"c-3"}"#, "application/json"),
            )
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let location = EmailProvider::move_to_spam(&client, "m-5", None).await.expect("spam");

        assert_eq!(
            location,
            provider::MessageLocation {
                id: "m-5-junk".to_string(),
                mailbox: "spam".to_string(),
            }
        );
        let requests = server.received_requests().await.expect("requests");
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("json body");
        assert_eq!(body, serde_json::json!({ "destinationId": "junkemail" }));
    }

    #[tokio::test]
    async fn moving_to_the_inbox_moves_to_the_inbox_folder_and_reports_the_new_id() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/messages/m-4/move"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_raw(r#"{"id":"m-4-back","conversationId":"c-2"}"#, "application/json"),
            )
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let moved = EmailProvider::move_message(&client, "m-4", None, &provider::MoveTarget::Inbox)
            .await
            .expect("move")
            .expect("new id reported");

        assert_eq!(moved.id, "m-4-back");
        assert_eq!(moved.thread_id, "c-2");
        let requests = server.received_requests().await.expect("requests");
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("json body");
        assert_eq!(body, serde_json::json!({ "destinationId": "inbox" }));
        assert!(
            EmailProvider::move_message(&client, "m-4", None, &provider::MoveTarget::Folder("x".into()))
                .await
                .is_err(),
            "Outlook has no custom-folder moves here"
        );
    }

    #[tokio::test]
    async fn trashing_moves_the_message_to_deleted_items() {
        // A move, never `DELETE /me/messages/{id}`: the message must stay
        // recoverable from the account's Deleted Items.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/messages/m-3/move"))
            .respond_with(ResponseTemplate::new(201).set_body_raw(r#"{"id":"m-3-moved"}"#, "application/json"))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        EmailProvider::trash_message(&client, "m-3", None).await.expect("trash");

        let requests = server.received_requests().await.expect("requests");
        assert_eq!(requests.len(), 1);
        let body: serde_json::Value = serde_json::from_slice(&requests[0].body).expect("json body");
        assert_eq!(body, serde_json::json!({ "destinationId": "deleteditems" }));
    }

    // Graph re-keys a message whenever it changes folder, so an id stored
    // from Deleted Items or Junk can only name a message still there: the
    // per-message `permanentDelete` cannot reach another folder.
    #[tokio::test]
    async fn deleting_forever_posts_permanent_delete_per_message() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/messages/m-1/permanentDelete"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/me/messages/m-2/permanentDelete"))
            .respond_with(ResponseTemplate::new(404).set_body_raw(
                r#"{"error":{"code":"ErrorItemNotFound","message":"The specified object was not found in the store."}}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let target = |id: &str| provider::DeleteForeverTarget {
            id: id.to_string(),
            message_id_header: None,
        };
        let results = EmailProvider::delete_forever(
            &client,
            provider::DeleteForeverFolder::Trash,
            &[target("m-1"), target("m-2")],
        )
        .await
        .expect("answered per message");

        assert!(
            matches!(results[..], [Ok(()), Err(AppError::NotFound(_))]),
            "got {results:?}"
        );
        let requests = server.received_requests().await.expect("requests");
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|r| r.url.path().ends_with("/permanentDelete")));
    }

    // Signed out: every further request would be refused the same way, so
    // the rest of the batch is reported without being sent.
    #[tokio::test]
    async fn deleting_forever_stops_sending_once_the_session_is_refused() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let target = |id: &str| provider::DeleteForeverTarget {
            id: id.to_string(),
            message_id_header: None,
        };
        let results = EmailProvider::delete_forever(
            &client,
            provider::DeleteForeverFolder::Spam,
            &[target("m-1"), target("m-2")],
        )
        .await
        .expect("answered per message");

        assert!(
            matches!(results[..], [Err(AppError::AuthError(_)), Err(AppError::SyncError(_))]),
            "got {results:?}"
        );
        assert_eq!(server.received_requests().await.expect("requests").len(), 1);
    }

    #[tokio::test]
    async fn a_write_to_a_message_graph_no_longer_has_is_reported_as_not_found() {
        // Graph re-keys a message on every move, so an id stored before the
        // user filed the message elsewhere answers 404. Callers tell that
        // apart from an outage: it is not worth retrying.
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("PATCH"))
            .respond_with(ResponseTemplate::new(404).set_body_raw(
                r#"{"error":{"code":"ErrorItemNotFound","message":"The specified object was not found in the store."}}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let err = EmailProvider::set_read_state(&client, "stale-id", true)
            .await
            .expect_err("404");

        assert!(matches!(err, AppError::NotFound(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn a_trash_that_fails_with_a_server_error_is_not_resent() {
        // The move may have been carried out; replaying it would address an id
        // Graph has already retired.
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        assert!(EmailProvider::trash_message(&client, "m-3", None).await.is_err());
        assert_eq!(server.received_requests().await.expect("requests").len(), 1);
    }

    #[tokio::test]
    async fn locate_message_finds_a_moved_message_by_its_internet_message_id() {
        // Graph re-keys a message when it is moved, so the id stored locally
        // 404s and only the Message-ID header can find it again.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/inbox/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"value":[{"id":"new-id","conversationId":"c-1"}]}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let located = EmailProvider::locate_message(&client, "old-id", Some("<m-1@example.com>"))
            .await
            .expect("locate")
            .expect("found");

        assert_eq!(located.id, "new-id", "the row must be re-keyed to the new Graph id");
        assert_eq!(located.mailbox, "inbox");
    }

    #[tokio::test]
    async fn locate_message_is_none_when_no_folder_holds_the_message() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"value":[]}"#, "application/json"))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());

        assert_eq!(
            EmailProvider::locate_message(&client, "old-id", Some("<m-1@example.com>"))
                .await
                .expect("locate"),
            None
        );
    }

    #[tokio::test]
    async fn locate_message_finds_a_message_moved_to_the_archive_folder() {
        // Graph's `archive` well-known folder, filed under EmailOps' own
        // `archive` mailbox — the place the app's Archive action puts it.
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        for empty in [
            "/me/mailFolders/inbox/messages",
            "/me/mailFolders/deleteditems/messages",
        ] {
            Mock::given(method("GET"))
                .and(path(empty))
                .respond_with(ResponseTemplate::new(200).set_body_raw(r#"{"value":[]}"#, "application/json"))
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/me/mailFolders/archive/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"{"value":[{"id":"archived-id","conversationId":"c-1"}]}"#,
                "application/json",
            ))
            .mount(&server)
            .await;

        let client = OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri());
        let located = EmailProvider::locate_message(&client, "old-id", Some("<m-1@example.com>"))
            .await
            .expect("locate")
            .expect("found");

        assert_eq!(located.id, "archived-id");
        assert_eq!(located.mailbox, "archive");
    }

    // ── Attachments that do not fit in one request ────────────────────────

    use crate::sync::outlook_upload::{INLINE_ATTACHMENT_LIMIT, MAX_ATTACHMENT_SIZE, UPLOAD_CHUNK_SIZE};
    use crate::sync::provider::EmailAttachment;
    use base64::Engine as _;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    /// Two ranges: one full chunk and a rest.
    const LARGE: usize = UPLOAD_CHUNK_SIZE as usize + 500_000;
    // Large enough to need an upload session.
    const _: () = assert!(LARGE as u64 >= INLINE_ATTACHMENT_LIMIT);

    fn content(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    fn file(name: &str, len: usize) -> EmailAttachment {
        EmailAttachment {
            filename: name.to_string(),
            mime_type: "application/octet-stream".to_string(),
            data: base64::engine::general_purpose::STANDARD.encode(content(len)),
            content_id: None,
            is_inline: false,
        }
    }

    fn range_header(start: usize, end: usize, total: usize) -> String {
        format!("bytes {}-{}/{}", start, end - 1, total)
    }

    fn client_for(server: &MockServer) -> OutlookClient {
        OutlookClient::new("tok".into(), None, None, None).with_base_url(server.uri())
    }

    async fn mount_json(server: &MockServer, verb: &str, at: &str, status: u16, body: serde_json::Value) {
        Mock::given(method(verb))
            .and(path(at))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .mount(server)
            .await;
    }

    /// A draft `d1`, an upload session for it at `/upload/d1`, and the two
    /// ranges of a [`LARGE`] file accepted.
    async fn mount_large_upload(server: &MockServer) {
        mount_json(
            server,
            "POST",
            "/me/messages/d1/attachments/createUploadSession",
            201,
            serde_json::json!({
                "uploadUrl": format!("{}/upload/d1", server.uri()),
                "expirationDateTime": "2026-09-30T20:00:00Z",
                "nextExpectedRanges": ["0-"],
            }),
        )
        .await;
        Mock::given(method("PUT"))
            .and(path("/upload/d1"))
            .and(header(
                "content-range",
                range_header(0, UPLOAD_CHUNK_SIZE as usize, LARGE).as_str(),
            ))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "nextExpectedRanges": [UPLOAD_CHUNK_SIZE.to_string()] })),
            )
            .mount(server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/upload/d1"))
            .and(header(
                "content-range",
                range_header(UPLOAD_CHUNK_SIZE as usize, LARGE, LARGE).as_str(),
            ))
            .respond_with(ResponseTemplate::new(201))
            .mount(server)
            .await;
    }

    /// Run a scenario that uploads, holding the log seam and returning what it
    /// logged: an upload reports to the output panel through the process
    /// logger, whose events other tests count. A sync test on its own
    /// runtime, because the guard must not be held across an await.
    fn with_log_seam<F: std::future::Future>(scenario: F) -> Vec<AppLogEvent> {
        let _seam = crate::services::events::seam_test_lock();
        let logger = crate::services::logger::install_for_testing();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime")
            .block_on(scenario);
        crate::services::logger::install(std::sync::Arc::new(crate::services::logger::NoopLogger));
        logger.events()
    }

    /// `METHOD /path` of every request the server saw, in order.
    async fn requests(server: &MockServer) -> Vec<String> {
        server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| format!("{} {}", r.method, r.url.path()))
            .collect()
    }

    async fn requests_to(server: &MockServer, verb: &str, at: &str) -> Vec<Request> {
        server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.method.as_str() == verb && r.url.path() == at)
            .collect()
    }

    async fn send_new(client: &OutlookClient, attachments: &[EmailAttachment]) -> Result<provider::SentMessageMeta> {
        client
            .send_new_email(
                "me@example.com",
                &["them@example.com".to_string()],
                &[],
                &[],
                "Files",
                &EmailBody::plain("see attached"),
                attachments,
            )
            .await
    }

    #[tokio::test]
    async fn a_small_attachment_still_travels_in_the_send_request() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/sendMail"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&server)
            .await;
        let small = file("notes.txt", 2_000);

        send_new(&client_for(&server), std::slice::from_ref(&small))
            .await
            .expect("sent");

        assert_eq!(requests(&server).await, vec!["POST /me/sendMail"]);
        let body: serde_json::Value =
            serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
        assert_eq!(body["message"]["attachments"][0]["contentBytes"], small.data);
    }

    #[test]
    fn a_large_attachment_is_uploaded_in_ranges_to_a_draft_that_is_then_sent() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_large_upload(&server).await;
            Mock::given(method("POST"))
                .and(path("/me/messages/d1/send"))
                .respond_with(ResponseTemplate::new(202))
                .mount(&server)
                .await;

            send_new(&client_for(&server), &[file("video.bin", LARGE)])
                .await
                .expect("sent");

            assert_eq!(
                requests(&server).await,
                vec![
                    "POST /me/messages",
                    "POST /me/messages/d1/attachments/createUploadSession",
                    "PUT /upload/d1",
                    "PUT /upload/d1",
                    "POST /me/messages/d1/send",
                ]
            );
            // The draft carries the message, not the file.
            let draft: serde_json::Value =
                serde_json::from_slice(&requests_to(&server, "POST", "/me/messages").await[0].body).unwrap();
            assert_eq!(draft["subject"], "Files");
            assert!(draft.get("attachments").is_none(), "{draft}");
            // The session describes the file.
            let session: serde_json::Value = serde_json::from_slice(
                &requests_to(&server, "POST", "/me/messages/d1/attachments/createUploadSession").await[0].body,
            )
            .unwrap();
            assert_eq!(session["AttachmentItem"]["attachmentType"], "file");
            assert_eq!(session["AttachmentItem"]["name"], "video.bin");
            assert_eq!(session["AttachmentItem"]["size"], LARGE);
            // The ranges are the file's bytes, in order, without the bearer token.
            let puts = requests_to(&server, "PUT", "/upload/d1").await;
            let uploaded: Vec<u8> = puts.iter().flat_map(|r| r.body.clone()).collect();
            assert_eq!(uploaded, content(LARGE));
            for put in &puts {
                assert!(
                    put.headers.get("authorization").is_none(),
                    "the upload URL is pre-authenticated"
                );
                assert_eq!(put.headers.get("content-type").unwrap(), "application/octet-stream");
                assert_eq!(
                    put.headers.get("content-length").unwrap().to_str().unwrap(),
                    put.body.len().to_string()
                );
            }
        });
    }

    #[test]
    fn a_failed_range_is_sent_again() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            // The first range is refused once with a retryable status.
            Mock::given(method("PUT"))
                .and(path("/upload/d1"))
                .respond_with(ResponseTemplate::new(503))
                .up_to_n_times(1)
                .mount(&server)
                .await;
            mount_large_upload(&server).await;
            Mock::given(method("POST"))
                .and(path("/me/messages/d1/send"))
                .respond_with(ResponseTemplate::new(202))
                .mount(&server)
                .await;

            send_new(&client_for(&server), &[file("video.bin", LARGE)])
                .await
                .expect("sent");

            let ranges: Vec<String> = requests_to(&server, "PUT", "/upload/d1")
                .await
                .iter()
                .map(|r| r.headers.get("content-range").unwrap().to_str().unwrap().to_string())
                .collect();
            let first = range_header(0, UPLOAD_CHUNK_SIZE as usize, LARGE);
            assert_eq!(
                ranges,
                vec![
                    first.clone(),
                    first,
                    range_header(UPLOAD_CHUNK_SIZE as usize, LARGE, LARGE)
                ]
            );
            assert_eq!(requests_to(&server, "POST", "/me/messages/d1/send").await.len(), 1);
        });
    }

    #[test]
    fn the_upload_continues_where_graph_says() {
        with_log_seam(async {
            // Graph kept less of the first range than was sent.
            let server = MockServer::start().await;
            let kept = 1_000_000usize;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_json(
                &server,
                "POST",
                "/me/messages/d1/attachments/createUploadSession",
                201,
                serde_json::json!({ "uploadUrl": format!("{}/upload/d1", server.uri()), "nextExpectedRanges": ["0-"] }),
            )
            .await;
            Mock::given(method("PUT"))
                .and(path("/upload/d1"))
                .and(header(
                    "content-range",
                    range_header(0, UPLOAD_CHUNK_SIZE as usize, LARGE).as_str(),
                ))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({ "NextExpectedRanges": [format!("{kept}-")] })),
                )
                .mount(&server)
                .await;
            Mock::given(method("PUT"))
                .and(path("/upload/d1"))
                .and(header("content-range", range_header(kept, LARGE, LARGE).as_str()))
                .respond_with(ResponseTemplate::new(201))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/me/messages/d1/send"))
                .respond_with(ResponseTemplate::new(202))
                .mount(&server)
                .await;

            send_new(&client_for(&server), &[file("video.bin", LARGE)])
                .await
                .expect("sent");

            let puts = requests_to(&server, "PUT", "/upload/d1").await;
            assert_eq!(puts.len(), 2);
            assert_eq!(puts[1].body, content(LARGE)[kept..]);
        });
    }

    #[test]
    fn a_refused_range_cancels_the_session_and_removes_the_draft() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_json(
                &server,
                "POST",
                "/me/messages/d1/attachments/createUploadSession",
                201,
                serde_json::json!({ "uploadUrl": format!("{}/upload/d1", server.uri()), "nextExpectedRanges": ["0-"] }),
            )
            .await;
            mount_json(
                &server,
                "PUT",
                "/upload/d1",
                400,
                serde_json::json!({ "error": { "code": "ErrorInvalidRange", "message": "bad range" } }),
            )
            .await;
            for at in ["/upload/d1", "/me/messages/d1"] {
                Mock::given(method("DELETE"))
                    .and(path(at))
                    .respond_with(ResponseTemplate::new(204))
                    .mount(&server)
                    .await;
            }

            let err = send_new(&client_for(&server), &[file("video.bin", LARGE)])
                .await
                .expect_err("the send fails");

            assert!(err.to_string().contains("video.bin"), "{err}");
            assert!(err.to_string().contains("bad range"), "{err}");
            assert_eq!(
                requests(&server).await,
                vec![
                    "POST /me/messages",
                    "POST /me/messages/d1/attachments/createUploadSession",
                    "PUT /upload/d1",
                    "DELETE /upload/d1",
                    "DELETE /me/messages/d1",
                ],
                "nothing is sent, and no draft is left behind"
            );
            let cancel = &requests_to(&server, "DELETE", "/upload/d1").await[0];
            assert!(cancel.headers.get("authorization").is_none());
        });
    }

    #[tokio::test]
    async fn an_attachment_over_the_maximum_is_refused_before_any_request() {
        let server = MockServer::start().await;
        // All-zero content: the size is what matters.
        let symbols = (MAX_ATTACHMENT_SIZE as usize + 3) / 3 * 4;
        let too_large = EmailAttachment {
            data: "A".repeat(symbols),
            ..file("archive.zip", 0)
        };

        let client = client_for(&server);
        let sent = send_new(&client, std::slice::from_ref(&too_large)).await;
        let drafted = client
            .create_draft(
                &[],
                &[],
                &[],
                "Files",
                &EmailBody::plain("x"),
                std::slice::from_ref(&too_large),
            )
            .await;

        for err in [sent.expect_err("refused"), drafted.expect_err("refused")] {
            assert!(matches!(err, AppError::InvalidInput(_)), "{err:?}");
            assert!(err.to_string().contains("archive.zip"), "{err}");
        }
        assert!(requests(&server).await.is_empty());
    }

    #[tokio::test]
    async fn small_attachments_too_big_together_are_added_to_the_draft_one_by_one() {
        let server = MockServer::start().await;
        mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
        mount_json(
            &server,
            "POST",
            "/me/messages/d1/attachments",
            201,
            serde_json::json!({ "id": "a1" }),
        )
        .await;
        Mock::given(method("POST"))
            .and(path("/me/messages/d1/send"))
            .respond_with(ResponseTemplate::new(202))
            .mount(&server)
            .await;
        let half = INLINE_ATTACHMENT_LIMIT as usize / 2;
        let files = [file("one.bin", half), file("two.bin", half)];

        send_new(&client_for(&server), &files).await.expect("sent");

        assert_eq!(
            requests(&server).await,
            vec![
                "POST /me/messages",
                "POST /me/messages/d1/attachments",
                "POST /me/messages/d1/attachments",
                "POST /me/messages/d1/send",
            ]
        );
        let added = requests_to(&server, "POST", "/me/messages/d1/attachments").await;
        let names: Vec<serde_json::Value> = added
            .iter()
            .map(|r| serde_json::from_slice::<serde_json::Value>(&r.body).unwrap()["name"].clone())
            .collect();
        assert_eq!(names, vec!["one.bin", "two.bin"]);
        let first: serde_json::Value = serde_json::from_slice(&added[0].body).unwrap();
        assert_eq!(first["@odata.type"], "#microsoft.graph.fileAttachment");
        assert_eq!(first["contentBytes"], files[0].data);
    }

    #[test]
    fn a_small_file_next_to_a_large_one_is_posted_and_the_large_one_uploaded() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_json(
                &server,
                "POST",
                "/me/messages/d1/attachments",
                201,
                serde_json::json!({ "id": "a1" }),
            )
            .await;
            mount_large_upload(&server).await;
            Mock::given(method("POST"))
                .and(path("/me/messages/d1/send"))
                .respond_with(ResponseTemplate::new(202))
                .mount(&server)
                .await;

            send_new(
                &client_for(&server),
                &[file("notes.txt", 2_000), file("video.bin", LARGE)],
            )
            .await
            .expect("sent");

            assert_eq!(
                requests(&server).await,
                vec![
                    "POST /me/messages",
                    "POST /me/messages/d1/attachments",
                    "POST /me/messages/d1/attachments/createUploadSession",
                    "PUT /upload/d1",
                    "PUT /upload/d1",
                    "POST /me/messages/d1/send",
                ]
            );
        });
    }

    #[test]
    fn a_reply_with_a_large_attachment_goes_through_a_reply_draft() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(
                &server,
                "POST",
                "/me/messages/orig-1/createReply",
                201,
                serde_json::json!({ "id": "d1" }),
            )
            .await;
            mount_large_upload(&server).await;
            Mock::given(method("POST"))
                .and(path("/me/messages/d1/send"))
                .respond_with(ResponseTemplate::new(202))
                .mount(&server)
                .await;

            client_for(&server)
                .send_reply(
                    "me@example.com",
                    &["them@example.com".to_string()],
                    &[],
                    &[],
                    "orig-1",
                    "Re: Files",
                    &EmailBody::plain("here it is"),
                    &[file("video.bin", LARGE)],
                )
                .await
                .expect("sent");

            assert_eq!(
                requests(&server).await,
                vec![
                    "POST /me/messages/orig-1/createReply",
                    "POST /me/messages/d1/attachments/createUploadSession",
                    "PUT /upload/d1",
                    "PUT /upload/d1",
                    "POST /me/messages/d1/send",
                ]
            );
            let reply: serde_json::Value =
                serde_json::from_slice(&requests_to(&server, "POST", "/me/messages/orig-1/createReply").await[0].body)
                    .unwrap();
            assert!(reply["comment"].as_str().unwrap().starts_with("here it is"), "{reply}");
            assert_eq!(
                reply["message"]["toRecipients"][0]["emailAddress"]["address"],
                "them@example.com"
            );
        });
    }

    #[test]
    fn a_send_that_fails_after_the_upload_keeps_the_draft_and_says_so() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_large_upload(&server).await;
            mount_json(
                &server,
                "POST",
                "/me/messages/d1/send",
                500,
                serde_json::json!({ "error": { "code": "InternalServerError", "message": "try later" } }),
            )
            .await;

            let err = send_new(&client_for(&server), &[file("video.bin", LARGE)])
                .await
                .expect_err("the send fails");

            assert!(err.to_string().contains("try later"), "{err}");
            assert!(err.to_string().contains("Drafts"), "{err}");
            assert_eq!(
                requests_to(&server, "POST", "/me/messages/d1/send").await.len(),
                1,
                "a send is never repeated"
            );
            assert!(
                requests_to(&server, "DELETE", "/me/messages/d1").await.is_empty(),
                "it may have been sent: the draft is not removed"
            );
        });
    }

    #[test]
    fn a_new_draft_with_a_large_attachment_is_created_and_then_filled() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_large_upload(&server).await;

            let id = client_for(&server)
                .create_draft(
                    &["them@example.com".to_string()],
                    &[],
                    &[],
                    "Files",
                    &EmailBody::plain("draft").without_footer(),
                    &[file("video.bin", LARGE)],
                )
                .await
                .expect("created");

            assert_eq!(id, "d1");
            assert_eq!(
                requests(&server).await,
                vec![
                    "POST /me/messages",
                    "POST /me/messages/d1/attachments/createUploadSession",
                    "PUT /upload/d1",
                    "PUT /upload/d1",
                ]
            );
        });
    }

    #[test]
    fn a_new_draft_whose_attachment_cannot_be_added_is_removed_again() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_json(
                &server,
                "POST",
                "/me/messages/d1/attachments/createUploadSession",
                400,
                serde_json::json!({ "error": { "code": "ErrorInvalidRequest", "message": "no session" } }),
            )
            .await;
            Mock::given(method("DELETE"))
                .and(path("/me/messages/d1"))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;

            let result = client_for(&server)
                .create_draft(
                    &[],
                    &[],
                    &[],
                    "Files",
                    &EmailBody::plain("draft"),
                    &[file("video.bin", LARGE)],
                )
                .await;

            assert!(result.is_err());
            assert_eq!(requests_to(&server, "DELETE", "/me/messages/d1").await.len(), 1);
        });
    }

    #[test]
    fn updating_a_draft_with_a_large_attachment_replaces_its_attachments() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(
                &server,
                "PATCH",
                "/me/messages/d1",
                200,
                serde_json::json!({ "id": "d1" }),
            )
            .await;
            mount_json(
                &server,
                "GET",
                "/me/messages/d1/attachments",
                200,
                serde_json::json!({ "value": [{ "id": "old-1" }, { "id": "old-2" }] }),
            )
            .await;
            for old in ["old-1", "old-2"] {
                Mock::given(method("DELETE"))
                    .and(path(format!("/me/messages/d1/attachments/{old}")))
                    .respond_with(ResponseTemplate::new(204))
                    .mount(&server)
                    .await;
            }
            mount_large_upload(&server).await;

            let id = client_for(&server)
                .update_draft(
                    "d1",
                    &["them@example.com".to_string()],
                    &[],
                    &[],
                    "Files",
                    &EmailBody::plain("draft").without_footer(),
                    &[file("video.bin", LARGE)],
                )
                .await
                .expect("updated");

            assert_eq!(id, "d1");
            assert_eq!(
                requests(&server).await,
                vec![
                    "PATCH /me/messages/d1",
                    "GET /me/messages/d1/attachments",
                    "POST /me/messages/d1/attachments/createUploadSession",
                    "PUT /upload/d1",
                    "PUT /upload/d1",
                    "DELETE /me/messages/d1/attachments/old-1",
                    "DELETE /me/messages/d1/attachments/old-2",
                ]
            );
            let patch: serde_json::Value =
                serde_json::from_slice(&requests_to(&server, "PATCH", "/me/messages/d1").await[0].body).unwrap();
            assert!(patch.get("attachments").is_none(), "{patch}");
        });
    }

    #[test]
    fn updating_a_draft_with_a_small_attachment_replaces_its_attachments() {
        // The update carries the text only: `attachments` is not a property
        // Graph documents for it, so what it does to a draft's files is unknown.
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(
                &server,
                "PATCH",
                "/me/messages/d1",
                200,
                serde_json::json!({ "id": "d1" }),
            )
            .await;
            mount_json(
                &server,
                "GET",
                "/me/messages/d1/attachments",
                200,
                serde_json::json!({ "value": [{ "id": "old-1" }] }),
            )
            .await;
            Mock::given(method("DELETE"))
                .and(path("/me/messages/d1/attachments/old-1"))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;
            mount_json(
                &server,
                "POST",
                "/me/messages/d1/attachments",
                201,
                serde_json::json!({ "id": "new-1" }),
            )
            .await;

            client_for(&server)
                .update_draft(
                    "d1",
                    &["them@example.com".to_string()],
                    &[],
                    &[],
                    "Files",
                    &EmailBody::plain("draft").without_footer(),
                    &[file("note.txt", 1024)],
                )
                .await
                .expect("updated");

            assert_eq!(
                requests(&server).await,
                vec![
                    "PATCH /me/messages/d1",
                    "GET /me/messages/d1/attachments",
                    "POST /me/messages/d1/attachments",
                    "DELETE /me/messages/d1/attachments/old-1",
                ]
            );
            let patch: serde_json::Value =
                serde_json::from_slice(&requests_to(&server, "PATCH", "/me/messages/d1").await[0].body).unwrap();
            assert!(patch.get("attachments").is_none(), "{patch}");
        });
    }

    #[test]
    fn failed_attachment_upload_during_update_draft_preserves_existing_attachments() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(
                &server,
                "PATCH",
                "/me/messages/d1",
                200,
                serde_json::json!({ "id": "d1" }),
            )
            .await;
            mount_json(
                &server,
                "GET",
                "/me/messages/d1/attachments",
                200,
                serde_json::json!({ "value": [{ "id": "old-1" }] }),
            )
            .await;
            mount_json(
                &server,
                "POST",
                "/me/messages/d1/attachments",
                400,
                serde_json::json!({ "error": { "message": "upload rejected" } }),
            )
            .await;

            let err = client_for(&server)
                .update_draft(
                    "d1",
                    &["them@example.com".to_string()],
                    &[],
                    &[],
                    "Files",
                    &EmailBody::plain("draft").without_footer(),
                    &[file("note.txt", 1024)],
                )
                .await
                .expect_err("upload failure must propagate");
            assert!(matches!(err, AppError::SyncError(_)), "got {err:?}");
            // Existing attachment must NOT be deleted when replacement upload fails.
            assert_eq!(
                requests(&server).await,
                vec![
                    "PATCH /me/messages/d1",
                    "GET /me/messages/d1/attachments",
                    "POST /me/messages/d1/attachments",
                ]
            );
        });
    }

    #[test]
    fn a_draft_whose_attachments_cannot_be_listed_keeps_them_as_they_are() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(
                &server,
                "PATCH",
                "/me/messages/d1",
                200,
                serde_json::json!({ "id": "d1" }),
            )
            .await;
            let listing = serde_json::json!({
                "value": [{ "id": "old-1" }], "@odata.nextLink": format!("{}/page-2", server.uri()),
            });
            mount_json(&server, "GET", "/me/messages/d1/attachments", 200, listing.clone()).await;
            mount_json(&server, "GET", "/page-2", 200, listing).await;

            let updated = client_for(&server)
                .update_draft(
                    "d1",
                    &["them@example.com".to_string()],
                    &[],
                    &[],
                    "Files",
                    &EmailBody::plain("draft").without_footer(),
                    &[file("note.txt", 1024)],
                )
                .await;

            assert!(updated.is_err());
            assert_eq!(
                requests(&server).await,
                vec![
                    "PATCH /me/messages/d1",
                    "GET /me/messages/d1/attachments",
                    "GET /page-2"
                ]
            );
        });
    }

    #[test]
    fn get_message_propagates_rate_limit_from_list_attachments_instead_of_dropping_them() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(
                &server,
                "GET",
                "/me/messages/m1",
                200,
                serde_json::json!({
                    "id": "m1",
                    "conversationId": "c1",
                    "subject": "With invoice",
                    "from": { "emailAddress": { "name": "Billing", "address": "billing@example.com" } },
                    "toRecipients": [],
                    "receivedDateTime": "2026-01-01T00:00:00Z",
                    "body": { "contentType": "html", "content": "<p>See file</p>" },
                    "hasAttachments": true,
                    "isRead": false
                }),
            )
            .await;
            Mock::given(method("GET"))
                .and(path("/me/messages/m1/attachments"))
                .respond_with(ResponseTemplate::new(500).set_body_string("server busy"))
                .mount(&server)
                .await;

            let err = client_for(&server)
                .get_message("m1")
                .await
                .expect_err("attachment listing failure must fail get_message so sync retries");
            assert!(matches!(err, AppError::SyncError(_)), "got {err:?}");
        });
    }

    #[test]
    fn updating_a_draft_to_no_attachments_removes_them_upstream() {
        // Left to the update alone, a file taken off the draft here stayed at
        // the provider and came back with the next pull.
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(
                &server,
                "PATCH",
                "/me/messages/d1",
                200,
                serde_json::json!({ "id": "d1" }),
            )
            .await;
            mount_json(
                &server,
                "GET",
                "/me/messages/d1/attachments",
                200,
                serde_json::json!({ "value": [{ "id": "old-1" }] }),
            )
            .await;
            Mock::given(method("DELETE"))
                .and(path("/me/messages/d1/attachments/old-1"))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;

            client_for(&server)
                .update_draft(
                    "d1",
                    &["them@example.com".to_string()],
                    &[],
                    &[],
                    "No files",
                    &EmailBody::plain("draft").without_footer(),
                    &[],
                )
                .await
                .expect("updated");

            assert_eq!(
                requests(&server).await,
                vec![
                    "PATCH /me/messages/d1",
                    "GET /me/messages/d1/attachments",
                    "DELETE /me/messages/d1/attachments/old-1",
                ]
            );
        });
    }

    #[test]
    fn an_upload_url_on_another_plain_http_host_is_refused() {
        with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_json(
                &server,
                "POST",
                "/me/messages/d1/attachments/createUploadSession",
                201,
                serde_json::json!({ "uploadUrl": "http://uploads.example.com/session/1", "nextExpectedRanges": ["0-"] }),
            )
            .await;
            Mock::given(method("DELETE"))
                .and(path("/me/messages/d1"))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;

            let err = send_new(&client_for(&server), &[file("video.bin", LARGE)])
                .await
                .expect_err("refused");

            assert!(err.to_string().contains("upload URL"), "{err}");
            assert!(requests_to(&server, "PUT", "/upload/d1").await.is_empty());
        });
    }

    #[test]
    fn an_upload_is_reported_to_the_output_panel() {
        let events = with_log_seam(async {
            let server = MockServer::start().await;
            mount_json(&server, "POST", "/me/messages", 201, serde_json::json!({ "id": "d1" })).await;
            mount_large_upload(&server).await;
            Mock::given(method("POST"))
                .and(path("/me/messages/d1/send"))
                .respond_with(ResponseTemplate::new(202))
                .mount(&server)
                .await;
            send_new(&client_for(&server), &[file("panel-video.bin", LARGE)])
                .await
                .expect("sent");
        });

        let about_file: Vec<_> = events
            .iter()
            .filter(|e| e.source == "sync" && e.message.contains("panel-video.bin"))
            .collect();
        assert!(about_file.iter().any(|e| e.level == "info"), "{events:?}");
        assert!(about_file.iter().any(|e| e.level == "success"), "{events:?}");
    }

    #[tokio::test]
    async fn outlook_sends_mime_as_base64_text() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/sendMail"))
            .and(header("content-type", "text/plain"))
            .respond_with(ResponseTemplate::new(202))
            .expect(1)
            .mount(&server)
            .await;
        let mime = b"From: me@example.com\r\n\r\nhello";

        EmailProvider::send_raw_mime(&client_for(&server), mime)
            .await
            .expect("sent");

        let sent = requests_to(&server, "POST", "/me/sendMail").await;
        assert_eq!(sent.len(), 1);
        assert_eq!(
            String::from_utf8(sent[0].body.clone()).unwrap(),
            base64::engine::general_purpose::STANDARD.encode(mime)
        );
    }

    #[tokio::test]
    async fn outlook_raw_mime_is_never_resent_after_a_server_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/me/sendMail"))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
            .mount(&server)
            .await;

        let err = EmailProvider::send_raw_mime(&client_for(&server), b"x")
            .await
            .expect_err("refused");

        assert!(matches!(err, AppError::SyncError(_)), "{err}");
        assert_eq!(requests_to(&server, "POST", "/me/sendMail").await.len(), 1);
    }

    #[test]
    fn pagination_next_link_requires_same_origin() {
        let base = "https://graph.microsoft.com/v1.0";
        assert!(validate_same_origin(base, "https://graph.microsoft.com/v1.0/me/messages?$skip=50", "test").is_ok());
        assert!(validate_same_origin(base, "https://evil.example/steal", "test").is_err());
        assert!(validate_same_origin(base, "http://graph.microsoft.com/v1.0/me/messages", "test").is_err());
        assert!(validate_same_origin(base, "https://graph.microsoft.com:8443/v1.0/me/messages", "test").is_err());
        assert!(validate_same_origin(base, "/v1.0/me/messages", "test").is_err());
    }
}
