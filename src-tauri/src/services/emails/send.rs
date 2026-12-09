use std::sync::Arc;

use crate::services::app_handle::AppHandle;

use crate::db::Database;
use crate::models::error::{AppError, Result};
use crate::models::Account;
use crate::sync::provider::{EmailAttachment, EmailBody, EmailProvider, SentMessageMeta};

use super::events::emit_account_log;
use super::optimistic::{build_optimistic_sent_email, OptimisticSendInput};
use super::provider::{build_provider_for_account, map_send_error};

/// Language for the "Sent with EmailOps" footer: the user's UI-language
/// preference, falling back to English (the app default) when unset.
fn footer_language(db: &Arc<Database>) -> Result<crate::services::i18n::Language> {
    Ok(crate::services::i18n::resolve_ui_language(db)?.unwrap_or_default())
}

/// The Settings → Signatures switch for the "Sent with EmailOps" footer:
/// `"false"` sends without it; unset or `"true"` keeps it (the default).
pub const APPEND_FOOTER_PREF: &str = "compose.append_footer";

/// The footer as the message leaves: in the user's UI language, or none when
/// the switch is off. Read at delivery, so a message waiting in the outbox
/// follows the switch as it stands when it goes out.
fn with_footer_preferences(db: &Arc<Database>, body: &EmailBody) -> Result<EmailBody> {
    let body = body.clone().with_language(footer_language(db)?);
    if db.get_preference(APPEND_FOOTER_PREF)?.as_deref() == Some("false") {
        return Ok(body.without_footer());
    }
    Ok(body)
}

/// Insert the optimistic local Sent copy right after the provider accepted
/// the send, so the message shows in the thread and Sent views immediately
/// instead of after the next sync. Best-effort by design: the mail IS sent
/// at this point, so failures are logged, never returned.
#[allow(clippy::too_many_arguments)]
fn insert_optimistic_sent(
    db: &Arc<Database>,
    account: &Account,
    to: &[String],
    cc: &[String],
    subject: &str,
    body: &EmailBody,
    reply_to_thread_id: Option<&str>,
    meta: &SentMessageMeta,
    attachments: &[EmailAttachment],
) {
    let synthetic_uuid = uuid::Uuid::new_v4().to_string();
    let planned = build_optimistic_sent_email(&OptimisticSendInput {
        account,
        to,
        cc,
        subject,
        body,
        reply_to_thread_id,
        meta,
        synthetic_uuid: &synthetic_uuid,
        now_secs: crate::services::clock::now_secs(),
    });

    if let Err(e) = db.insert_sent_email_local(&planned.email, planned.pending_sync) {
        emit_account_log(
            "error",
            "sync",
            &account.email,
            &format!("Email was sent but could not be stored locally: {e}"),
        );
        return;
    }

    // Attachment metas from the payloads already in hand. They cascade-delete
    // with a synthetic row on reconciliation.
    if !attachments.is_empty() {
        let metas: Vec<_> = attachments
            .iter()
            .map(|att| {
                (
                    planned.email.id.clone(),
                    account.id.clone(),
                    String::new(), // no provider attachment id yet
                    att.filename.clone(),
                    att.mime_type.clone(),
                    estimated_base64_decoded_len(&att.data),
                    Some(att.data.clone()),
                )
            })
            .collect();
        if let Err(e) = db.insert_email_attachment_metas_batch(&metas) {
            emit_account_log(
                "error",
                "sync",
                &account.email,
                &format!("Sent email stored locally but its attachment metadata was not: {e}"),
            );
        }
    }
}

/// Decoded size of a base64 payload without decoding it (metadata only).
fn estimated_base64_decoded_len(data: &str) -> i64 {
    let clean_len = data.chars().filter(|c| !c.is_ascii_whitespace() && *c != '=').count();
    ((clean_len * 3) / 4) as i64
}

/// Background upgrade of a provider-keyed optimistic row (Gmail): fetch the
/// authoritative message and overwrite the local row with the real parse
/// (server timestamp, labels, provider attachment ids). Fire-and-forget —
/// the optimistic row is already good enough if this fails.
fn spawn_authoritative_refresh(
    db: Arc<Database>,
    provider: Box<dyn EmailProvider>,
    provider_message_id: String,
    account_email: String,
) {
    crate::runtime::spawn::spawn(async move {
        match provider.get_message(&provider_message_id).await {
            Ok((mut email, _category, attachment_infos)) => {
                // get_message returns the provider's view; account_id is local.
                let account_id = match db.get_email(&provider_message_id) {
                    Ok(Some(existing)) => existing.account_id,
                    _ => return, // optimistic row vanished; nothing to upgrade
                };
                email.account_id = account_id.clone();
                if let Err(e) = db.insert_emails_batch(&[email]) {
                    emit_account_log(
                        "debug",
                        "sync",
                        &account_email,
                        &format!("Could not upgrade sent copy {provider_message_id}: {e}"),
                    );
                    return;
                }
                let metas: Vec<_> = attachment_infos
                    .iter()
                    .map(|info| {
                        (
                            provider_message_id.clone(),
                            account_id.clone(),
                            info.attachment_id.clone(),
                            info.filename.clone(),
                            info.mime_type.clone(),
                            info.size,
                            info.inline_data.clone(),
                        )
                    })
                    .collect();
                if !metas.is_empty() {
                    if let Err(e) = db.insert_email_attachment_metas_batch(&metas) {
                        emit_account_log(
                            "debug",
                            "sync",
                            &account_email,
                            &format!("Sent copy upgraded but attachment metadata was not: {e}"),
                        );
                    }
                }
            }
            Err(e) => {
                emit_account_log(
                    "debug",
                    "sync",
                    &account_email,
                    &format!("Could not fetch authoritative sent copy {provider_message_id}: {e}"),
                );
            }
        }
    });
}

/// Send a reply using an already-built `EmailProvider`. No `AppHandle`
/// required — suitable for integration tests via `FakeEmailProvider`.
pub async fn send_reply_with_provider(
    db: &Arc<Database>,
    email_id: &str,
    body: &EmailBody,
    from_account_id: Option<&str>,
    to_emails: Option<Vec<String>>,
    cc_emails: Option<Vec<String>>,
    bcc_emails: Vec<String>,
    subject: Option<&str>,
    attachments: Vec<crate::sync::provider::EmailAttachment>,
    provider: &dyn EmailProvider,
) -> Result<()> {
    deliver_reply(
        db,
        email_id,
        body,
        from_account_id,
        to_emails,
        cc_emails,
        bcc_emails,
        subject,
        attachments,
        provider,
    )
    .await
    .map(|_| ())
}

/// The one reply path shared by [`send_reply`] and [`send_reply_with_provider`]:
/// deliver through `provider`, store the optimistic Sent copy and update the
/// thread's tasks. Returns the provider's send metadata.
async fn deliver_reply(
    db: &Arc<Database>,
    email_id: &str,
    body: &EmailBody,
    from_account_id: Option<&str>,
    to_emails: Option<Vec<String>>,
    cc_emails: Option<Vec<String>>,
    bcc_emails: Vec<String>,
    subject: Option<&str>,
    attachments: Vec<crate::sync::provider::EmailAttachment>,
    provider: &dyn EmailProvider,
) -> Result<SentMessageMeta> {
    let email = db
        .get_email(email_id)?
        .ok_or_else(|| AppError::NotFound(format!("Email {} not found", email_id)))?;

    let account_id = from_account_id.unwrap_or(&email.account_id);
    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))?;

    let to = to_emails.unwrap_or_else(|| vec![email.sender_email.clone()]);
    let cc = cc_emails.unwrap_or_default();
    let bcc = bcc_emails;
    let body = with_footer_preferences(db, body)?;

    emit_account_log(
        "info",
        "sync",
        &account.email,
        &format!("Sending reply to {}...", to.join(", ")),
    );

    // Normalize once, here, rather than per provider: Gmail did it inside its
    // own send path and IMAP did not, so the same reply went out as "Re: x" or
    // bare "x" depending on the account. `reply_subject` is idempotent, so an
    // already-prefixed subject is untouched. Outlook's `/reply` sets the prefix
    // server-side and ignores ours.
    let raw_subject = crate::sync::mime_builder::reply_subject(subject.unwrap_or(&email.subject));
    // Replies inherit the parent email's decoded subject, which can legally
    // contain folded newlines from RFC 5322 headers — collapse CR/LF to spaces
    // instead of failing the reply, while still rejecting NUL and empty recipients.
    let subject = crate::sync::mime_builder::sanitize_subject(&raw_subject);
    validate_new_email(&to, &cc, &bcc, &subject)?;
    let recipients: Vec<String> = to.iter().chain(&cc).chain(&bcc).cloned().collect();
    let (attachments, shared_docs) =
        crate::services::shared_docs::resolve_doc_refs(db, &account, attachments, &recipients)?;

    let meta = provider
        .send_reply(
            &account.email,
            crate::services::accounts::sender_display_name(&account),
            &to,
            &cc,
            &bcc,
            &crate::sync::provider::ReplyTarget::for_parent(&email, &account.id),
            &subject,
            &body,
            &attachments,
        )
        .await
        .map_err(|e| map_send_error(e, &account.email))?;

    emit_account_log(
        "success",
        "sync",
        &account.email,
        &format!("Reply sent to {}", to.join(", ")),
    );
    crate::services::shared_docs::record_shared_by_mail(db, &account, &shared_docs, crate::services::clock::now_secs());

    insert_optimistic_sent(
        db,
        &account,
        &to,
        &cc,
        &subject,
        &body,
        Some(&email.thread_id),
        &meta,
        &attachments,
    );

    crate::services::tasks::on_reply_sent(db, &email.account_id, &email.thread_id, Some(email_id), &to);

    Ok(meta)
}

/// `subject` overrides the subject derived from the parent: `None` replies to
/// the parent's subject, while a drafted reply passes its own (the user may
/// have edited it). Either way it is normalized with `reply_subject`.
///
/// Send a reply for `email_id`, building the OAuth provider from the account's
/// stored credentials. The `AppHandle` is used for mid-send token-refresh UI
/// events; pass `None` (via `send_reply_with_provider`) in tests.
///
/// Returns the id of the account the reply was sent from, so the caller can
/// trigger a follow-up sync that pulls the Sent copy into the Sent view.
pub async fn send_reply(
    db: &Arc<Database>,
    email_id: &str,
    body: &EmailBody,
    from_account_id: Option<&str>,
    to_emails: Option<Vec<String>>,
    cc_emails: Option<Vec<String>>,
    bcc_emails: Vec<String>,
    subject: Option<&str>,
    attachments: Vec<crate::sync::provider::EmailAttachment>,
    app: AppHandle,
) -> Result<String> {
    let email = db
        .get_email(email_id)?
        .ok_or_else(|| AppError::NotFound(format!("Email {} not found", email_id)))?;

    let account_id = from_account_id.unwrap_or(&email.account_id).to_string();
    let account = db
        .get_account(&account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))?;

    let provider = build_provider_for_account(&account, Some(app))
        .await
        .map_err(|e| map_send_error(e, &account.email))?;
    let meta = deliver_reply(
        db,
        email_id,
        body,
        Some(&account_id),
        to_emails,
        cc_emails,
        bcc_emails,
        subject,
        attachments,
        provider.as_ref(),
    )
    .await?;
    if let Some(provider_message_id) = meta.provider_message_id {
        spawn_authoritative_refresh(Arc::clone(db), provider, provider_message_id, account.email.clone());
    }

    Ok(account_id)
}

/// Reject a new message that must never reach a provider.
pub(crate) fn validate_new_email(
    to_emails: &[String],
    cc_emails: &[String],
    bcc_emails: &[String],
    subject: &str,
) -> Result<()> {
    // Guard: at least one recipient required, in To, Cc or Bcc.
    if to_emails.is_empty() && cc_emails.is_empty() && bcc_emails.is_empty() {
        return Err(AppError::InvalidInput(
            "At least one recipient (To, Cc or Bcc) is required".to_string(),
        ));
    }
    // Guard: reject headers with embedded CR/LF/NUL to prevent header injection.
    if subject.contains('\n') || subject.contains('\r') || subject.contains('\0') {
        return Err(AppError::InvalidInput(
            "Subject must not contain newline or NUL characters".to_string(),
        ));
    }
    Ok(())
}

/// Send a new email using an already-built `EmailProvider`. No `AppHandle`
/// required — suitable for integration tests via `FakeEmailProvider`.
pub async fn send_new_email_with_provider(
    db: &Arc<Database>,
    account_id: &str,
    to_emails: Vec<String>,
    cc_emails: Vec<String>,
    bcc_emails: Vec<String>,
    subject: &str,
    body: &EmailBody,
    attachments: Vec<crate::sync::provider::EmailAttachment>,
    provider: &dyn EmailProvider,
) -> Result<()> {
    deliver_new_email(
        db,
        account_id,
        to_emails,
        cc_emails,
        bcc_emails,
        subject,
        body,
        attachments,
        provider,
    )
    .await
    .map(|_| ())
}

/// The one new-message path shared by [`send_new_email`] and
/// [`send_new_email_with_provider`]: validate, deliver through `provider` and
/// store the optimistic Sent copy. Returns the provider's send metadata.
async fn deliver_new_email(
    db: &Arc<Database>,
    account_id: &str,
    to_emails: Vec<String>,
    cc_emails: Vec<String>,
    bcc_emails: Vec<String>,
    subject: &str,
    body: &EmailBody,
    attachments: Vec<crate::sync::provider::EmailAttachment>,
    provider: &dyn EmailProvider,
) -> Result<SentMessageMeta> {
    validate_new_email(&to_emails, &cc_emails, &bcc_emails, subject)?;

    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))?;

    let attachment_count = attachments.len();
    let log_msg = if attachment_count > 0 {
        format!(
            "Sending email to {} ({} attachment{})...",
            to_emails.join(", "),
            attachment_count,
            if attachment_count == 1 { "" } else { "s" }
        )
    } else {
        format!("Sending email to {}...", to_emails.join(", "))
    };
    emit_account_log("info", "sync", &account.email, &log_msg);

    let body = with_footer_preferences(db, body)?;
    let recipients: Vec<String> = to_emails.iter().chain(&cc_emails).chain(&bcc_emails).cloned().collect();
    let (attachments, shared_docs) =
        crate::services::shared_docs::resolve_doc_refs(db, &account, attachments, &recipients)?;
    let meta = provider
        .send_new_email(
            &account.email,
            crate::services::accounts::sender_display_name(&account),
            &to_emails,
            &cc_emails,
            &bcc_emails,
            subject,
            &body,
            &attachments,
        )
        .await
        .map_err(|e| map_send_error(e, &account.email))?;

    emit_account_log(
        "success",
        "sync",
        &account.email,
        &format!("Email sent to {}", to_emails.join(", ")),
    );
    crate::services::shared_docs::record_shared_by_mail(db, &account, &shared_docs, crate::services::clock::now_secs());

    insert_optimistic_sent(
        db,
        &account,
        &to_emails,
        &cc_emails,
        subject,
        &body,
        None,
        &meta,
        &attachments,
    );
    Ok(meta)
}

/// Send a new email, building the OAuth provider from the account's stored
/// credentials. The `AppHandle` is used for mid-send token-refresh UI events;
/// pass `None` (via `send_new_email_with_provider`) in tests.
///
/// Returns the id of the sending account so the caller can trigger a follow-up
/// sync that pulls the Sent copy into the Sent view.
pub async fn send_new_email(
    db: &Arc<Database>,
    account_id: &str,
    to_emails: Vec<String>,
    cc_emails: Vec<String>,
    bcc_emails: Vec<String>,
    subject: &str,
    body: &EmailBody,
    attachments: Vec<crate::sync::provider::EmailAttachment>,
    app: AppHandle,
) -> Result<String> {
    // Also checked inside `deliver_new_email`; repeated here so an invalid
    // message fails before the provider build refreshes any OAuth token.
    validate_new_email(&to_emails, &cc_emails, &bcc_emails, subject)?;

    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))?;

    let provider = build_provider_for_account(&account, Some(app))
        .await
        .map_err(|e| map_send_error(e, &account.email))?;
    let meta = deliver_new_email(
        db,
        account_id,
        to_emails,
        cc_emails,
        bcc_emails,
        subject,
        body,
        attachments,
        provider.as_ref(),
    )
    .await?;
    if let Some(provider_message_id) = meta.provider_message_id {
        spawn_authoritative_refresh(Arc::clone(db), provider, provider_message_id, account.email.clone());
    }
    Ok(account_id.to_string())
}

/// Build the outgoing body from what a composer sends. `body_html`, when
/// present, is sanitized here — frontends are not trusted to produce safe
/// HTML, even though the compose editor only emits an allowlisted subset.
///
/// `inline_images` entries are normalized: each is forced to
/// `is_inline = true` and must carry a non-empty `content_id`, otherwise the
/// `cid:` references in the HTML body would dangle.
pub fn outgoing_body(
    body: String,
    body_html: Option<String>,
    inline_images: Vec<EmailAttachment>,
) -> Result<EmailBody> {
    let html = body_html.and_then(|h| {
        let trimmed = h.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(super::sanitize_outgoing_html(trimmed))
        }
    });
    let mut inline = inline_images;
    for att in &mut inline {
        att.is_inline = true;
        if att.content_id.as_deref().map(str::is_empty).unwrap_or(true) {
            return Err(AppError::InvalidInput("Inline image is missing contentId".to_string()));
        }
    }
    if html.is_none() && !inline.is_empty() {
        return Err(AppError::InvalidInput("Inline images require an HTML body".to_string()));
    }
    Ok(EmailBody {
        text: body,
        html,
        inline_images: inline,
        // Footer language is resolved from the user's UI preference in the send
        // service; default here keeps this builder free of DB access.
        language: crate::services::i18n::Language::default(),
        append_footer: true,
    })
}

/// Send a message the outbox held back (undo window, scheduled send) through
/// the same delivery path as an immediate send: a reply goes through
/// `deliver_reply` (threading headers from its parent), anything else through
/// `deliver_new_email`; both store the optimistic Sent copy. Returns the
/// thread the message landed in when it is a reply.
pub async fn send_outgoing(
    db: &Arc<Database>,
    message: &crate::models::outbox::OutgoingMessage,
    provider: Box<dyn EmailProvider>,
) -> Result<Option<String>> {
    let body = outgoing_body(
        message.body.clone(),
        message.body_html.clone(),
        message.inline_images.clone(),
    )?;
    let account = db
        .get_account(&message.account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", message.account_id)))?;
    let (meta, thread_id) = match message.reply_to_email_id.as_deref() {
        Some(email_id) => {
            let thread_id = db.get_email(email_id)?.map(|e| e.thread_id);
            let meta = deliver_reply(
                db,
                email_id,
                &body,
                Some(&message.account_id),
                Some(message.to.clone()),
                Some(message.cc.clone()),
                message.bcc.clone(),
                Some(&message.subject),
                message.attachments.clone(),
                provider.as_ref(),
            )
            .await?;
            (meta, thread_id)
        }
        None => {
            let meta = deliver_new_email(
                db,
                &message.account_id,
                message.to.clone(),
                message.cc.clone(),
                message.bcc.clone(),
                &message.subject,
                &body,
                message.attachments.clone(),
                provider.as_ref(),
            )
            .await?;
            (meta, None)
        }
    };
    if let Some(provider_message_id) = meta.provider_message_id {
        spawn_authoritative_refresh(Arc::clone(db), provider, provider_message_id, account.email.clone());
    }
    Ok(thread_id)
}

// The production entry points take an `AppHandle`, which only the headless
// stub build can construct in a test.
#[cfg(all(test, not(feature = "desktop")))]
mod production_entry_point_tests {
    use super::*;

    /// The guards used to live only in `send_new_email_with_provider`, the
    /// variant the tests drive — the command path skipped them. Both must run
    /// before anything else, even before the account is looked up.
    #[tokio::test]
    async fn send_new_email_rejects_a_message_without_recipients() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let err = send_new_email(
            &db,
            "missing-account",
            Vec::new(),
            Vec::new(),
            Vec::new(),
            "Hello",
            &EmailBody::plain("body"),
            Vec::new(),
            AppHandle,
        )
        .await
        .expect_err("no recipients");
        assert!(matches!(err, AppError::InvalidInput(_)), "got {err:?}");
    }

    #[tokio::test]
    async fn send_new_email_rejects_a_subject_with_line_breaks() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let err = send_new_email(
            &db,
            "missing-account",
            vec!["dest@example.com".to_string()],
            Vec::new(),
            Vec::new(),
            "Hello\r\nBcc: someone@example.com",
            &EmailBody::plain("body"),
            Vec::new(),
            AppHandle,
        )
        .await
        .expect_err("header injection");
        assert!(matches!(err, AppError::InvalidInput(_)), "got {err:?}");
    }
}
