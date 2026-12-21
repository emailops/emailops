use tauri::{AppHandle, Emitter, State};

use crate::models::error::AppError;
use crate::models::{Email, SyncStatus};
use crate::services;
use crate::AppState;

/// Look up an email and confirm it belongs to `account_id`. Used by every
/// command that exposes email-scoped data (body, attachments, …) so that a
/// bug or compromised frontend cannot pass a foreign account's email_id and
/// read across accounts.
///
/// Returns `AppError::NotFound` whether the email is missing OR belongs to
/// another account — the IPC surface deliberately doesn't tell the caller
/// the email exists under a different owner.

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncProgressEvent {
    account_id: String,
    status: String,
    current: u32,
    total: u32,
    message: String,
}

fn emit_sync_error(app: &AppHandle, account_id: &str, message: &str) {
    let _ = app.emit(
        "sync-progress",
        SyncProgressEvent {
            account_id: account_id.to_string(),
            status: "error".to_string(),
            current: 0,
            total: 0,
            message: message.to_string(),
        },
    );
}

fn emit_log(_app: &AppHandle, level: &str, source: &str, message: &str) {
    crate::services::logger::log(level, source, message);
}

/// `account_id: None` selects the unified ("All accounts") view — emails
/// merged across every enabled account. `unread_only` lists only the unread
/// rows; omitted, every row. `sort_by` (`date` | `sender` | `subject` |
/// `size`) and `sort_dir` (`asc` | `desc`) order the list; omitted, newest
/// first. Any other value is refused.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn get_emails(
    state: State<'_, AppState>,
    account_id: Option<String>,
    limit: Option<i32>,
    offset: Option<i32>,
    mailbox: Option<String>,
    category: Option<String>,
    tag_filter: Option<crate::models::InboxTagFilter>,
    unread_only: Option<bool>,
    sort_by: Option<String>,
    sort_dir: Option<String>,
) -> Result<Vec<Email>, AppError> {
    let sort = crate::db::emails::list_sort::ListSort::parse(sort_by.as_deref(), sort_dir.as_deref())?;
    let (clean_category, clean_tag_filter) = services::virtual_categories::validate_inbox_list_filters(
        mailbox.as_deref(),
        category.as_deref(),
        tag_filter.as_ref(),
    )?;
    let db = state.db.clone();
    super::run_blocking(move || {
        services::emails::get_emails_filtered(
            &db,
            account_id.as_deref(),
            limit.unwrap_or(50),
            offset.unwrap_or(0),
            mailbox.as_deref(),
            clean_category.as_deref(),
            clean_tag_filter.as_ref(),
            unread_only.unwrap_or(false),
            sort,
        )
    })
    .await
}

/// Compute capped (`99+` -> `100`) unread thread counts for each visible inbox tab
/// (All, provider categories, and virtual categories) in one background DB pass.
#[tauri::command]
pub async fn get_inbox_tab_unread_counts(
    state: State<'_, AppState>,
    account_id: Option<String>,
    tabs: Vec<crate::models::InboxTabCountQuery>,
) -> Result<std::collections::HashMap<String, i32>, AppError> {
    let db = state.db.clone();
    super::run_blocking(move || {
        services::virtual_categories::get_inbox_tab_unread_counts(&db, account_id.as_deref(), &tabs)
    })
    .await
}

/// List the custom folders of one account for the sidebar "Folders" section.
#[tauri::command]
pub async fn get_folders(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Vec<crate::models::Folder>, AppError> {
    services::emails::get_folders(&state.db, &account_id)
}

/// Load an account and build its provider — shared by the folder-management
/// commands below.
pub(crate) async fn account_and_provider(
    state: &State<'_, AppState>,
    app: AppHandle,
    account_id: &str,
) -> Result<(crate::models::Account, Box<dyn crate::sync::provider::EmailProvider>), AppError> {
    let account = state
        .db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {account_id} not found")))?;
    let provider = services::emails::build_provider(&account, Some(app)).await?;
    Ok((account, provider))
}

/// Create a custom folder on the mail server (IMAP accounts only).
#[tauri::command]
pub async fn create_folder(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    name: String,
) -> Result<crate::models::Folder, AppError> {
    let (account, provider) = account_and_provider(&state, app, &account_id).await?;
    services::emails::create_folder(&state.db, &account, provider.as_ref(), &name).await
}

/// Rename a custom folder on the mail server (IMAP accounts only).
#[tauri::command]
pub async fn rename_folder(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    folder_id: String,
    new_name: String,
) -> Result<crate::models::Folder, AppError> {
    let (account, provider) = account_and_provider(&state, app, &account_id).await?;
    services::emails::rename_folder(&state.db, &account, provider.as_ref(), &folder_id, &new_name).await
}

/// Delete a custom folder on the mail server (IMAP accounts only). Its
/// messages are removed both server-side (IMAP semantics) and locally.
#[tauri::command]
pub async fn delete_folder(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    folder_id: String,
) -> Result<(), AppError> {
    let (account, provider) = account_and_provider(&state, app, &account_id).await?;
    services::emails::delete_folder(&state.db, &account, provider.as_ref(), &folder_id).await
}

/// Move an email between the inbox and a custom folder (IMAP accounts only).
/// `target_mailbox` is `"inbox"` or `"folder:<server_path>"`.
#[tauri::command]
pub async fn move_email(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    email_id: String,
    target_mailbox: String,
) -> Result<(), AppError> {
    services::ownership::email_in_account(&state.db, &account_id, &email_id)?;
    let (account, provider) = account_and_provider(&state, app, &account_id).await?;
    services::emails::move_email(&state.db, &account, provider.as_ref(), &email_id, &target_mailbox).await
}

/// Move several messages of one account to the inbox or a custom folder
/// (IMAP accounts only) — the bulk-selection variant of [`move_email`]. Never
/// fails for one message: the report lists the ones that could not be moved.
#[tauri::command]
pub async fn move_emails(
    state: State<'_, AppState>,
    app: AppHandle,
    account_id: String,
    email_ids: Vec<String>,
    target_mailbox: String,
) -> Result<services::emails::MoveReport, AppError> {
    if email_ids.len() > MAX_THREADS_PER_ACTION {
        return Err(AppError::InvalidInput(format!(
            "at most {MAX_THREADS_PER_ACTION} messages per move"
        )));
    }
    let (account, provider) = account_and_provider(&state, app, &account_id).await?;
    Ok(services::emails::move_emails(&state.db, &account, provider.as_ref(), &email_ids, &target_mailbox).await)
}

#[tauri::command]
pub async fn get_thread(
    state: State<'_, AppState>,
    account_id: String,
    thread_id: String,
) -> Result<Vec<Email>, AppError> {
    services::emails::get_thread(&state.db, &account_id, &thread_id)
}

/// Email id → the `Reply-To` addresses a reply to that message of the thread
/// goes to instead of its sender. Messages without one are left out.
#[tauri::command]
pub async fn get_thread_reply_to(
    state: State<'_, AppState>,
    account_id: String,
    thread_id: String,
) -> Result<std::collections::HashMap<String, Vec<String>>, AppError> {
    services::emails::thread_reply_to(&state.db, &account_id, &thread_id)
}

/// Every message of a thread with what it adds to it, oldest first — the
/// body of a forward of the whole conversation.
#[tauri::command]
pub async fn get_thread_new_content(
    state: State<'_, AppState>,
    account_id: String,
    thread_id: String,
) -> Result<Vec<services::thread_reader::MessageText>, AppError> {
    services::thread_reader::thread_new_content(&state.db, &account_id, &thread_id)
}

/// A whole thread as Markdown, for the email menu's "Copy to Markdown";
/// `nameless` is its variant with initials for names and no addresses.
#[tauri::command]
pub async fn get_thread_markdown(
    state: State<'_, AppState>,
    account_id: String,
    thread_id: String,
    nameless: bool,
) -> Result<String, AppError> {
    services::thread_reader::thread_markdown(&state.db, &account_id, &thread_id, nameless)
}

/// One message's whole body as plain text, for forwarding that message alone.
#[tauri::command]
pub async fn get_email_text(
    state: State<'_, AppState>,
    account_id: String,
    email_id: String,
) -> Result<String, AppError> {
    services::ownership::email_in_account(&state.db, &account_id, &email_id)?;
    services::thread_reader::message_text(&state.db, &email_id)
}

#[tauri::command]
pub async fn get_email_body(
    state: State<'_, AppState>,
    account_id: String,
    email_id: String,
) -> Result<String, AppError> {
    services::ownership::email_in_account(&state.db, &account_id, &email_id)?;
    services::emails::body_with_inline_images(&state.db, &email_id).await
}

#[tauri::command]
pub async fn mark_as_read(
    state: State<'_, AppState>,
    account_id: String,
    app: AppHandle,
    email_id: String,
) -> Result<(), AppError> {
    services::ownership::email_in_account(&state.db, &account_id, &email_id)?;
    services::emails::mark_as_read(&state.db, &email_id, Some(app)).await?;
    services::tasks::on_email_read(&state.db, &email_id);
    Ok(())
}

/// Most threads one action call takes — a bulk selection is bounded by the
/// loaded list, so this only guards against a malformed call.
const MAX_THREADS_PER_ACTION: usize = 1_000;

/// Mark read/unread, star/unstar, archive, move back to the inbox or delete — for one
/// thread or many. Never fails as a whole: the report lists the threads that
/// could not be changed, so the UI rolls back exactly those.
#[tauri::command]
pub async fn apply_thread_action(
    state: State<'_, AppState>,
    app: AppHandle,
    threads: Vec<services::emails::ThreadRef>,
    action: services::emails::ThreadAction,
) -> Result<services::emails::ThreadActionReport, AppError> {
    if threads.len() > MAX_THREADS_PER_ACTION {
        return Err(AppError::InvalidInput(format!(
            "at most {MAX_THREADS_PER_ACTION} conversations per action"
        )));
    }
    Ok(services::emails::apply_thread_action(&state.db, &threads, action, Some(app)).await)
}

/// Snooze conversations until `until` (unix seconds): they leave the inbox
/// and come back, unread and on top, at that time. Local state. The report
/// lists conversations that no longer exist.
#[tauri::command]
pub async fn snooze_threads(
    state: State<'_, AppState>,
    threads: Vec<services::emails::ThreadRef>,
    until: i64,
) -> Result<services::emails::ThreadActionReport, AppError> {
    if threads.len() > MAX_THREADS_PER_ACTION {
        return Err(AppError::InvalidInput(format!(
            "at most {MAX_THREADS_PER_ACTION} conversations per action"
        )));
    }
    services::emails::snooze_threads(&state.db, &threads, until, crate::services::clock::now_secs())
}

/// Bring snoozed conversations back to the inbox now (the inverse of
/// `snooze_threads`, and its undo).
#[tauri::command]
pub async fn unsnooze_threads(
    state: State<'_, AppState>,
    threads: Vec<services::emails::ThreadRef>,
) -> Result<(), AppError> {
    if threads.len() > MAX_THREADS_PER_ACTION {
        return Err(AppError::InvalidInput(format!(
            "at most {MAX_THREADS_PER_ACTION} conversations per action"
        )));
    }
    services::emails::unsnooze_threads(&state.db, &threads)
}

/// Snooze records (snoozed and woken) of one account, or of every enabled
/// account when `account_id` is omitted.
#[tauri::command]
pub async fn list_thread_snoozes(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<Vec<crate::models::ThreadSnooze>, AppError> {
    services::emails::list_thread_snoozes(&state.db, account_id.as_deref())
}

#[tauri::command]
pub async fn delete_email(
    state: State<'_, AppState>,
    account_id: String,
    app: AppHandle,
    email_id: String,
) -> Result<(), AppError> {
    services::ownership::email_in_account(&state.db, &account_id, &email_id)?;
    // Read before the delete: an IMAP delete re-keys the row into Trash.
    let thread_id = state
        .db
        .get_email(&email_id)?
        .ok_or_else(|| AppError::NotFound(format!("Email {email_id} not found")))?
        .thread_id;
    // Memory is logged only once the delete actually succeeded (including at
    // the provider).
    services::emails::delete_email(&state.db, &email_id, Some(app)).await?;
    services::tasks::on_message_deleted(&state.db, &account_id, &thread_id, &email_id);
    Ok(())
}

/// Longest `run_id` accepted: a UUID fits with room to spare.
const MAX_RUN_ID_LEN: usize = 64;

/// Delete messages of one account's Trash or Spam forever, in the
/// background, and return at once. `email_ids: None` empties the whole
/// folder (what its list view shows). The run reports
/// `delete-forever-progress` and, once, `delete-forever-finished`, both
/// tagged with the caller's `run_id`; `cancel_delete_forever` stops it
/// before its next batch.
#[tauri::command]
pub async fn delete_forever(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    folder: crate::sync::provider::DeleteForeverFolder,
    email_ids: Option<Vec<String>>,
    run_id: String,
) -> Result<(), AppError> {
    use crate::services::background_tasks::BackgroundTask;

    if run_id.is_empty() || run_id.len() > MAX_RUN_ID_LEN {
        return Err(AppError::InvalidInput("invalid run id".to_string()));
    }
    if let Some(ids) = &email_ids {
        if ids.is_empty() || ids.len() > MAX_THREADS_PER_ACTION {
            return Err(AppError::InvalidInput(format!(
                "between 1 and {MAX_THREADS_PER_ACTION} messages per action"
            )));
        }
    }
    let core = state.core();
    let ticket = core.delete_forever_runs.begin(&run_id);
    let task = BackgroundTask::DeleteForever {
        account_id: account_id.clone(),
        run_id: run_id.clone(),
    };
    state
        .dispatcher
        .dispatch(
            task,
            Box::new(move || {
                Box::pin(async move {
                    services::emails::run_delete_forever(
                        &core.db,
                        &account_id,
                        folder,
                        email_ids,
                        &run_id,
                        Some(app),
                        &ticket,
                    )
                    .await;
                })
            }),
        )
        .await;
    Ok(())
}

/// Stop a `delete_forever` run before its next batch. What it already
/// deleted stays deleted; the finished event reports the rest as untouched.
#[tauri::command]
pub async fn cancel_delete_forever(state: State<'_, AppState>, run_id: String) -> Result<(), AppError> {
    state.delete_forever_runs.cancel(&run_id);
    Ok(())
}

#[tauri::command]
pub async fn send_reply(
    app: AppHandle,
    state: State<'_, AppState>,
    email_id: String,
    body: String,
    body_html: Option<String>,
    inline_images: Option<Vec<crate::sync::provider::EmailAttachment>>,
    from_account_id: Option<String>,
    to_emails: Option<Vec<String>>,
    cc_emails: Option<Vec<String>>,
    bcc_emails: Option<Vec<String>>,
    subject: Option<String>,
    attachments: Option<Vec<crate::sync::provider::EmailAttachment>>,
) -> Result<(), AppError> {
    let email_body = build_email_body(body, body_html, inline_images)?;
    let sent_account_id = services::emails::send_reply(
        &state.db,
        &email_id,
        &email_body,
        from_account_id.as_deref(),
        to_emails,
        cc_emails,
        bcc_emails.unwrap_or_default(),
        // `None` replies to the parent's subject; the composer sends the
        // subject the user may have edited.
        subject.as_deref(),
        attachments.unwrap_or_default(),
        app.clone(),
    )
    .await?;

    // Refresh the sending account so the Sent copy (IMAP-appended, or filed
    // server-side by Gmail/Graph) lands in the Sent view without waiting for
    // the next periodic sync.
    enqueue_account_sync(&app, &state, sent_account_id).await;
    Ok(())
}

#[tauri::command]
pub async fn send_new_email(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    to_emails: Vec<String>,
    cc_emails: Option<Vec<String>>,
    bcc_emails: Option<Vec<String>>,
    subject: String,
    body: String,
    body_html: Option<String>,
    inline_images: Option<Vec<crate::sync::provider::EmailAttachment>>,
    attachments: Option<Vec<crate::sync::provider::EmailAttachment>>,
) -> Result<(), AppError> {
    let email_body = build_email_body(body, body_html, inline_images)?;
    let sent_account_id = services::emails::send_new_email(
        &state.db,
        &account_id,
        to_emails,
        cc_emails.unwrap_or_default(),
        bcc_emails.unwrap_or_default(),
        &subject,
        &email_body,
        attachments.unwrap_or_default(),
        app.clone(),
    )
    .await?;

    // Refresh the sending account so the Sent copy (IMAP-appended, or filed
    // server-side by Gmail/Graph) lands in the Sent view without waiting for
    // the next periodic sync.
    enqueue_account_sync(&app, &state, sent_account_id).await;
    Ok(())
}

/// Construct an `EmailBody` from the wire payload (sanitized, inline images
/// normalized) — see [`services::emails::outgoing_body`].
fn build_email_body(
    body: String,
    body_html: Option<String>,
    inline_images: Option<Vec<crate::sync::provider::EmailAttachment>>,
) -> Result<crate::sync::provider::EmailBody, AppError> {
    services::emails::outgoing_body(body, body_html, inline_images.unwrap_or_default())
}

/// Frontend-facing payload for `draft-generated`. Sent once the AI finishes
/// producing a draft; matched to its initiating request via `request_id`.
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DraftGeneratedEvent {
    request_id: String,
    email_id: String,
    body: String,
    sources: Vec<services::emails::DraftSource>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DraftFailedEvent {
    request_id: String,
    email_id: String,
    error: String,
}

/// Send a draft request's outcome to the composer that asked: the body on
/// `draft-generated`, or the error on `draft-failed` (also logged, `what`
/// naming the request). Both carry `request_id`, which the frontend matches.
fn emit_draft_outcome(
    app: &AppHandle,
    request_id: String,
    email_id: String,
    what: &str,
    outcome: Result<services::emails::DraftResult, AppError>,
) {
    let emitted = match outcome {
        Ok(result) => app.emit(
            "draft-generated",
            DraftGeneratedEvent {
                request_id,
                email_id,
                body: result.body,
                sources: result.sources,
            },
        ),
        Err(err) => {
            let message = err.to_string();
            emit_log(app, "error", "drafts", &format!("{what} failed: {message}"));
            app.emit(
                "draft-failed",
                DraftFailedEvent {
                    request_id,
                    email_id,
                    error: message,
                },
            )
        }
    };
    if let Err(e) = emitted {
        emit_log(
            app,
            "error",
            "drafts",
            &format!("failed to emit the {what} outcome: {e}"),
        );
    }
}

/// The hard gate every AI draft request passes: the master AI switch and the
/// per-feature `ai_drafts_enabled` preference, so a user who disabled drafts
/// in Settings cannot still trigger one from the keyboard or a composer.
fn ensure_ai_drafts_enabled(state: &AppState) -> Result<(), AppError> {
    if !state.db.is_ai_enabled()? {
        return Err(AppError::AiDisabled);
    }
    if !state.db.is_ai_drafts_enabled()? {
        return Err(AppError::InvalidInput("AI drafts are disabled".into()));
    }
    Ok(())
}

/// Kick off AI draft generation for `email_id`.
///
/// Returns a `request_id` immediately and runs the actual work on `ai_queue`
/// so the UI thread is not blocked. The frontend listens for the matching
/// `draft-generated` (success) or `draft-failed` (error) event to render
/// the result. Progress is emitted on `app-log` with `source = "drafts"`.
#[tauri::command]
pub async fn generate_draft(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    email_id: String,
    instructions: Option<String>,
) -> Result<String, AppError> {
    services::ownership::email_in_account(&state.db, &account_id, &email_id)?;
    ensure_ai_drafts_enabled(&state)?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let db = state.db.clone();
    let request_id_for_task = request_id.clone();
    let task_label = format!("draft:{}", email_id);

    state
        .ai_queue
        .submit_named(&task_label, async move {
            let outcome = services::emails::generate_draft(&db, &email_id, instructions.as_deref()).await;
            emit_draft_outcome(&app, request_id_for_task, email_id, "draft generation", outcome);
        })
        .await;

    Ok(request_id)
}

/// Kick off AI draft generation for a brand-new email (no thread to reply to).
///
/// Mirrors `generate_draft` but drives `services::emails::generate_new_draft`
/// from the compose window's recipients + subject, the user's `instructions`
/// and, as background, the `draft` the window already holds. Returns a
/// `request_id` immediately and runs the work on `ai_queue`; the frontend
/// listens for the same `draft-generated` (success) / `draft-failed` (error)
/// events, keyed by `request_id`. `email_id` is empty on those events since
/// there is no inbound message to reference.
#[tauri::command]
pub async fn generate_new_draft(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    to: Vec<String>,
    subject: String,
    instructions: Option<String>,
    draft: Option<String>,
) -> Result<String, AppError> {
    ensure_ai_drafts_enabled(&state)?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let db = state.db.clone();
    let request_id_for_task = request_id.clone();
    let task_label = format!("new-draft:{}", account_id);

    state
        .ai_queue
        .submit_named(&task_label, async move {
            let outcome = services::emails::generate_new_draft(
                &db,
                &account_id,
                &to,
                &subject,
                instructions.as_deref(),
                draft.as_deref(),
            )
            .await;
            emit_draft_outcome(
                &app,
                request_id_for_task,
                String::new(),
                "new draft generation",
                outcome,
            );
        })
        .await;

    Ok(request_id)
}

/// Kick off an AI polish of the draft the user is writing: the same facts and
/// meaning, edited as `instructions` say. `kind` is a new message or a reply
/// (who signs differs). Same async contract as `generate_new_draft`: a
/// `request_id` now, the polished body on `draft-generated` or the error on
/// `draft-failed`, with an empty `email_id`.
#[tauri::command]
pub async fn polish_draft(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    kind: services::emails::DraftKind,
    draft: String,
    instructions: Option<String>,
) -> Result<String, AppError> {
    ensure_ai_drafts_enabled(&state)?;

    let request_id = uuid::Uuid::new_v4().to_string();
    let db = state.db.clone();
    let request_id_for_task = request_id.clone();
    let task_label = format!("polish-draft:{}", account_id);

    state
        .ai_queue
        .submit_named(&task_label, async move {
            let outcome = services::emails::polish_draft(&db, &account_id, kind, &draft, instructions.as_deref()).await;
            emit_draft_outcome(&app, request_id_for_task, String::new(), "draft polish", outcome);
        })
        .await;

    Ok(request_id)
}

#[tauri::command]
pub async fn redownload_email(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    email_id: String,
) -> Result<Email, AppError> {
    services::ownership::email_in_account(&state.db, &account_id, &email_id)?;
    services::emails::redownload_email(&state.db, &email_id, &state.app_data_dir, app).await
}

#[tauri::command]
pub async fn start_redownload_empty_emails(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> Result<(), AppError> {
    let db = state.db.clone();
    let app_for_task = app.clone();
    let app_for_errors = app.clone();

    tauri::async_runtime::spawn(async move {
        if let Err(e) = services::emails::redownload_empty_emails(&db, &account_id, app_for_task).await {
            emit_log(
                &app_for_errors,
                "error",
                "sync",
                &format!("Re-download empty emails failed: {}", e),
            );
        }
    });

    Ok(())
}

#[tauri::command]
pub async fn sync_account(app: AppHandle, state: State<'_, AppState>, account_id: String) -> Result<(), AppError> {
    services::emails::sync_account(
        &state.db,
        &account_id,
        &state.app_data_dir,
        Some(app),
        state.ai_background.clone(),
        state.sync_abort_flags.clone(),
        state.sync_locks.clone(),
    )
    .await
}

/// Manually trigger a full re-scan of one extra mailbox (Sent / Spam / Trash)
/// for the given account. Walks the entire mailbox history paginated to
/// exhaustion and inserts whatever's missing. Use to recover from sync gaps
/// left by older versions that lacked a dedicated Sent pass.
///
/// Submits the work to the per-account sync queue and returns immediately —
/// progress and completion are reported via `app-log` events.
#[tauri::command]
pub async fn start_resync_mailbox(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
    mailbox: String,
) -> Result<(), AppError> {
    let extra = match mailbox.as_str() {
        "sent" => crate::sync::provider::ExtraMailbox::Sent,
        "spam" => crate::sync::provider::ExtraMailbox::Spam,
        "trash" => crate::sync::provider::ExtraMailbox::Trash,
        other => {
            return Err(AppError::SyncError(format!(
                "Unsupported mailbox for resync: {other} (expected sent / spam / trash)"
            )));
        }
    };

    let db = state.db.clone();
    let app_data_dir = state.app_data_dir.clone();
    let account_id_for_task = account_id.clone();
    let app_for_task = app.clone();
    let app_for_errors = app.clone();
    let task_label = format!("resync-mailbox:{}:{}", account_id, mailbox);
    let account_queue = state.sync_queue_for(&account_id);
    let sync_locks = state.sync_locks.clone();

    account_queue
        .submit_named(&task_label, async move {
            let account = match db.get_account(&account_id_for_task) {
                Ok(Some(a)) => a,
                Ok(None) => {
                    emit_log(
                        &app_for_errors,
                        "error",
                        "sync",
                        &format!("Resync mailbox: account {} not found", account_id_for_task),
                    );
                    return;
                }
                Err(e) => {
                    emit_log(
                        &app_for_errors,
                        "error",
                        "sync",
                        &format!("Resync mailbox: failed to load account: {}", e),
                    );
                    return;
                }
            };

            let provider = match services::emails::build_provider(&account, Some(app_for_task.clone())).await {
                Ok(p) => p,
                Err(e) => {
                    emit_log(
                        &app_for_errors,
                        "error",
                        "sync",
                        &format!("Resync mailbox: failed to build provider for {}: {}", account.email, e),
                    );
                    return;
                }
            };

            emit_log(
                &app_for_task,
                "info",
                "sync",
                &format!(
                    "Resyncing {} mailbox for {} — this may take a few minutes",
                    mailbox, account.email
                ),
            );

            // What the resync brings back goes through the attachment rules,
            // as mail arriving through a regular sync does.
            let rules = match db.get_attachment_rules(&account.id) {
                Ok(rules) => rules,
                Err(e) => {
                    emit_log(
                        &app_for_errors,
                        "error",
                        "attachments",
                        &format!("Resync mailbox: could not load attachment rules: {e}"),
                    );
                    Vec::new()
                }
            };
            let rules_ctx = services::attachments::RuleSyncCtx {
                rules: &rules,
                app_data_dir: &app_data_dir,
                app: Some(&app_for_task),
            };

            match services::emails::resync_mailbox_full(
                &db,
                &account,
                extra,
                provider.as_ref(),
                Some(&rules_ctx),
                sync_locks,
            )
            .await
            {
                Ok(inserted) => {
                    emit_log(
                        &app_for_task,
                        "success",
                        "sync",
                        &format!(
                            "Resync of {} mailbox for {} done — {} new email(s) recovered",
                            mailbox, account.email, inserted
                        ),
                    );
                }
                Err(e) => {
                    emit_log(
                        &app_for_errors,
                        "error",
                        "sync",
                        &format!("Resync of {} mailbox for {} failed: {}", mailbox, account.email, e),
                    );
                }
            }
        })
        .await;

    Ok(())
}

/// Enqueue an incremental sync of one account on its dedicated per-account
/// sync queue.
///
/// Submitting to the per-account queue keeps different accounts on independent
/// FIFOs — one slow provider can no longer block syncs of other accounts.
/// Within an account, `sync_locks` (try_lock) still guarantees only one
/// download is in-flight at any moment.
///
/// Shared by the manual `start_sync_account` command and the post-send refresh
/// (see `send_reply` / `send_new_email`), so a just-sent message — which IMAP
/// must `APPEND` to the Sent folder itself — shows up in the Sent view without
/// waiting for the next periodic sync.
pub(crate) async fn enqueue_account_sync(app: &AppHandle, state: &AppState, account_id: String) {
    enqueue_account_sync_with_contention(app, state, account_id, services::emails::SyncContention::Skip).await;
}

/// Same as [`enqueue_account_sync`], but lets the caller decide what happens
/// when a sync for the account is already running. `SyncContention::Wait` is
/// for callers that have just invalidated the in-flight run's settings (see
/// `update_account_sync_from`): skipping there would leave the account on the
/// settings the user just replaced.
pub(crate) async fn enqueue_account_sync_with_contention(
    app: &AppHandle,
    state: &AppState,
    account_id: String,
    contention: services::emails::SyncContention,
) {
    let db = state.db.clone();
    let app_data_dir = state.app_data_dir.clone();
    let ai_background = state.ai_background.clone();
    let sync_abort_flags = state.sync_abort_flags.clone();
    let sync_locks = state.sync_locks.clone();
    let account_id_for_task = account_id.clone();
    let app_for_task = app.clone();
    let app_for_errors = app.clone();

    let task_label = format!("sync:{}", account_id);
    let account_queue = state.sync_queue_for(&account_id);
    account_queue
        .submit_named(&task_label, async move {
            if let Err(error) = services::emails::sync_account_with_contention(
                &db,
                &account_id_for_task,
                &app_data_dir,
                Some(app_for_task),
                ai_background,
                sync_abort_flags,
                sync_locks,
                contention,
            )
            .await
            {
                let message = error.to_string();

                if let Err(status_error) = db.upsert_sync_status(&account_id_for_task, "error", None, Some(&message)) {
                    emit_log(
                        &app_for_errors,
                        "error",
                        "sync",
                        &format!("Failed to persist sync error state: {}", status_error),
                    );
                }

                emit_sync_error(&app_for_errors, &account_id_for_task, &message);
            }
        })
        .await;
}

#[tauri::command]
pub async fn start_sync_account(
    app: AppHandle,
    state: State<'_, AppState>,
    account_id: String,
) -> Result<(), AppError> {
    enqueue_account_sync(&app, &state, account_id).await;
    Ok(())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SenderSuggestion {
    pub email: String,
    pub name: String,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipientSuggestion {
    pub email: String,
    pub name: String,
    pub domain_match: bool,
}

#[tauri::command]
pub async fn autocomplete_recipients(
    state: State<'_, AppState>,
    account_id: String,
    prefix: String,
    context_domain: Option<String>,
    limit: Option<i32>,
) -> Result<Vec<RecipientSuggestion>, AppError> {
    let results =
        state
            .db
            .autocomplete_recipients(&account_id, &prefix, context_domain.as_deref(), limit.unwrap_or(8))?;
    Ok(results
        .into_iter()
        .map(|(email, name, domain_match)| RecipientSuggestion {
            email,
            name,
            domain_match,
        })
        .collect())
}

#[tauri::command]
pub async fn autocomplete_senders(
    state: State<'_, AppState>,
    account_id: String,
    prefix: String,
    limit: Option<i32>,
) -> Result<Vec<SenderSuggestion>, AppError> {
    let results = state
        .db
        .autocomplete_senders(&account_id, &prefix, limit.unwrap_or(8))?;
    Ok(results
        .into_iter()
        .map(|(email, name)| SenderSuggestion { email, name })
        .collect())
}

#[tauri::command]
pub async fn get_email_inbox_position(
    state: State<'_, AppState>,
    account_id: Option<String>,
    email_id: String,
) -> Result<i32, AppError> {
    let scope = match account_id.as_deref() {
        Some(id) => crate::db::AccountScope::Account(id),
        None => crate::db::AccountScope::AllEnabled,
    };
    state.db.get_email_inbox_position(scope, &email_id)
}

#[tauri::command]
pub async fn get_email_by_id(
    state: State<'_, AppState>,
    account_id: String,
    email_id: String,
) -> Result<Email, AppError> {
    services::ownership::email_in_account(&state.db, &account_id, &email_id)
}

/// `account_id: None` counts across every enabled account (unified "All
/// accounts" view). `mailbox` selects the view to count — omit it for the
/// inbox. It and `unread_only` must match what is passed to `get_emails`,
/// since the UI compares the two to decide whether more pages remain.
#[tauri::command]
pub async fn get_email_count(
    state: State<'_, AppState>,
    account_id: Option<String>,
    mailbox: Option<String>,
    unread_only: Option<bool>,
) -> Result<i32, AppError> {
    let scope = match account_id.as_deref() {
        Some(id) => crate::db::AccountScope::Account(id),
        None => crate::db::AccountScope::AllEnabled,
    };
    state
        .db
        .count_emails(scope, mailbox.as_deref(), unread_only.unwrap_or(false))
}

#[tauri::command]
pub async fn get_sync_status(state: State<'_, AppState>, account_id: String) -> Result<SyncStatus, AppError> {
    state.db.get_sync_status(&account_id)
}
