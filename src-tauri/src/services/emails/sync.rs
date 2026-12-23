use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::services::app_handle::AppHandle;
use tokio::time::sleep;

use crate::db::folders::FolderUpsert;
use crate::db::Database;
use crate::models::error::{AppError, Result};
use crate::models::FolderRole;
use crate::models::{Account, Email};
use crate::services::accounts;
use crate::sync::folder_plan::{plan_folders, FolderPlan, ListedFolder, WellKnownFolder};
use crate::sync::provider::{EmailProvider, ExtraMailbox};

use super::events::{emit_account_log, emit_log, emit_progress};
use super::provider::build_provider_for_account;

/// How long a [`SyncContention::Wait`] caller waits for the in-flight sync to
/// release the account before giving up.
const INFLIGHT_SYNC_WAIT: Duration = Duration::from_secs(300);

/// What to do when another sync for the same account is already running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncContention {
    /// Give up immediately. The default for scheduler ticks and manual
    /// refreshes: a second pass over the same mailbox would find nothing the
    /// in-flight one isn't already fetching.
    Skip,
    /// Wait for the in-flight run to finish, then sync. Used when the run in
    /// flight is working to settings the user has just replaced, so its result
    /// is stale by construction and a fresh pass is the whole point.
    Wait,
}

/// Public entry point called by Tauri commands and the sync scheduler.
/// Builds the OAuth provider (refreshing tokens if needed), acquires the
/// per-account sync lock, then delegates to [`sync_account_with_provider`].
pub async fn sync_account(
    db: &Arc<Database>,
    account_id: &str,
    app_data_dir: &Path,
    app: Option<AppHandle>,
    ai_background: crate::services::task_queue::TaskQueue,
    sync_abort_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    sync_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
) -> Result<()> {
    sync_account_with_contention(
        db,
        account_id,
        app_data_dir,
        app,
        ai_background,
        sync_abort_flags,
        sync_locks,
        SyncContention::Skip,
    )
    .await
}

/// [`sync_account`] with an explicit answer to "what if a sync for this account
/// is already running?". See [`SyncContention`].
#[allow(clippy::too_many_arguments)] // one more knob than sync_account; splitting the seam would hide it
pub async fn sync_account_with_contention(
    db: &Arc<Database>,
    account_id: &str,
    app_data_dir: &Path,
    app: Option<AppHandle>,
    ai_background: crate::services::task_queue::TaskQueue,
    sync_abort_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    sync_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    contention: SyncContention,
) -> Result<()> {
    // A panic must not end the poll loop or watcher that called us, nor leave
    // the UI's command unanswered: it becomes this sync's error, which the
    // callers already log and record in `sync_state`.
    let what = format!("Sync of {account_id}");
    // Boxed: inline, the guard pushes the command future over its stack budget.
    crate::util::panic_guard::run_isolated(
        &what,
        Box::pin(sync_account_with_contention_unguarded(
            db,
            account_id,
            app_data_dir,
            app,
            ai_background,
            sync_abort_flags,
            sync_locks,
            contention,
        )),
    )
    .await
}

#[allow(clippy::too_many_arguments)] // same arguments as sync_account_with_contention
async fn sync_account_with_contention_unguarded(
    db: &Arc<Database>,
    account_id: &str,
    app_data_dir: &Path,
    app: Option<AppHandle>,
    ai_background: crate::services::task_queue::TaskQueue,
    sync_abort_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    sync_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    contention: SyncContention,
) -> Result<()> {
    // Acquire per-account lock atomically. If another sync is already running
    // for this account (scheduler tick racing with UI trigger, or double-click),
    // bail out immediately rather than running two downloads in parallel.
    let account_lock = {
        // Recover from a poisoned mutex instead of panicking — the inner map
        // is just a per-account lock registry; previous panics don't corrupt it.
        let mut locks = sync_locks.lock().unwrap_or_else(PoisonError::into_inner);
        locks
            .entry(account_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _sync_guard = match (account_lock.try_lock(), contention) {
        (Ok(g), _) => g,
        (Err(_), SyncContention::Skip) => {
            crate::services::logger::log(
                "debug",
                "sync",
                format!("sync already in progress for {account_id}, skipping"),
            );
            // Close the progress stream even though this call does no work: a
            // caller watching `sync-progress` to know when the account it asked
            // about is finished would otherwise wait forever. The run holding
            // the lock reports the real outcome.
            emit_progress(account_id, "complete", 0, 0, "Sync already in progress");
            return Ok(());
        }
        (Err(_), SyncContention::Wait) => {
            crate::services::logger::log(
                "debug",
                "sync",
                format!("sync already in progress for {account_id}, waiting for it to stop"),
            );
            // A `Wait` caller occupies the account's sync queue slot while it
            // waits, so a wedged run must not hold it forever. The abort flag
            // is checked every batch, making the normal wait seconds long — the
            // cap only fires when the in-flight run is genuinely stuck.
            match tokio::time::timeout(INFLIGHT_SYNC_WAIT, account_lock.lock()).await {
                Ok(guard) => guard,
                Err(_) => {
                    crate::services::logger::log(
                        "error",
                        "sync",
                        format!(
                            "gave up waiting for the in-progress sync of {account_id} to stop; \
                             the new sync settings apply from the next sync"
                        ),
                    );
                    // Same contract as the `Skip` branch above: a caller that
                    // asked for a sync must always see the stream close.
                    emit_progress(account_id, "complete", 0, 0, "Sync already in progress");
                    return Ok(());
                }
            }
        }
    };

    // A pending abort request belongs to the run that has just ended, not to
    // this one. Leaving it set would make this sync stop at its first batch —
    // and, worse, leave the account permanently unsyncable if nothing ever
    // observed the flag (nothing was running when it was raised).
    clear_sync_abort_flag(&sync_abort_flags, account_id);

    db.upsert_sync_status(account_id, "syncing", None, None)?;

    // Scope guard: if this function exits via `?`-error propagation, panic, or
    // future cancellation before we mark `completed = true`, reset sync_status
    // to "error" so the poll loop can retry on the next tick.
    struct SyncStatusGuard {
        db: Arc<Database>,
        account_id: String,
        completed: bool,
    }
    impl Drop for SyncStatusGuard {
        fn drop(&mut self) {
            if !self.completed {
                reset_interrupted_sync_status(&self.db, &self.account_id);
            }
        }
    }
    let mut status_guard = SyncStatusGuard {
        db: db.clone(),
        account_id: account_id.to_string(),
        completed: false,
    };

    // Get account
    let account = db
        .get_account(account_id)?
        .ok_or_else(|| AppError::NotFound(format!("Account {} not found", account_id)))?;

    if !account.enabled {
        db.upsert_sync_status(account_id, "idle", None, None)?;
        emit_progress(account_id, "complete", 0, 0, "Account disabled — sync skipped");
        status_guard.completed = true;
        return Ok(());
    }

    emit_progress(account_id, "starting", 0, 0, "Connecting to email provider...");

    // Notify if a token refresh is about to happen so the UI shows "Refreshing credentials..."
    if account.provider == "gmail" || account.provider == "outlook" {
        let needs_refresh = accounts::get_tokens(account_id)
            .ok()
            .and_then(|t| t.expires_at)
            .map(|exp| exp < chrono::Utc::now().timestamp() + 300)
            .unwrap_or(true);
        if needs_refresh {
            emit_progress(account_id, "refreshing", 0, 0, "Refreshing credentials...");
        }
    }

    // Build provider — refreshes OAuth tokens if needed.
    let email_provider = build_provider_for_account(&account, app.clone()).await?;

    let result = sync_account_with_provider(
        db,
        &account,
        app_data_dir,
        app,
        ai_background,
        sync_abort_flags,
        email_provider,
    )
    .await;

    if result.is_ok() {
        status_guard.completed = true;
    }
    result
}

/// Mark an interrupted sync run as errored so the poll loop retries it.
///
/// Removing an account interrupts its sync after the account row is gone:
/// there is nothing left to retry, and the upsert would fail on the foreign key.
fn reset_interrupted_sync_status(db: &Database, account_id: &str) {
    match db.get_account(account_id) {
        Ok(Some(_)) => {}
        Ok(None) => return,
        Err(e) => {
            crate::services::logger::log(
                "error",
                "sync",
                format!("failed to reset stuck sync_status for {account_id}: {e}"),
            );
            return;
        }
    }
    if let Err(e) = db.upsert_sync_status(
        account_id,
        "error",
        None,
        Some("Sync interrupted (network error or crash)"),
    ) {
        crate::services::logger::log(
            "error",
            "sync",
            format!("failed to reset stuck sync_status for {account_id}: {e}"),
        );
    }
}

/// Ask an in-flight sync of `account_id` to stop at its next batch boundary.
///
/// The flag is cooperative: the download loop checks it between batches so the
/// emails already fetched are persisted before the run returns.
pub fn request_sync_abort(sync_abort_flags: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>, account_id: &str) {
    sync_abort_flags
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(account_id.to_string())
        .or_insert_with(|| Arc::new(AtomicBool::new(false)))
        .store(true, Ordering::Relaxed);
}

/// Drop any pending abort request for `account_id`.
fn clear_sync_abort_flag(sync_abort_flags: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>, account_id: &str) {
    sync_abort_flags
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(account_id);
}

/// Whether the current run has been asked to stop. Consuming the request here
/// keeps the "one abort, one stopped run" accounting in a single place.
fn take_sync_abort(sync_abort_flags: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>, account_id: &str) -> bool {
    let requested = sync_abort_flags
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(account_id)
        .map(|flag| flag.load(Ordering::Relaxed))
        .unwrap_or(false);
    if requested {
        clear_sync_abort_flag(sync_abort_flags, account_id);
    }
    requested
}

/// Close a run retired mid-flight: whoever asked for it sees its progress stream
/// end, and the poll loop does not skip an account left "syncing". A removed
/// account has no status row left to write.
fn close_stopped_sync(db: &Database, account_id: &str) {
    emit_progress(account_id, "complete", 0, 0, "Sync stopped");
    if !matches!(db.get_account(account_id), Ok(Some(_))) {
        return;
    }
    if let Err(e) = db.upsert_sync_status(account_id, "idle", None, None) {
        crate::services::logger::log(
            "error",
            "sync",
            format!("failed to close the stopped sync of {account_id}: {e}"),
        );
    }
}

/// End-of-sync attachment upkeep, non-fatal: the one-time backfill of
/// attachment metadata lost to an old sync bug (see
/// `attachment_backfill`), then a re-mine of attachment rule suggestions
/// when new mail arrived or the backfill recovered attachments.
async fn finish_attachment_upkeep(
    db: &Arc<Database>,
    account: &Account,
    provider: &dyn EmailProvider,
    app: Option<&AppHandle>,
    sync_abort_flags: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    synced_any: bool,
    rules_ctx: Option<&RuleSyncCtx<'_>>,
) {
    use super::attachment_backfill::backfill_attachment_meta_with_rules;

    // Peek, don't take: the sync loop that follows still has to see the flag.
    let abort_requested = || {
        sync_abort_flags
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&account.id)
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    };
    let result =
        backfill_attachment_meta_with_rules(db, provider, &account.id, &account.email, &abort_requested, rules_ctx)
            .await;
    let report = super::attachment_backfill::backfill_report(&result);
    if let Some((level, message)) = &report.log {
        emit_account_log(level, "sync", &account.email, message);
    }
    let recovered = report.recovered;

    if !synced_any && recovered == 0 {
        return;
    }
    match crate::services::attachment_suggestions::refresh_after_sync(db, app, &account.id) {
        Ok(n) if n > 0 => emit_account_log(
            "debug",
            "sync",
            &account.email,
            &format!("{n} suggested attachment rules pending review"),
        ),
        Ok(_) => {}
        Err(e) => emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!("Attachment rule suggestions failed (non-fatal): {e}"),
        ),
    }
}

/// Core sync logic with an already-built `EmailProvider`. Accepts
/// `app: Option<AppHandle>` so integration tests can pass `None` and use a
/// `FakeEmailProvider` without needing a live Tauri runtime.
///
/// When `app` is `None`:
/// - `sync-progress` Tauri events are silently dropped (logged via global seam).
/// - AI follow-up tasks (classification, memory, embeddings) are skipped.
/// - Attachment auto-download and rule processing are skipped.
///
/// Callers (commands, scheduler) always pass `Some(app)`. Tests pass `None`.
pub async fn sync_account_with_provider(
    db: &Arc<Database>,
    account: &Account,
    app_data_dir: &Path,
    app: Option<AppHandle>,
    ai_background: crate::services::task_queue::TaskQueue,
    sync_abort_flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    email_provider: Box<dyn EmailProvider>,
) -> Result<()> {
    let account_id = &account.id;
    // Shared with the background task that downloads the next chunk while the
    // current one is processed (see `spawn_chunk_fetch`).
    let email_provider: Arc<dyn EmailProvider> = Arc::from(email_provider);

    // A widened sync range leaves a reset queued for the extra mailboxes. This
    // is the first point at which applying it is safe — see the function docs.
    apply_pending_extra_mailbox_backfill_reset(db, account_id);

    // Before anything is listed: a mailbox the IMAP server renumbered must
    // have its stored ids repaired first, or the listing below drops new mail
    // whose UID matches a stale id. Fatal on purpose — see the function docs.
    super::uid_validity::reconcile_uid_validity(db, account, email_provider.as_ref()).await?;

    // Read-state and star changes a previous push could not deliver
    // (offline, a 5xx) go out before anything is read back from the provider.
    super::mailbox_state::retry_pending_read_pushes(
        db,
        account,
        email_provider.as_ref(),
        crate::services::clock::now_secs(),
    )
    .await;
    super::mailbox_state::retry_pending_star_pushes(
        db,
        account,
        email_provider.as_ref(),
        crate::services::clock::now_secs(),
    )
    .await;

    // Gmail accounts connected before the app read the "Send mail as" name
    // have none; fill it in once so outgoing mail carries it.
    if let Err(e) = crate::services::accounts::backfill_send_as_name(db, account, email_provider.as_ref()).await {
        emit_account_log(
            "error",
            "sync",
            &account.email,
            &format!("Could not read the sender name from Gmail: {e}"),
        );
    }

    // Load account settings: Gmail category filter + attachment auto-download categories
    let (label_filter_for_list, skip_promotions, auto_download_attachment_categories) = {
        let key = format!("account_settings:{}", account_id);
        let settings = db
            .get_preference(&key)
            .ok()
            .flatten()
            .and_then(|json| serde_json::from_str::<crate::models::AccountSettings>(&json).ok())
            .unwrap_or_default();

        if account.provider == "gmail" {
            let filter = gmail_label_filter(&settings.gmail_categories);
            let skip_promo = !settings.gmail_categories.contains(&"promotions".to_string());
            (filter, skip_promo, settings.auto_download_attachment_categories)
        } else {
            (None, false, settings.auto_download_attachment_categories)
        }
    };

    // Load previously failed emails so we can retry them at the end of this sync
    let failed_emails_to_retry = db.get_failed_emails(account_id).unwrap_or_default();

    // Inbox watermark MUST be scoped to inbox-only rows. Using the global
    // MAX(timestamp) across all mailboxes lets a locally stored sent email
    // (e.g. a reply the user just composed) push the incremental cursor
    // past unsynced received emails that arrived between syncs at an
    // earlier timestamp — Gmail's `after:T_sent` then filters them out.
    let plan = resolve_sync_plan(db, account, account_id)?;
    let backfill_after_timestamp = plan.backfill_after_timestamp;
    let backfill_before_timestamp = plan.backfill_before_timestamp;
    let incremental_after_timestamp = plan.incremental_after_timestamp;
    // A backfill from the floor with no ceiling sees the whole inbox; listed
    // to its end it is what records the one-time gap repair as done.
    let whole_inbox_listing = lists_whole_inbox(&plan, effective_sync_from(account));
    let gap_repair_pending = db.get_preference(&inbox_gap_repair_key(account_id))?.is_none();
    // A first sync lists everything anyway; only an account with stored mail
    // is being repaired.
    let repairing_gaps = whole_inbox_listing && gap_repair_pending && plan.run_incremental;
    if repairing_gaps {
        emit_account_log(
            "info",
            "sync",
            &account.email,
            "Checking the whole inbox once for emails earlier syncs missed...",
        );
    }

    emit_progress(
        account_id,
        "fetching",
        0,
        0,
        &match (
            backfill_after_timestamp,
            backfill_before_timestamp,
            incremental_after_timestamp,
        ) {
            (Some(from), Some(to), _) => format!(
                "Backfilling emails from {} to {}...",
                chrono::DateTime::from_timestamp(from, 0)
                    .map(|dt| dt.format("%Y-%m-%d").to_string())
                    .unwrap_or_else(|| "selected date".to_string()),
                chrono::DateTime::from_timestamp(to, 0)
                    .map(|dt| dt.format("%Y-%m-%d").to_string())
                    .unwrap_or_else(|| "current oldest email".to_string())
            ),
            (_, _, Some(timestamp)) => format!(
                "Checking for emails since {}...",
                chrono::DateTime::from_timestamp(timestamp, 0)
                    .map(|dt| dt.format("%Y-%m-%d").to_string())
                    .unwrap_or_else(|| "configured sync date".to_string())
            ),
            _ => "Checking for new emails...".to_string(),
        },
    );

    const MAX_INCREMENTAL_EMAILS_PER_SYNC: u32 = 500;
    const PAGE_SIZE: u32 = 100;
    /// Backfill pages listed before pausing to download what they found.
    ///
    /// The listing used to run to completion before a single message was
    /// downloaded. On a large mailbox that is hundreds of API calls and many
    /// minutes with nothing written — and since the UI only refreshes when a
    /// batch lands, the inbox sat empty behind a spinner the whole time. A
    /// slice puts mail on screen within seconds, and the loop keeps slicing
    /// until the window is exhausted, so a full history still completes in one
    /// run rather than being spread over later syncs.
    const BACKFILL_PAGES_PER_SLICE: u32 = 10;

    if let (Some(_), Some(ceiling)) = (backfill_after_timestamp, backfill_before_timestamp) {
        set_sync_preference(
            db,
            account,
            &inbox_backfill_ceiling_key(account_id),
            &ceiling.to_string(),
        );
    }

    let mut synced_count: u32 = 0;
    let mut all_new_ids: Vec<String> = Vec::new();
    let mut ai_followups_kicked = false;
    // New mail the incremental pass stored, judged for desktop notifications
    // once the whole sync has ingested it (see `mail_notifications`).
    let mut notify_candidates: Vec<crate::services::mail_notifications::MailCandidate> = Vec::new();

    // Load attachment rules for this account (empty vec if none defined)
    let attachment_rules = db.get_attachment_rules(account_id)?;
    let rules_ctx = RuleSyncCtx {
        rules: &attachment_rules,
        app_data_dir,
        app: app.as_ref(),
    };

    const BATCH_SIZE: usize = 20;
    let batch_pause = inter_batch_delay(&account.provider);

    let mut global_done: u32 = 0;
    let mut first_batch = true;
    // Built lazily on the first chunk and reused for the whole sync: the contact
    // reference set and the trained models do not change mid-run, and rebuilding
    // them per twenty-message chunk would be the dominant cost of scoring.
    let mut junk_ctx: Option<crate::services::junk::signals::AccountContext> = None;
    let mut window_oldest_ts: Option<i64> = None;
    let mut window_newest_ts: Option<i64> = None;
    let format_window_date = |ts: i64| -> String {
        chrono::DateTime::<chrono::Utc>::from_timestamp(ts, 0)
            .map(|dt| dt.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| ts.to_string())
    };

    // Enumeration state, carried across slices.
    let mut backfill_page_token: Option<String> = None;
    let mut backfill_exhausted = backfill_after_timestamp.is_none();
    let mut incremental_done = incremental_after_timestamp.is_none();
    // Whether any slice found backfill mail that was not already stored. Drives
    // the "swept to the floor" watermark below: a run that ingested anything
    // has by definition not finished sweeping.
    let mut saw_new_backfill = false;
    let mut total_new_backfill: u32 = 0;
    let mut total_new: u32 = 0;
    // Whether the incremental pass stopped at its cap with mail left to list.
    let mut incremental_truncated = false;

    loop {
        let mut all_message_refs = Vec::new();
        let mut backfill_ref_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

        // ── Backfill slice ────────────────────────────────────────────────────
        if !backfill_exhausted {
            for _ in 0..BACKFILL_PAGES_PER_SLICE {
                let (message_refs, next_page) = email_provider
                    .list_messages(
                        PAGE_SIZE,
                        backfill_page_token.as_deref(),
                        backfill_after_timestamp,
                        backfill_before_timestamp,
                        label_filter_for_list.as_deref(),
                    )
                    .await?;
                for r in &message_refs {
                    backfill_ref_ids.insert(r.id.clone());
                }
                all_message_refs.extend(message_refs);
                backfill_page_token = next_page;
                if backfill_page_token.is_none() {
                    backfill_exhausted = true;
                    break;
                }
            }
            if !backfill_exhausted {
                emit_account_log(
                    "debug",
                    "sync",
                    &account.email,
                    &format!(
                        "Found {} backfill message IDs in this slice, downloading them before listing more...",
                        backfill_ref_ids.len()
                    ),
                );
            }
        } else if !incremental_done {
            // ── Incremental pass ──────────────────────────────────────────────
            // Runs once, after the backfill window is exhausted. Bounded by
            // MAX_INCREMENTAL_EMAILS_PER_SYNC *new* messages, so it needs no
            // slicing. A burst larger than that is finished by later syncs:
            // the window's floor is kept as a resume floor until a pass lists
            // it to the end (see `incremental_after_with_resume`).
            incremental_done = true;
            if let Some(after) = incremental_after_timestamp {
                let mut next_page_token: Option<String> = None;
                let mut incremental_new: u32 = 0;
                loop {
                    let (message_refs, next_page) = email_provider
                        .list_messages(
                            PAGE_SIZE,
                            next_page_token.as_deref(),
                            incremental_after_timestamp,
                            None,
                            label_filter_for_list.as_deref(),
                        )
                        .await?;
                    // Count only what is not stored yet: a resumed window
                    // re-lists the part a previous sync already fetched.
                    let page_ids: Vec<String> = message_refs.iter().map(|r| r.id.clone()).collect();
                    let known = db.emails_exist_batch(&page_ids)?;
                    for msg_ref in message_refs {
                        if known.contains(&msg_ref.id) {
                            continue;
                        }
                        if incremental_new >= MAX_INCREMENTAL_EMAILS_PER_SYNC {
                            incremental_truncated = true;
                            break;
                        }
                        incremental_new += 1;
                        all_message_refs.push(msg_ref);
                    }
                    if incremental_truncated {
                        break;
                    }
                    match next_page {
                        Some(_) if incremental_new >= MAX_INCREMENTAL_EMAILS_PER_SYNC => {
                            incremental_truncated = true;
                            break;
                        }
                        Some(token) => {
                            emit_account_log(
                                "debug",
                                "sync",
                                &account.email,
                                &format!("Found {} new message IDs so far, fetching more...", incremental_new),
                            );
                            next_page_token = Some(token);
                        }
                        None => break,
                    }
                }
                // Recorded before downloading, so a run that stops half-way
                // (abort, network error) resumes from the same floor instead
                // of from the newest message it managed to store.
                if incremental_new > 0 {
                    if let Err(e) = db.set_preference(&inbox_incremental_resume_key(account_id), &after.to_string()) {
                        emit_account_log(
                            "warn",
                            "sync",
                            &account.email,
                            &format!("Failed to record where the inbox sync resumes: {e}"),
                        );
                    }
                }
            }
        }

        // Still filter by ID in case of overlap at the timestamp boundary.
        let all_ids: Vec<String> = all_message_refs.iter().map(|r| r.id.clone()).collect();
        let existing_ids = db.emails_exist_batch(&all_ids)?;
        let new_message_refs: Vec<_> = all_message_refs
            .into_iter()
            .filter(|msg_ref| !existing_ids.contains(&msg_ref.id))
            .collect();

        let new_backfill = new_message_refs
            .iter()
            .filter(|r| backfill_ref_ids.contains(&r.id))
            .count() as u32;
        if new_backfill > 0 {
            saw_new_backfill = true;
        }
        total_new_backfill += new_backfill;

        let new_count = new_message_refs.len() as u32;
        total_new += new_count;

        if new_count > 0 {
            let log_every = if new_count < 50 {
                new_count
            } else {
                (new_count / 10).clamp(1, 50)
            };

            emit_progress(
                account_id,
                "syncing",
                0,
                new_count,
                &format!(
                    "Downloading {} new email{}...",
                    new_count,
                    if new_count == 1 { "" } else { "s" }
                ),
            );
            emit_account_log(
                "info",
                "sync",
                &account.email,
                &format!(
                    "Downloading {} new email{}...",
                    new_count,
                    if new_count == 1 { "" } else { "s" }
                ),
            );

            // While a chunk is written, scored and its attachments downloaded,
            // the next one is already on the wire. Dropping the set (abort, an
            // error) cancels a download nobody will process.
            let chunks: Vec<_> = new_message_refs.chunks(BATCH_SIZE).collect();
            let mut prefetch = tokio::task::JoinSet::new();
            if let Some(first) = chunks.first() {
                let pause = if first_batch { Duration::ZERO } else { batch_pause };
                spawn_chunk_fetch(&mut prefetch, &email_provider, first, pause);
            }
            first_batch = false;

            for (index, chunk) in chunks.iter().enumerate() {
                // Exit early if this run has been retired mid-flight — the account was
                // deleted, or its sync range changed and a replacement run is queued.
                if take_sync_abort(&sync_abort_flags, account_id) {
                    close_stopped_sync(db, account_id);
                    return Ok(());
                }

                let batch_results = match prefetch.join_next().await {
                    Some(joined) => {
                        joined.map_err(|e| AppError::SyncError(format!("Message download task failed: {e}")))??
                    }
                    None => return Err(AppError::SyncError("Message download was not started".to_string())),
                };
                if let Some(next) = chunks.get(index + 1) {
                    spawn_chunk_fetch(&mut prefetch, &email_provider, next, batch_pause);
                }

                let mut chunk_emails: Vec<(Email, Vec<crate::sync::provider::AttachmentInfo>)> = Vec::new();

                for (msg_ref, result) in chunk.iter().zip(batch_results) {
                    global_done += 1;

                    if let Ok(ref r) = result {
                        let ts = r.0.timestamp;
                        window_oldest_ts = Some(window_oldest_ts.map_or(ts, |o| o.min(ts)));
                        window_newest_ts = Some(window_newest_ts.map_or(ts, |n| n.max(ts)));
                    }

                    emit_progress(
                        account_id,
                        "syncing",
                        global_done,
                        new_count,
                        &format!("Downloading {} of {} new emails", global_done, new_count),
                    );
                    if global_done.is_multiple_of(log_every) || global_done == new_count {
                        let range = match (window_oldest_ts.take(), window_newest_ts.take()) {
                            (Some(oldest), Some(newest)) => {
                                format!(
                                    " (received {} → {})",
                                    format_window_date(oldest),
                                    format_window_date(newest),
                                )
                            }
                            _ => String::new(),
                        };
                        emit_account_log(
                            "debug",
                            "sync",
                            &account.email,
                            &format!("Downloaded {} / {} emails{}", global_done, new_count, range),
                        );
                    }

                    let (mut email, category, attachment_infos) = match result {
                        Ok(r) => r,
                        Err(e) => {
                            let err_str = e.to_string();
                            emit_account_log(
                                "error",
                                "sync",
                                &account.email,
                                &format!("Failed to download email {}: {}", msg_ref.id, err_str),
                            );
                            if let Err(db_err) = db.add_failed_email(account_id, &msg_ref.id, &err_str) {
                                emit_account_log(
                                    "error",
                                    "sync",
                                    &account.email,
                                    &format!("Could not record email failure: {}", db_err),
                                );
                            }
                            continue;
                        }
                    };

                    // Skip promotions unless the account is configured to sync them
                    if skip_promotions && category.is_promotions() {
                        continue;
                    }

                    email.account_id = account_id.to_string();
                    chunk_emails.push((email, attachment_infos));
                }

                // Phase 2: batch write — one write-lock acquisition for the whole chunk.
                if !chunk_emails.is_empty() {
                    let emails_only: Vec<Email> = chunk_emails.iter().map(|(e, _)| e.clone()).collect();
                    db.insert_emails_batch(&emails_only)?;
                    // Replace optimistic locally-stored sent copies now that the
                    // provider's real rows are in (Gmail's main pass includes in:sent).
                    super::reconcile::reconcile_pending_sent(db, account_id, &account.email, &emails_only);

                    let metas: Vec<_> = chunk_emails
                        .iter()
                        .flat_map(|(email, infos)| {
                            infos.iter().map(move |info| {
                                (
                                    email.id.clone(),
                                    account_id.to_string(),
                                    info.attachment_id.clone(),
                                    info.filename.clone(),
                                    info.mime_type.clone(),
                                    info.size,
                                    info.inline_data.clone(),
                                )
                            })
                        })
                        .collect();
                    if !metas.is_empty() {
                        // Never discard this error: before the insert tolerated a
                        // repeated filename, one such email silently dropped the
                        // attachments of its whole chunk.
                        if let Err(e) = db.insert_email_attachment_metas_batch(&metas) {
                            emit_account_log(
                                "error",
                                "sync",
                                &account.email,
                                &format!("Could not record attachments of {} emails: {e}", chunk_emails.len()),
                            );
                        }
                    }

                    let ids_to_remove: Vec<String> = chunk_emails.iter().map(|(e, _)| e.id.clone()).collect();
                    let _ = db.remove_failed_emails_batch(account_id, &ids_to_remove);

                    // Score BEFORE announcing the batch. Junk detection is fully
                    // deterministic — no model, no network, a few indexed reads per
                    // message — so unlike classification it has no reason to run later.
                    // Doing it afterwards is what made a message appear in the inbox and
                    // then visibly change into junk a moment later.
                    //
                    // The context (contact reference set, trained models) is built once
                    // for the whole sync rather than once per twenty-message chunk.
                    if crate::services::junk::is_enabled(db) {
                        if junk_ctx.is_none() {
                            match crate::services::junk::signals::AccountContext::load(db, account_id) {
                                Ok(ctx) => junk_ctx = Some(ctx),
                                Err(e) => emit_account_log(
                                    "warn",
                                    "sync",
                                    &account.email,
                                    &format!("Junk context unavailable, scoring deferred: {e}"),
                                ),
                            }
                        }
                        if let Some(ctx) = junk_ctx.as_ref() {
                            if let Err(e) =
                                crate::services::junk::score_ids_with_context(db, account_id, ctx, &ids_to_remove).await
                            {
                                // Never fail a sync over scoring: the post-sync pass
                                // picks up anything missed.
                                emit_account_log("warn", "sync", &account.email, &format!("Junk scoring failed: {e}"));
                            }
                        }
                    }

                    // Also before the batch is announced: mail from a blocked
                    // sender goes to Spam without ever showing in the inbox.
                    crate::services::sender_controls::file_blocked_arrivals(
                        db,
                        account,
                        email_provider.as_ref(),
                        &emails_only,
                    )
                    .await;

                    // Shared-document messages: merged into their document,
                    // then archived out of the inbox before it is announced.
                    crate::services::shared_docs::ingest_arrivals(
                        db,
                        account,
                        email_provider.as_ref(),
                        &chunk_emails,
                        crate::services::clock::now_secs(),
                    )
                    .await;

                    // Only the incremental pass brings genuinely new mail: a
                    // first sync has none, and backfill slices are history.
                    if incremental_after_timestamp.is_some() {
                        notify_candidates.extend(emails_only.iter().map(|e| {
                            crate::services::mail_notifications::MailCandidate::from_email(
                                e,
                                &account.email,
                                backfill_ref_ids.contains(&e.id),
                            )
                        }));
                    }

                    all_new_ids.extend(ids_to_remove);
                    synced_count += chunk_emails.len() as u32;

                    emit_progress(account_id, "batch", synced_count, new_count, "");

                    if !ai_followups_kicked {
                        if let Some(ref a) = app {
                            ai_followups_kicked = true;
                            enqueue_ai_followups(db, a, account_id, &account.email, &ai_background, "early").await;
                        }
                    }
                }

                // Phase 3: per-email async attachment processing (needs emails
                // already in DB). Headless syncs (CLI, server) run it too: rules
                // must not depend on a window being open.
                {
                    for (email, attachment_infos) in &chunk_emails {
                        let should_auto_download = !attachment_infos.is_empty()
                            && auto_download_attachment_categories.contains(&email.category);

                        if should_auto_download {
                            if let Err(e) = crate::services::attachments::auto_download_attachments(
                                db,
                                email_provider.as_ref(),
                                email,
                                attachment_infos,
                                app_data_dir,
                            )
                            .await
                            {
                                emit_account_log(
                                    "error",
                                    "attachments",
                                    &account.email,
                                    &format!("Auto-download attachment error: {}", e),
                                );
                            }
                        }

                        if !attachment_infos.is_empty() && !attachment_rules.is_empty() {
                            if let Err(e) = crate::services::attachments::process_attachments_for_email(
                                db,
                                Some(email_provider.as_ref()),
                                email,
                                attachment_infos,
                                &attachment_rules,
                                app_data_dir,
                                app.as_ref(),
                            )
                            .await
                            {
                                emit_account_log(
                                    "error",
                                    "attachments",
                                    &account.email,
                                    &format!("Attachment rule processing error: {}", e),
                                );
                            }
                        }
                    }
                }
            }
        }

        if backfill_exhausted && incremental_done {
            break;
        }
    }

    // After junk scoring and the blocked-sender hook ran on every chunk, so
    // junk and blocked mail never notify.
    crate::services::mail_notifications::notify_new_mail(
        db,
        crate::services::notifier::current().as_ref(),
        account,
        incremental_after_timestamp,
        notify_candidates,
        crate::services::clock::now_secs(),
    );

    // The incremental window was listed to its end and every chunk of it went
    // through the download loop: the next sync can start from the newest
    // stored message again.
    if incremental_after_timestamp.is_some() && !incremental_truncated {
        if let Err(e) = db.delete_preference(&inbox_incremental_resume_key(account_id)) {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Failed to clear the inbox sync resume point: {e}"),
            );
        }
    }

    if backfill_after_timestamp.is_some() {
        if let Err(e) = db.delete_preference(&inbox_backfill_ceiling_key(account_id)) {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Failed to clear the inbox backfill ceiling: {e}"),
            );
        }
    }

    // "Swept back to the floor" is only true when the whole window was listed
    // and held nothing new. Slicing cannot weaken that: any slice that ingested
    // mail sets `saw_new_backfill`, so a partial run never latches — which is
    // the failure two schema migrations have already had to repair.
    if backfill_after_timestamp.is_some() && backfill_before_timestamp.is_some() && !saw_new_backfill {
        // Record progress in the dedicated watermark column — writing this
        // into `sync_from_timestamp` used to destroy the user's "All mail".
        if let Err(e) = db.set_account_backfill_swept_from(account_id, backfill_after_timestamp) {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Failed to advance backfill watermark: {}", e),
            );
        }
    }

    // Every chunk of a whole-inbox listing went through the download loop (an
    // abort or a listing error returns before this point), so no hole the
    // provider still holds is left behind: the repair is never needed again.
    if whole_inbox_listing && backfill_exhausted && gap_repair_pending {
        match db.set_preference(
            &inbox_gap_repair_key(account_id),
            &crate::services::clock::now_secs().to_string(),
        ) {
            Ok(()) if repairing_gaps => emit_account_log(
                "success",
                "sync",
                &account.email,
                &match total_new_backfill {
                    0 => "Inbox check complete: no emails were missing".to_string(),
                    1 => "Inbox check complete: recovered 1 email earlier syncs missed".to_string(),
                    n => format!("Inbox check complete: recovered {n} emails earlier syncs missed"),
                },
            ),
            Ok(()) => {}
            Err(e) => emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Failed to record the inbox check, it will run again: {e}"),
            ),
        }
    }

    let new_count = total_new;

    // ── Retry previously failed emails ───────────────────────────────────────────
    // Runs whether or not this sync found new mail: an idle account would
    // otherwise keep its failed downloads forever.
    let now = crate::services::clock::now_secs();
    let (exhausted, retryable): (Vec<_>, Vec<_>) = failed_emails_to_retry
        .into_iter()
        .partition(|(_, retry_count, failed_at)| failed_download_exhausted(*retry_count, *failed_at, now));
    let retryable: Vec<_> = retryable
        .into_iter()
        .filter(|(_, retry_count, failed_at)| failed_download_due(*retry_count, *failed_at, now))
        .collect();

    for (id, count, _) in &exhausted {
        emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!("Permanently skipping email {} — failed {} times", id, count),
        );
        let _ = db.remove_failed_email(account_id, id);
    }

    if !retryable.is_empty() {
        emit_account_log(
            "info",
            "sync",
            &account.email,
            &format!("Retrying {} previously failed email download(s)...", retryable.len()),
        );

        for chunk in retryable.chunks(BATCH_SIZE) {
            if take_sync_abort(&sync_abort_flags, account_id) {
                close_stopped_sync(db, account_id);
                return Ok(());
            }
            let chunk_ids: Vec<&str> = chunk.iter().map(|(id, _, _)| id.as_str()).collect();
            match email_provider.batch_get_messages(&chunk_ids).await {
                Ok(retry_results) => {
                    for ((email_id, _, _), result) in chunk.iter().zip(retry_results) {
                        match result {
                            Ok((mut email, category, attachment_infos)) => {
                                if skip_promotions && category.is_promotions() {
                                    let _ = db.remove_failed_email(account_id, email_id);
                                    continue;
                                }
                                email.account_id = account_id.to_string();
                                match db.insert_email(&email) {
                                    Ok(_) => {
                                        // The provider's Sent copy can arrive here
                                        // after a failed first download.
                                        super::reconcile::reconcile_pending_sent(
                                            db,
                                            account_id,
                                            &account.email,
                                            std::slice::from_ref(&email),
                                        );
                                        if let Err(e) =
                                            db.insert_attachment_infos(&email.id, account_id, &attachment_infos)
                                        {
                                            emit_account_log(
                                                "error",
                                                "sync",
                                                &account.email,
                                                &format!("Could not record attachments of {}: {e}", email.id),
                                            );
                                        }
                                        let _ = db.remove_failed_email(account_id, email_id);
                                        synced_count += 1;
                                        all_new_ids.push(email.id.clone());
                                        {
                                            if !attachment_infos.is_empty() && !attachment_rules.is_empty() {
                                                if let Err(e) =
                                                    crate::services::attachments::process_attachments_for_email(
                                                        db,
                                                        Some(email_provider.as_ref()),
                                                        &email,
                                                        &attachment_infos,
                                                        &attachment_rules,
                                                        app_data_dir,
                                                        app.as_ref(),
                                                    )
                                                    .await
                                                {
                                                    emit_account_log(
                                                        "error",
                                                        "attachments",
                                                        &account.email,
                                                        &format!("Attachment error on retry: {}", e),
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        let err_str = e.to_string();
                                        let _ = db.increment_failed_email_retry(account_id, email_id, &err_str);
                                        emit_account_log(
                                            "warn",
                                            "sync",
                                            &account.email,
                                            &format!("Retry insert failed for email {}: {}", email_id, err_str),
                                        );
                                    }
                                }
                            }
                            Err(e) => {
                                let err_str = e.to_string();
                                let _ = db.increment_failed_email_retry(account_id, email_id, &err_str);
                                emit_account_log(
                                    "warn",
                                    "sync",
                                    &account.email,
                                    &format!("Retry download failed for email {}: {}", email_id, err_str),
                                );
                            }
                        }
                    }
                }
                Err(e) => {
                    emit_account_log(
                        "warn",
                        "sync",
                        &account.email,
                        &format!(
                            "Failed to retry {} emails (will try again next sync): {}",
                            chunk.len(),
                            e
                        ),
                    );
                }
            }
        }
    }

    // Nothing new *and* nothing recovered by the retry above: the quiet path.
    if new_count == 0 && synced_count == 0 {
        // Inbox has no new emails — but Sent / Spam / Trash still need
        // their dedicated pass so a stale inbox doesn't gate sent-mail
        // recovery. This was the original 2024 → 2025 Sent gap bug:
        // a near-idle account never reached the extra-mailbox sync.
        if let Err(e) = sync_extra_mailboxes(db, account, account_id, email_provider.as_ref(), Some(&rules_ctx)).await {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Extra mailbox sync failed (non-fatal): {}", e),
            );
        }
        sweep_stale_pending_sent(db, account);
        pull_drafts_if_supported(db, account, email_provider.as_ref()).await;

        db.upsert_sync_status(account_id, "idle", Some(chrono::Utc::now().timestamp()), None)?;
        // Terminal progress event clears the UI spinner. No output-panel log
        // line: an idle sync (nothing new) should stay quiet. `current/total`
        // are 0 so the frontend skips logging this completion.
        emit_progress(account_id, "complete", 0, 0, "Inbox up to date");

        if let Some(ref a) = app {
            enqueue_ai_followups(db, a, account_id, &account.email, &ai_background, "no_new").await;
        }
        // Last, so a long attachment backfill never holds the spinner.
        finish_attachment_upkeep(
            db,
            account,
            email_provider.as_ref(),
            app.as_ref(),
            &sync_abort_flags,
            false,
            Some(&rules_ctx),
        )
        .await;

        return Ok(());
    }

    // `total` is what was stored, retried downloads included: the frontend
    // treats 0 as an idle sync and skips its sidebar-stats refresh.
    emit_progress(
        account_id,
        "complete",
        synced_count,
        synced_count,
        &format!("Synced {} new emails", synced_count),
    );

    db.upsert_sync_status(account_id, "idle", Some(chrono::Utc::now().timestamp()), None)?;
    emit_account_log(
        "success",
        "sync",
        &account.email,
        &format!("Synced {} new emails", synced_count),
    );

    // Checkpoint the WAL after a large write batch so the WAL file doesn't grow
    // unboundedly across syncs.
    {
        let conn = db.connection();
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE)");
    }

    if synced_count > 0 {
        match crate::services::email_company::backfill_account(db, app.as_ref(), account_id) {
            Ok(n) if n > 0 => emit_account_log(
                "debug",
                "company",
                &account.email,
                &format!("Tagged {n} new emails with company"),
            ),
            Ok(_) => {}
            Err(e) => emit_account_log(
                "warn",
                "company",
                &account.email,
                &format!("Company tagging failed (non-fatal): {e}"),
            ),
        }

        match crate::services::tag_priority::backfill_account(db, account_id) {
            Ok(n) if n > 0 => emit_account_log(
                "debug",
                "priority",
                &account.email,
                &format!("Backfilled priorities for {n} tags"),
            ),
            Ok(_) => {}
            Err(e) => emit_account_log(
                "warn",
                "priority",
                &account.email,
                &format!("Priority backfill failed (non-fatal): {e}"),
            ),
        }

        match crate::services::tag_priority::update_from_new_emails(db, account_id, &account.email, &all_new_ids) {
            Ok(n) => emit_account_log(
                "debug",
                "priority",
                &account.email,
                &format!("Updated priorities for {n} tags"),
            ),
            Err(e) => emit_account_log(
                "warn",
                "priority",
                &account.email,
                &format!("Priority update failed (non-fatal): {e}"),
            ),
        }
    }

    // ── Secondary mailboxes: Sent / Spam / Trash ──────────────────────────────
    if let Err(e) = sync_extra_mailboxes(db, account, account_id, email_provider.as_ref(), Some(&rules_ctx)).await {
        emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!("Extra mailbox sync failed (non-fatal): {}", e),
        );
    }
    sweep_stale_pending_sent(db, account);
    pull_drafts_if_supported(db, account, email_provider.as_ref()).await;

    // Classify, extract memory, and generate embeddings on a final pass.
    if let Some(ref a) = app {
        enqueue_ai_followups(db, a, account_id, &account.email, &ai_background, "final").await;
        // Lens incremental hook — extract any newly synced email that matches
        // an enabled Lens's scope. Runs in the background AI queue so it never
        // blocks sync, and only when new emails were actually inserted.
        enqueue_lens_incremental(db, a, account_id, &account.email, &ai_background, &all_new_ids).await;
    }
    // After the AI follow-ups are queued, so a long attachment backfill never
    // delays classification or embeddings.
    finish_attachment_upkeep(
        db,
        account,
        email_provider.as_ref(),
        app.as_ref(),
        &sync_abort_flags,
        synced_count > 0,
        Some(&rules_ctx),
    )
    .await;

    if synced_count > 0 {
        if let Err(e) = db.checkpoint_wal_truncate() {
            emit_account_log(
                "debug",
                "sync",
                &account.email,
                &format!("WAL checkpoint after sync failed: {e}"),
            );
        }
    }

    Ok(())
}

/// Un-flag optimistic sent copies the reconciler never matched (e.g. an
/// Outlook heuristic miss) so they become normal permanent rows instead of
/// lingering in reconciliation limbo — after this they also enter the
/// classification/embedding backlogs like any other email.
///
/// Must run after every ingest pass of the sync, the extra-mailbox pass
/// included (Outlook and IMAP Sent copies arrive there): sweeping first turned
/// a row whose provider copy was about to arrive into a permanent duplicate.
fn sweep_stale_pending_sent(db: &Arc<Database>, account: &Account) {
    match db.clear_stale_pending_sent(&account.id, crate::services::clock::now_secs() - 24 * 3600) {
        Ok(0) => {}
        Ok(n) => emit_account_log(
            "debug",
            "sync",
            &account.email,
            &format!("Kept {} locally stored sent email(s) the provider never returned", n),
        ),
        Err(e) => emit_account_log(
            "error",
            "sync",
            &account.email,
            &format!("Could not sweep stale pending sent copies: {e}"),
        ),
    }
}

/// Queue the classification that waited for the chat model, for every enabled
/// account, once the model has finished downloading. Only classification needs
/// the chat model; spam scoring, memory and embeddings follow at the next idle
/// sync. Same task body as the classification step of `enqueue_ai_followups`.
pub async fn enqueue_classification_for_enabled_accounts(
    db: &Arc<Database>,
    ai_background: &crate::services::task_queue::TaskQueue,
) -> Result<()> {
    // `sync_scheduler::enabled_accounts` is desktop-only; this also runs
    // without the scheduler.
    let accounts: Vec<Account> = db.list_accounts()?.into_iter().filter(|a| a.enabled).collect();
    if accounts.is_empty() {
        return Ok(());
    }
    crate::services::logger::log(
        "info",
        "classification",
        "Classifying the emails that waited for the AI model",
    );
    for account in accounts {
        let db_classify = Arc::clone(db);
        let task_label = format!("classify:new_emails:{}:model_ready", account.id);
        ai_background
            .submit_named(&task_label, async move {
                if let Err(e) = crate::services::classification::classify_new_emails(&db_classify, &account.id).await {
                    emit_account_log(
                        "error",
                        "classification",
                        &account.email,
                        &format!("Classification failed: {}", e),
                    );
                }
            })
            .await;
    }
    Ok(())
}

/// Enqueue the AI follow-up tasks (classification, memory extraction +
/// embedding + consolidation, search embeddings) onto `ai_background`.
async fn enqueue_ai_followups(
    db: &Arc<Database>,
    app: &AppHandle,
    account_id: &str,
    account_email: &str,
    ai_background: &crate::services::task_queue::TaskQueue,
    label_suffix: &str,
) {
    // Classification.
    {
        let db_classify = Arc::clone(db);
        let aid_classify = account_id.to_string();
        let email_classify = account_email.to_string();
        let task_label = format!("classify:new_emails:{}:{}", aid_classify, label_suffix);
        ai_background
            .submit_named(&task_label, async move {
                if let Err(e) = crate::services::classification::classify_new_emails(&db_classify, &aid_classify).await
                {
                    emit_account_log(
                        "error",
                        "classification",
                        &email_classify,
                        &format!("Classification failed: {}", e),
                    );
                }
            })
            .await;
    }

    // Junk scoring. Deterministic and model-free, so it runs on every new
    // message with no AI gate — it is cheaper than the classification pass it
    // sits beside.
    {
        let db_junk = Arc::clone(db);
        let aid_junk = account_id.to_string();
        let email_junk = account_email.to_string();
        let task_label = format!("junk:score:{}:{}", aid_junk, label_suffix);
        ai_background
            .submit_named(&task_label, async move {
                // Retrain first, so new mail is scored against a model that has
                // seen everything up to now — including any corrections the user
                // made since the last sync.
                if let Err(e) = crate::services::junk::train_models(&db_junk, &aid_junk).await {
                    emit_account_log("warn", "sync", &email_junk, &format!("Junk model training failed: {e}"));
                }
                match crate::services::junk::score_new_emails(&db_junk, &aid_junk).await {
                    Ok(0) => {}
                    Ok(n) => emit_account_log("debug", "sync", &email_junk, &format!("Junk scoring: {n} message(s)")),
                    Err(e) => emit_account_log("error", "sync", &email_junk, &format!("Junk scoring failed: {e}")),
                }
            })
            .await;
    }

    // Memory facts: extraction + embedding + consolidation.
    {
        let memory_cfg = crate::services::memory::config::get_config(db).ok();
        let mem_runs = memory_cfg
            .as_ref()
            .map(|c| c.enabled && c.extract_on_sync)
            .unwrap_or(false);
        let consolidation_enabled = memory_cfg.as_ref().map(|c| c.enabled).unwrap_or(false);

        if mem_runs || consolidation_enabled {
            let db_mem = Arc::clone(db);
            let app_mem = app.clone();
            let aid_mem = account_id.to_string();
            let email_mem = account_email.to_string();
            let task_kind = match (mem_runs, consolidation_enabled) {
                (true, true) => "memory:extract+consolidate",
                (true, false) => "memory:extract",
                (false, true) => "memory:consolidate",
                (false, false) => unreachable!("guarded above"),
            };
            let task_label = format!("{}:{}:{}", task_kind, aid_mem, label_suffix);
            ai_background
                .submit_named(&task_label, async move {
                    let memory_cfg_now = crate::services::memory::config::get_config(&db_mem).ok();
                    let mem_runs_now = memory_cfg_now
                        .as_ref()
                        .map(|c| c.enabled && c.extract_on_sync)
                        .unwrap_or(false);
                    let consolidation_enabled_now = memory_cfg_now.as_ref().map(|c| c.enabled).unwrap_or(false);

                    if !mem_runs_now && !consolidation_enabled_now {
                        return;
                    }

                    if mem_runs_now {
                        if let Err(e) =
                            crate::services::memory::extractor::extract_new_emails(&db_mem, &app_mem, &aid_mem).await
                        {
                            emit_account_log(
                                "error",
                                "memory",
                                &email_mem,
                                &format!("Memory extraction failed: {}", e),
                            );
                        }
                        if let Err(e) =
                            crate::services::memory::embeddings::embed_pending_facts(&db_mem, &app_mem, &aid_mem).await
                        {
                            emit_account_log("error", "memory", &email_mem, &format!("Fact embedding failed: {}", e));
                        }
                    }
                    if consolidation_enabled_now {
                        if let Err(e) =
                            crate::services::memory::consolidation::run_consolidation(&db_mem, Some(&app_mem), &aid_mem)
                        {
                            emit_account_log("error", "memory", &email_mem, &format!("Consolidation failed: {}", e));
                        }
                    }
                })
                .await;
        }
    }

    // Tasks: extract pending actions independently from memory facts.
    {
        let task_cfg = crate::services::tasks::config::get_config(db).ok();
        let task_runs = task_cfg
            .as_ref()
            .map(|c| c.enabled && c.extract_on_sync)
            .unwrap_or(false);

        if task_runs {
            let db_tasks = Arc::clone(db);
            let app_tasks = app.clone();
            let aid_tasks = account_id.to_string();
            let email_tasks = account_email.to_string();
            let task_label = format!("tasks:extract:{}:{}", aid_tasks, label_suffix);
            ai_background
                .submit_named(&task_label, async move {
                    let task_runs_now = crate::services::tasks::config::get_config(&db_tasks)
                        .ok()
                        .as_ref()
                        .map(|c| c.enabled && c.extract_on_sync)
                        .unwrap_or(false);
                    if !task_runs_now {
                        return;
                    }
                    if let Err(e) =
                        crate::services::tasks::extractor::extract_new_emails(&db_tasks, &app_tasks, &aid_tasks).await
                    {
                        emit_account_log(
                            "error",
                            "tasks",
                            &email_tasks,
                            &format!("Task extraction failed: {}", e),
                        );
                    }
                })
                .await;
        }
    }

    // Search embeddings — drain the entire backlog in 50-row batches. The
    // drain covers every account, newest mail first, and re-reads what is
    // pending before each batch: mail that arrives in any account while one
    // account's backlog drains goes ahead of that backlog.
    {
        let db_clone = Arc::clone(db);
        let app_handle = app.clone();
        let task_label = format!("embeddings:after_sync:{}:{}", account_id, label_suffix);
        ai_background
            .submit_named(&task_label, async move {
                const BATCH_SIZE: i32 = 50;
                const MAX_BATCHES: u32 = 10_000;
                let mut total: u32 = 0;
                for _ in 0..MAX_BATCHES {
                    match crate::services::embeddings::generate_embeddings(
                        &db_clone,
                        None,
                        Some(app_handle.clone()),
                        BATCH_SIZE,
                        None,
                    )
                    .await
                    {
                        Ok(0) => break,
                        Ok(n) => {
                            total += n;
                        }
                        Err(e) => {
                            emit_log(
                                "error",
                                "embeddings",
                                &format!("Embedding generation failed after {}: {}", total, e),
                            );
                            return;
                        }
                    }
                }
                // Only report when embeddings were actually generated — a
                // "Generated 0 embeddings" line is noise on an idle sync.
                if total > 0 {
                    emit_log("success", "embeddings", &format!("Generated {} embeddings", total));
                }
            })
            .await;
    }
}

/// Run Lens incremental extraction for the email IDs that were just synced.
/// Submitted as a single background task so a Lens with N enabled rows can't
/// occupy the AI queue indefinitely if one extraction hangs — it runs after
/// classification / memory / embeddings have already been queued. Builds the
/// AI provider from user preferences (same path as the user-triggered
/// "Run backfill" button) so errors here mirror what the user would see.
async fn enqueue_lens_incremental(
    db: &Arc<Database>,
    app: &AppHandle,
    account_id: &str,
    account_email: &str,
    ai_background: &crate::services::task_queue::TaskQueue,
    new_email_ids: &[String],
) {
    if new_email_ids.is_empty() {
        return;
    }
    let db_clone = Arc::clone(db);
    let app_clone = app.clone();
    let email_for_log = account_email.to_string();
    let ids = new_email_ids.to_vec();
    let task_label = format!("lens:incremental:{}:{}", account_id, ids.len());
    ai_background
        .submit_named(&task_label, async move {
            // Skip cheaply when there are no enabled lenses — avoids spinning
            // up the AI provider just to no-op.
            match db_clone.list_lenses() {
                Ok(ls) if ls.iter().any(|l| l.is_enabled) => {}
                Ok(_) => return,
                Err(e) => {
                    emit_account_log("warn", "lens", &email_for_log, &format!("List lenses failed: {e}"));
                    return;
                }
            }
            let provider = match crate::services::ai::AiService::load_provider(&db_clone) {
                Ok(p) => p,
                Err(e) => {
                    emit_account_log(
                        "warn",
                        "lens",
                        &email_for_log,
                        &format!("AI provider unavailable, skipping lens incremental: {e}"),
                    );
                    return;
                }
            };
            match crate::services::lenses::runner::on_emails_synced(db_clone, provider, &ids, Some(&app_clone)).await {
                Ok(0) => {}
                Ok(n) => emit_account_log(
                    "success",
                    "lens",
                    &email_for_log,
                    &format!("Lens incremental: extracted {n} row(s) from {} new email(s)", ids.len()),
                ),
                Err(e) => emit_account_log(
                    "error",
                    "lens",
                    &email_for_log,
                    &format!("Lens incremental failed: {e}"),
                ),
            }
        })
        .await;
}

// ── Constants shared by extra-mailbox sync paths ─────────────────────────────

const MAX_EXTRA_MAILBOX_EMAILS: u32 = 500;

/// Tries a failed download gets before it can be given up on.
const MAX_RETRY_COUNT: i32 = 3;

/// How long after its first failure a download can be given up on. The first
/// retries come within hours (see [`failed_download_due`]), so a count alone
/// could be spent by one outage.
const FAILED_DOWNLOAD_RETRY_WINDOW_SECS: i64 = 7 * 24 * 60 * 60;

/// Pure: whether a failed download has had its tries and its time.
fn failed_download_exhausted(retry_count: i32, failed_at: i64, now: i64) -> bool {
    retry_count >= MAX_RETRY_COUNT && now - failed_at >= FAILED_DOWNLOAD_RETRY_WINDOW_SECS
}

/// Pure: whether a failed download's next retry is due. Counted from the first
/// failure: the next sync, then 10 minutes, an hour, six hours, and a day more
/// for each retry after that. Retrying on every sync cost one download a
/// minute for the whole give-up window, and after a rate-limited first sync it
/// sent every failed message back to the provider each minute.
fn failed_download_due(retry_count: i32, failed_at: i64, now: i64) -> bool {
    const HOUR: i64 = 60 * 60;
    let wait = match retry_count {
        ..=0 => 0,
        1 => 10 * 60,
        2 => HOUR,
        3 => 6 * HOUR,
        n => 6 * HOUR + i64::from(n - 3) * 24 * HOUR,
    };
    now - failed_at >= wait
}

/// How long a folder pass keeps its position for a download that fails. Long
/// enough for an outage to pass, short enough that one message nothing can
/// download holds the rest of the folder back for a day at most.
const FAILED_FOLDER_DOWNLOAD_HOLD_SECS: i64 = 24 * 60 * 60;

/// Whether a folder pass stays at `position` so its next run lists a failed
/// download again. A failed message has no timestamp to tell where it sat, so
/// any position past the listing would strand it. The hold starts with the
/// first failure at `position` and ends after
/// [`FAILED_FOLDER_DOWNLOAD_HOLD_SECS`].
fn hold_for_failed_downloads(db: &Database, account: &Account, target: &SyncTarget, position: i64) -> bool {
    let key = extra_mailbox_failure_hold_key(&account.id, target);
    let now = crate::services::clock::now_secs();
    let held_since = db
        .get_preference(&key)
        .ok()
        .flatten()
        .as_deref()
        .and_then(parse_forward_gap)
        .filter(|(held_at, _)| *held_at == position)
        .map(|(_, since)| since);
    match held_since {
        None => {
            set_sync_preference(db, account, &key, &format!("{position}:{now}"));
            true
        }
        Some(since) if now - since < FAILED_FOLDER_DOWNLOAD_HOLD_SECS => true,
        Some(_) => {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!(
                    "Moving on in {}: some messages could not be downloaded for a day",
                    target.mailbox_value()
                ),
            );
            false
        }
    }
}
/// Upper bound on backfill pages walked in a single periodic sync. The
/// pagination is bounded so a stale mailbox with 10k+ history doesn't make
/// one sync take an hour — subsequent syncs resume where this one left off
/// (the per-mailbox backfill watermark moves backward each pass).
const MAX_BACKFILL_PAGES_PER_SYNC: u32 = 10;
const EXTRA_MAILBOX_BATCH_SIZE: usize = 20;
/// Hard cap on custom folders synced per account, so a pathological server
/// (thousands of folders) can't explode sync time. Exceeding it logs a
/// warning — never a silent cap.
const MAX_CUSTOM_FOLDERS_PER_ACCOUNT: usize = 50;
/// Backfill page budget SHARED across all custom folders in one sync run
/// (canonical mailboxes keep their own per-mailbox budget). Keeps the first
/// sync of a many-folder account bounded; later runs resume from the
/// per-folder cursors.
const MAX_CUSTOM_BACKFILL_PAGES_PER_SYNC: u32 = 20;

/// One mailbox the two-pass (incremental + backfill) machinery can sync:
/// either a canonical well-known mailbox or a custom folder addressed by its
/// exact server path.
#[derive(Debug, Clone, PartialEq)]
enum SyncTarget {
    Canonical(ExtraMailbox),
    CustomFolder { server_path: String },
}

impl SyncTarget {
    /// The `emails.mailbox` column value for messages of this target. Also
    /// used as the human-readable mailbox label in sync log lines and as the
    /// segment of the watermark preference keys.
    fn mailbox_value(&self) -> String {
        match self {
            SyncTarget::Canonical(mailbox) => mailbox.as_str().to_string(),
            SyncTarget::CustomFolder { server_path } => format!("folder:{server_path}"),
        }
    }

    /// List one page of message refs for this target.
    async fn list_messages(
        &self,
        email_provider: &dyn EmailProvider,
        max_results: u32,
        after_timestamp: Option<i64>,
        before_timestamp: Option<i64>,
    ) -> Result<Vec<crate::sync::provider::MessageRef>> {
        match self {
            SyncTarget::Canonical(mailbox) => {
                email_provider
                    .list_mailbox_messages(*mailbox, max_results, after_timestamp, before_timestamp)
                    .await
            }
            SyncTarget::CustomFolder { server_path } => {
                email_provider
                    .list_folder_messages(server_path, max_results, after_timestamp, before_timestamp)
                    .await
            }
        }
    }
}

/// Lower bound for an extra-mailbox listing.
///
/// Both inputs are floors and the stricter one wins: `sync_from` is the date
/// the user configured for the account (never fetch older than this), and
/// `watermark` is how far a previous pass already got (never re-fetch below
/// it). `None` for both means the account syncs its full history.
fn extra_mailbox_after_timestamp(sync_from: Option<i64>, watermark: Option<i64>) -> Option<i64> {
    match (sync_from, watermark) {
        (Some(floor), Some(mark)) => Some(floor.max(mark)),
        (floor, None) => floor,
        (None, mark) => mark,
    }
}

fn extra_mailbox_forward_key(account_id: &str, target: &SyncTarget) -> String {
    format!("extra_mailbox_sync:{}:{}", account_id, target.mailbox_value())
}

fn extra_mailbox_backfill_key(account_id: &str, target: &SyncTarget) -> String {
    format!("extra_mailbox_backfill:{}:{}", account_id, target.mailbox_value())
}

/// Marks "the sync range widened; the extra-mailbox backfill owes a reset".
/// Account-scoped rather than per-mailbox: the set of mailboxes is open-ended
/// (one key per custom folder) and they all reopen together.
fn extra_mailbox_backfill_reset_key(account_id: &str) -> String {
    format!("extra_mailbox_backfill_reset_pending:{account_id}")
}

fn extra_mailbox_backfill_cursor_key(account_id: &str, target: &SyncTarget) -> String {
    format!(
        "extra_mailbox_backfill_cursor:{}:{}",
        account_id,
        target.mailbox_value()
    )
}

/// Whether a persisted backfill cursor is a position in a mailbox's history or
/// wreckage to be thrown away.
///
/// The cursor records "walked back to here". Zero or negative is not a date: it
/// is the trace of an undated message (Gmail reports `internalDate` "0" for the
/// occasional spam) having dragged the walk to the epoch — after which the loop
/// reads it as "older than the account floor" and latches the mailbox as fully
/// swept, hiding everything older for good.
///
/// An absent or unparseable cursor is *not* corrupt: both already fall through
/// to the "start from now()" default without latching anything.
fn backfill_cursor_is_corrupt(raw: Option<&str>) -> bool {
    matches!(raw.and_then(|s| s.parse::<i64>().ok()), Some(ts) if ts <= 0)
}

/// Forget how far the extra-mailbox backfill has walked for `account_id`.
///
/// The backfill records "swept back to the account floor" as a done marker plus
/// a cursor, per mailbox. Both statements are only true relative to the floor
/// they were written under, so widening the sync range has to drop them —
/// otherwise Sent/Spam/Trash and every custom folder stay frozen at the
/// narrower range no matter what the user picks afterwards (issue #50).
///
/// The forward (incremental) watermark is deliberately left alone: it tracks
/// the newest message seen, which a wider floor does not invalidate.
fn reset_extra_mailbox_backfill(db: &Arc<Database>, account_id: &str) -> Result<()> {
    for prefix in [
        format!("extra_mailbox_backfill:{account_id}:"),
        format!("extra_mailbox_backfill_cursor:{account_id}:"),
    ] {
        db.delete_preferences_with_prefix(&prefix)?;
    }
    Ok(())
}

/// Queue [`reset_extra_mailbox_backfill`] for `account_id`'s next sync.
///
/// Called when the user widens the sync range. The reset is *queued* rather
/// than performed here because a sync may still be running to the old range:
/// it holds an `Account` snapshot with the old floor, and its extra-mailbox
/// phase never checks the abort flag, so it can write the "swept back to the
/// floor" marker straight back over a reset done at this point — pinning
/// Sent/Spam/Trash to the range the user has just abandoned.
///
/// Persisting the request also makes it survive a restart, so quitting between
/// the settings change and the next sync no longer loses it.
pub fn request_extra_mailbox_backfill_reset(db: &Arc<Database>, account_id: &str) -> Result<()> {
    db.set_preference(&extra_mailbox_backfill_reset_key(account_id), "1")
}

/// Apply a queued extra-mailbox reset, if there is one.
///
/// Runs at the start of every sync — the first moment the reset is safe, since
/// the caller holds the per-account sync lock and the run whose settings were
/// replaced has therefore fully exited.
///
/// Failures are logged and leave the request in place: the reset is idempotent,
/// so retrying it on the next sync is strictly better than dropping it and
/// leaving the mailboxes pinned.
fn apply_pending_extra_mailbox_backfill_reset(db: &Arc<Database>, account_id: &str) {
    let key = extra_mailbox_backfill_reset_key(account_id);
    match db.get_preference(&key) {
        Ok(None) => return,
        Ok(Some(_)) => {}
        Err(e) => {
            crate::services::logger::log(
                "error",
                "sync",
                format!("failed to read the pending backfill reset for {account_id}: {e}"),
            );
            return;
        }
    }

    if let Err(e) = reset_extra_mailbox_backfill(db, account_id) {
        crate::services::logger::log(
            "error",
            "sync",
            format!("failed to reopen the extra-mailbox backfill for {account_id}, will retry next sync: {e}"),
        );
        return;
    }

    if let Err(e) = db.delete_preference(&key) {
        crate::services::logger::log(
            "error",
            "sync",
            format!("failed to clear the pending backfill reset for {account_id}: {e}"),
        );
    }
}

/// All watermark preference keys of one custom folder (forward, backfill-done,
/// backfill-cursor, forward catch-up window). The folder-management ops use
/// this to carry watermarks across a rename and to clean up after a delete —
/// going through the same derivation functions the sync passes use keeps the
/// formats in lockstep.
pub(super) fn custom_folder_pref_keys(account_id: &str, server_path: &str) -> [String; 4] {
    sync_target_pref_keys(
        account_id,
        &SyncTarget::CustomFolder {
            server_path: server_path.to_string(),
        },
    )
}

fn sync_target_pref_keys(account_id: &str, target: &SyncTarget) -> [String; 4] {
    [
        extra_mailbox_forward_key(account_id, target),
        extra_mailbox_backfill_key(account_id, target),
        extra_mailbox_backfill_cursor_key(account_id, target),
        extra_mailbox_forward_gap_key(account_id, target),
    ]
}

/// Make the next passes list `mailbox` (an `emails.mailbox` value) from the
/// account's floor again instead of from where they last stopped. Used after a
/// UIDVALIDITY change: the rows that could be matched were re-keyed, and
/// listing the mailbox again is what re-downloads the rest. Already-stored
/// messages are dropped by id as usual, so this costs listings, not downloads.
///
/// Sent/Spam/Trash and custom folders forget their watermarks and walk their
/// whole history again over the following syncs. The inbox reopens its
/// incremental window, which one sync lists as far back as the provider's
/// per-sync paging cap allows (the newest ~1 000 messages on IMAP).
pub(super) fn reopen_mailbox_sync(db: &Database, account_id: &str, mailbox: &str) -> Result<()> {
    let target = match mailbox {
        "inbox" => return db.set_preference(&inbox_incremental_resume_key(account_id), "0"),
        "sent" => SyncTarget::Canonical(ExtraMailbox::Sent),
        "spam" => SyncTarget::Canonical(ExtraMailbox::Spam),
        "trash" => SyncTarget::Canonical(ExtraMailbox::Trash),
        other => match other.strip_prefix("folder:") {
            Some(server_path) => SyncTarget::CustomFolder {
                server_path: server_path.to_string(),
            },
            None => return Ok(()),
        },
    };
    for key in sync_target_pref_keys(account_id, &target) {
        db.delete_preference(&key)?;
    }
    Ok(())
}

/// Convert a folder plan (plus the LIST entries it came from, for delimiter
/// lookup) into the rows to persist. Role winners are stored with their role
/// so detection results are inspectable; custom folders as `custom`.
fn folder_upserts_from_plan(entries: &[ListedFolder], plan: &FolderPlan) -> Vec<FolderUpsert> {
    let mut upserts = Vec::new();
    for (role, raw_name) in &plan.roles {
        let entry = entries.iter().find(|e| &e.raw_name == raw_name);
        upserts.push(FolderUpsert {
            server_path: raw_name.clone(),
            display_name: crate::sync::folder_plan::decode_imap_utf7(raw_name),
            role: match role {
                WellKnownFolder::Sent => FolderRole::Sent,
                WellKnownFolder::Spam => FolderRole::Spam,
                WellKnownFolder::Trash => FolderRole::Trash,
            },
            delimiter: entry.and_then(|e| e.delimiter.clone()),
        });
    }
    for folder in &plan.custom {
        upserts.push(FolderUpsert {
            server_path: folder.raw_name.clone(),
            display_name: folder.display_name.clone(),
            role: FolderRole::Custom,
            delimiter: folder.delimiter.clone(),
        });
    }
    upserts
}

use crate::services::attachments::RuleSyncCtx;

/// Outcome of ingesting a batch of message refs for one mailbox pass.
#[derive(Debug, Default)]
struct IngestOutcome {
    /// Newly inserted emails (after dedup against `emails_exist_batch`).
    inserted: u32,
    /// Highest timestamp among inserted emails (used to advance the forward
    /// watermark).
    max_timestamp: i64,
    /// Lowest timestamp among inserted emails (used to advance the backfill
    /// watermark backward).
    min_timestamp: Option<i64>,
    /// New refs that could not be stored (download or insert failed). The
    /// passes keep their watermark or cursor where the next run lists these
    /// again: the shared failed-download retry cannot file them, because a
    /// provider's own parse may not know the mailbox (Outlook reports "inbox").
    failed: u32,
}

/// Fetch full messages for the given refs, force their mailbox/account, and
/// insert them in batches. Shared between forward incremental, backfill, and
/// the manual `resync_mailbox_full` recovery path so all three behave
/// identically with respect to mailbox tagging, attachment metadata, and
/// batching.
async fn ingest_mailbox_refs(
    db: &Arc<Database>,
    account_email: &str,
    account_id: &str,
    provider: &str,
    mailbox_name: &str,
    email_provider: &dyn EmailProvider,
    refs: Vec<crate::sync::provider::MessageRef>,
    rules_ctx: Option<&RuleSyncCtx<'_>>,
) -> IngestOutcome {
    if refs.is_empty() {
        return IngestOutcome::default();
    }

    let all_ids: Vec<String> = refs.iter().map(|r| r.id.clone()).collect();
    let existing_ids = match db.emails_exist_batch(&all_ids) {
        Ok(set) => set,
        Err(e) => {
            emit_account_log(
                "warn",
                "sync",
                account_email,
                &format!("Failed to check existing {} messages: {}", mailbox_name, e),
            );
            return IngestOutcome::default();
        }
    };
    // A message the provider lists under Sent is sent mail even when we already
    // hold it — the inbox pass files Gmail's INBOX+SENT self-sent mail as
    // 'inbox', and skipping the row outright would leave that fact unrecorded
    // forever. Correct the flag in place before dropping the known ids; this is
    // also what repairs databases populated before the flag existed.
    if mailbox_name == ExtraMailbox::Sent.as_str() && !existing_ids.is_empty() {
        let known: Vec<String> = existing_ids.iter().cloned().collect();
        match db.mark_emails_sent(&known) {
            Ok(0) => {}
            Ok(n) => emit_account_log(
                "debug",
                "sync",
                account_email,
                &format!("Marked {n} already-stored email(s) as sent"),
            ),
            Err(e) => emit_account_log(
                "error",
                "sync",
                account_email,
                &format!("Failed to flag already-stored sent email(s): {e}"),
            ),
        }
    }

    // The provider filing a message under Spam is news even when that id is
    // already stored: Gmail keeps a message's id across the move, so dropping
    // it as "known" left the row sitting in the inbox the user cleaned it out
    // of. The re-keying providers are handled after the insert below.
    if mailbox_name == ExtraMailbox::Spam.as_str() && !existing_ids.is_empty() {
        let known: Vec<String> = existing_ids.iter().cloned().collect();
        match db.file_emails_in_mailbox(&known, mailbox_name) {
            Ok(0) => {}
            Ok(n) => emit_account_log(
                "success",
                "sync",
                account_email,
                &format!("Moved {n} email(s) into Spam to match the provider"),
            ),
            Err(e) => emit_account_log(
                "error",
                "sync",
                account_email,
                &format!("Failed to file already-stored email(s) under Spam: {e}"),
            ),
        }
    }

    let new_refs: Vec<_> = refs.into_iter().filter(|r| !existing_ids.contains(&r.id)).collect();

    if new_refs.is_empty() {
        return IngestOutcome::default();
    }

    emit_account_log(
        "info",
        "sync",
        account_email,
        &format!("Downloading {} new {} email(s)...", new_refs.len(), mailbox_name),
    );

    let mut max_timestamp: i64 = 0;
    let mut min_timestamp: Option<i64> = None;
    let mut inserted: u32 = 0;
    let mut failed: u32 = 0;
    let mut first_batch = true;

    let batch_pause = inter_batch_delay(provider);
    for chunk in new_refs.chunks(EXTRA_MAILBOX_BATCH_SIZE) {
        if !first_batch {
            sleep(batch_pause).await;
        }
        first_batch = false;

        let ids: Vec<&str> = chunk.iter().map(|r| r.id.as_str()).collect();
        let batch_results = match email_provider.batch_get_messages(&ids).await {
            Ok(r) => r,
            Err(e) => {
                emit_account_log(
                    "warn",
                    "sync",
                    account_email,
                    &format!("Batch fetch failed for {}: {}", mailbox_name, e),
                );
                failed += chunk.len() as u32;
                continue;
            }
        };

        let mut chunk_emails: Vec<(Email, Vec<crate::sync::provider::AttachmentInfo>)> = Vec::new();
        for (msg_ref, result) in chunk.iter().zip(batch_results) {
            match result {
                Ok((mut email, _category, attachment_infos)) => {
                    email.account_id = account_id.to_string();
                    email.mailbox = mailbox_name.to_string();
                    if email.timestamp > max_timestamp {
                        max_timestamp = email.timestamp;
                    }
                    // Undated messages (Gmail occasionally reports internalDate 0)
                    // must not become the window's floor — see
                    // `get_min_timestamp_for_ids`.
                    if email.timestamp > 0 {
                        min_timestamp = Some(min_timestamp.map_or(email.timestamp, |m| m.min(email.timestamp)));
                    }
                    chunk_emails.push((email, attachment_infos));
                }
                Err(e) => {
                    failed += 1;
                    emit_account_log(
                        "warn",
                        "sync",
                        account_email,
                        &format!("Failed to download {} message {}: {}", mailbox_name, msg_ref.id, e),
                    );
                }
            }
        }

        if chunk_emails.is_empty() {
            continue;
        }

        let emails_only: Vec<Email> = chunk_emails.iter().map(|(e, _)| e.clone()).collect();
        if let Err(e) = db.insert_emails_batch(&emails_only) {
            emit_account_log(
                "warn",
                "sync",
                account_email,
                &format!("Failed to insert {} batch: {}", mailbox_name, e),
            );
            failed += chunk_emails.len() as u32;
            continue;
        }
        // Replace optimistic locally-stored sent copies now that the
        // provider's real Sent rows are in (Outlook/IMAP arrive via this pass).
        super::reconcile::reconcile_pending_sent(db, account_id, account_email, &emails_only);

        // The user's own shared-document messages, sent from another install
        // of theirs, reach this one only through Sent.
        if mailbox_name == ExtraMailbox::Sent.as_str() && crate::services::shared_docs::is_enabled(db) {
            match db.get_account(account_id) {
                Ok(Some(account)) => {
                    crate::services::shared_docs::ingest_arrivals(
                        db,
                        &account,
                        email_provider,
                        &chunk_emails,
                        crate::services::clock::now_secs(),
                    )
                    .await;
                }
                Ok(None) => {}
                Err(e) => emit_account_log(
                    "warn",
                    "sync",
                    account_email,
                    &format!("Shared documents in Sent could not be checked: {e}"),
                ),
            }
        }

        // IMAP and Graph re-key a move, so a message the user has just marked
        // as spam arrives as a brand new row while the copy it was moved away
        // from stays stored under its old id. Same message, same header.
        if mailbox_name == ExtraMailbox::Spam.as_str() {
            for email in &emails_only {
                let Some(header) = email.message_id.as_deref() else {
                    continue;
                };
                match db.hide_other_copies_of_message(account_id, header, &email.id, mailbox_name) {
                    Ok(0) => {}
                    Ok(n) => emit_account_log(
                        "debug",
                        "sync",
                        account_email,
                        &format!("Hid {n} older cop(ies) of a message the provider moved to Spam"),
                    ),
                    Err(e) => emit_account_log(
                        "warn",
                        "sync",
                        account_email,
                        &format!("Could not hide the older copy of a message moved to Spam: {e}"),
                    ),
                }
            }
        }

        let metas: Vec<_> = chunk_emails
            .iter()
            .flat_map(|(email, infos)| {
                infos.iter().map(move |info| {
                    (
                        email.id.clone(),
                        account_id.to_string(),
                        info.attachment_id.clone(),
                        info.filename.clone(),
                        info.mime_type.clone(),
                        info.size,
                        info.inline_data.clone(),
                    )
                })
            })
            .collect();
        if !metas.is_empty() {
            if let Err(e) = db.insert_email_attachment_metas_batch(&metas) {
                emit_account_log(
                    "warn",
                    "sync",
                    account_email,
                    &format!("Failed to insert {} attachment metas: {}", mailbox_name, e),
                );
            }
        }

        // Rules reach Sent and filed folders too (an IMAP server filter moving
        // invoices into a folder), never Spam or Trash.
        if let Some(ctx) = rules_ctx {
            for (email, infos) in &chunk_emails {
                crate::services::attachments::apply_rules_to_stored_email(
                    db,
                    Some(email_provider),
                    email,
                    infos,
                    ctx,
                    account_email,
                )
                .await;
            }
        }

        inserted += chunk_emails.len() as u32;
    }

    IngestOutcome {
        inserted,
        max_timestamp,
        min_timestamp,
        failed,
    }
}

/// Sync Sent / Spam / Trash mailboxes for an account.
///
/// Runs two passes per mailbox:
///
/// 1. **Forward incremental** — fetches messages with timestamp > the
///    per-mailbox forward watermark and advances the watermark when new mail
///    is ingested. This is the steady-state pass.
/// 2. **Backward backfill** — guarded by a per-mailbox done flag, walks the
///    mailbox history backward in `MAX_EXTRA_MAILBOX_EMAILS`-sized windows
///    using `before_timestamp`. Bounded by [`MAX_BACKFILL_PAGES_PER_SYNC`] so
///    one sync run never blocks indefinitely on a deep history; subsequent
///    syncs resume from where this one left off.
///
/// The two passes together cover the gap that the inbox sync's single 500-cap
/// query missed (see ExtraMailbox::all doc-comment for the original bug).
async fn sync_extra_mailboxes(
    db: &Arc<Database>,
    account: &Account,
    account_id: &str,
    email_provider: &dyn EmailProvider,
    rules_ctx: Option<&RuleSyncCtx<'_>>,
) -> Result<()> {
    // ── Folder discovery (IMAP LIST; Gmail/Outlook return empty) ─────────────
    // Non-fatal by design: a LIST hiccup must not break the canonical passes,
    // which fall back to their own resolution. The folders table keeps its
    // previous snapshot in that case.
    let custom_folders: Vec<String> = match email_provider.list_folders().await {
        Ok(entries) if !entries.is_empty() => {
            let plan = plan_folders(&entries);
            let upserts = folder_upserts_from_plan(&entries, &plan);
            if let Err(e) = db.upsert_folders_for_account(account_id, &upserts) {
                emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!("Failed to persist folder list: {}", e),
                );
            }
            // Persist the resolved RFC 6154 `\Archive` (or name-matched) folder
            // so the unified "All accounts → Archive" view includes IMAP mail.
            let archive_pref_key = format!("imap_archive_folder:{account_id}");
            let archive_pref_res = match crate::sync::folder_plan::resolve_archive_folder(&entries) {
                Some(path) => db.set_preference(&archive_pref_key, &path),
                None => db.delete_preference(&archive_pref_key),
            };
            if let Err(e) = archive_pref_res {
                emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!("Failed to persist IMAP archive folder mapping: {}", e),
                );
            }
            let mut folders: Vec<String> = plan.custom.into_iter().map(|f| f.raw_name).collect();
            if folders.len() > MAX_CUSTOM_FOLDERS_PER_ACCOUNT {
                emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!(
                        "Account has {} custom folders; syncing only the first {}",
                        folders.len(),
                        MAX_CUSTOM_FOLDERS_PER_ACCOUNT
                    ),
                );
                folders.truncate(MAX_CUSTOM_FOLDERS_PER_ACCOUNT);
            }
            folders
        }
        Ok(_) => Vec::new(),
        Err(e) => {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Folder discovery failed, using cached folder list: {}", e),
            );
            db.list_folders(account_id, Some(FolderRole::Custom))
                .map(|rows| rows.into_iter().map(|f| f.server_path).collect())
                .unwrap_or_default()
        }
    };

    // ── Canonical mailboxes (Sent/Spam/Trash), per-mailbox backfill budget ───
    for mailbox in ExtraMailbox::all().iter().copied() {
        let target = SyncTarget::Canonical(mailbox);
        sync_extra_mailbox_incremental(db, account, account_id, &target, email_provider, rules_ctx).await;

        let mut budget = MAX_BACKFILL_PAGES_PER_SYNC;
        sync_extra_mailbox_backfill(db, account, account_id, &target, email_provider, &mut budget, rules_ctx).await;
    }

    // ── Messages taken out of Spam in the provider's own clients ────────────
    reconcile_spam_moves(
        db,
        account,
        account_id,
        email_provider,
        crate::services::clock::now_secs(),
    )
    .await;

    // ── Custom folders, shared backfill budget across all folders ────────────
    let mut custom_budget = MAX_CUSTOM_BACKFILL_PAGES_PER_SYNC;
    for server_path in custom_folders {
        let target = SyncTarget::CustomFolder { server_path };
        sync_extra_mailbox_incremental(db, account, account_id, &target, email_provider, rules_ctx).await;
        sync_extra_mailbox_backfill(
            db,
            account,
            account_id,
            &target,
            email_provider,
            &mut custom_budget,
            rules_ctx,
        )
        .await;
    }

    // ── What the user did to stored mail in the provider's own clients ──────
    // Last, so a message moved into a folder is followed after that folder's
    // own pass has had the chance to ingest it.
    super::state_refresh::refresh_stored_mail_state(db, account, email_provider, crate::services::clock::now_secs())
        .await;

    Ok(())
}

/// How far back the spam reconciliation looks, widest first. Gmail and Outlook
/// purge Spam after 30 days, so an older local row is missing from the listing
/// whether or not the user rescued it, and checking it would cost one request
/// per row on every pass. IMAP servers may keep spam longer; there this is
/// simply the bound on how much of the folder is reconciled.
///
/// The narrower windows are the fallback for a Spam folder too busy to list in
/// one go (see [`MAX_SPAM_RECONCILE_LISTING`]): such an account reconciles a
/// shorter stretch of history rather than nothing at all.
const SPAM_RECONCILE_WINDOWS_SECS: [i64; 3] = [30 * 86_400, 7 * 86_400, 2 * 86_400];

/// Minimum gap between two spam checks of one account. Gmail is polled every
/// minute and a rescue from Spam is rare, so checking on every poll would
/// repeat the Spam listing ~60 times an hour for nothing; a rescued message
/// shows up within this delay instead.
const SPAM_RECONCILE_INTERVAL_SECS: i64 = 7 * 60;

/// Longest Spam listing the reconciliation diffs against. A truncated listing
/// is unsound — every id cut off it looks like a message that left Spam — so
/// the window narrows until the listing fits instead.
const MAX_SPAM_RECONCILE_LISTING: u32 = 2_000;

/// Move local Spam rows whose message the user has since taken out of Spam at
/// the provider ("Not spam", or a move to Trash) to where it lives now.
///
/// The fetch passes are insert-only: the inbox pass skips ids it already
/// stores and the Spam pass only adds, so a rescued message stayed in Spam
/// locally forever. How the message is found again depends on the provider:
/// Gmail keeps its id across the move, while IMAP (new UID) and Graph (new item
/// id) re-key it and only the Message-ID header finds it — see
/// [`EmailProvider::locate_message`]. Neither re-keying provider re-lists the
/// message either (both filter on the received date, which a move leaves
/// untouched), so the local row is re-keyed in place rather than re-downloaded.
///
/// Diffs recent local spam against one Spam listing and asks the provider only
/// about rows missing from it: a steady-state pass costs one listing, and none
/// at all when there is no recent local spam. Non-fatal: failures are logged
/// and the rows keep their mailbox until the next pass.
async fn reconcile_spam_moves(
    db: &Arc<Database>,
    account: &Account,
    account_id: &str,
    email_provider: &dyn EmailProvider,
    now: i64,
) {
    // A stamp in the future (the clock moved back) does not count as recent.
    let last_check_key = format!("spam_reconcile_last:{account_id}");
    let last_check = db
        .get_preference(&last_check_key)
        .ok()
        .flatten()
        .and_then(|s| s.parse::<i64>().ok());
    if last_check.is_some_and(|t| (0..SPAM_RECONCILE_INTERVAL_SECS).contains(&(now - t))) {
        return;
    }
    let spam = ExtraMailbox::Spam.as_str();
    let widest_since = now - SPAM_RECONCILE_WINDOWS_SECS[0];

    let local_rows = match db.emails_in_mailbox_since(account_id, spam, widest_since) {
        Ok(rows) if rows.is_empty() => return,
        Ok(rows) => rows,
        Err(e) => {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Could not read local spam to check for moved messages: {e}"),
            );
            return;
        }
    };

    // Widest window whose listing fits in one go. A listing that hit the cap
    // may be truncated, and the diff would then read the cut-off ids as
    // messages that left Spam.
    let mut fitted: Option<(i64, Vec<crate::sync::provider::MessageRef>)> = None;
    for window in SPAM_RECONCILE_WINDOWS_SECS {
        let since = now - window;
        match email_provider
            .list_mailbox_messages(ExtraMailbox::Spam, MAX_SPAM_RECONCILE_LISTING, Some(since), None)
            .await
        {
            Ok(refs) if (refs.len() as u32) < MAX_SPAM_RECONCILE_LISTING => {
                fitted = Some((since, refs));
                break;
            }
            Ok(_) => continue,
            Err(e) => {
                emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!("Could not list Spam to check for moved messages: {e}"),
                );
                return;
            }
        }
    }
    // Stamped once a listing call has succeeded, so a failed one is retried on
    // the next sync rather than a whole interval later — but a Spam folder too
    // busy for even the narrowest window is not re-listed every minute.
    if let Err(e) = db.set_preference(&last_check_key, &now.to_string()) {
        emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!("Could not record when Spam was last checked: {e}"),
        );
    }
    let Some((since, listed)) = fitted else {
        emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!(
                "Spam holds {MAX_SPAM_RECONCILE_LISTING}+ messages even over the last {} days; skipping the check for messages moved out of it",
                SPAM_RECONCILE_WINDOWS_SECS[SPAM_RECONCILE_WINDOWS_SECS.len() - 1] / 86_400
            ),
        );
        return;
    };
    // Only rows the listing actually covers can be diffed against it.
    let local_rows = if since == widest_since {
        local_rows
    } else {
        match db.emails_in_mailbox_since(account_id, spam, since) {
            Ok(rows) if rows.is_empty() => return,
            Ok(rows) => rows,
            Err(e) => {
                emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!("Could not read local spam to check for moved messages: {e}"),
                );
                return;
            }
        }
    };
    let still_spam: std::collections::HashSet<&str> = listed.iter().map(|r| r.id.as_str()).collect();

    // Rows whose message the provider no longer has ("Delete forever", "Empty
    // Spam now"). Remembered so they are asked about once, not on every sync
    // until they age out of the window; pruned to the window on each write.
    let gone_key = format!("spam_reconcile_gone:{account_id}");
    let previously_gone: std::collections::HashSet<String> = db
        .get_preference(&gone_key)
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default();
    let mut gone: Vec<&str> = Vec::new();

    let mut moved: u32 = 0;
    let mut dropped: u32 = 0;
    for (id, header) in local_rows.iter().filter(|(id, _)| !still_spam.contains(id.as_str())) {
        if previously_gone.contains(id) {
            gone.push(id);
            continue;
        }
        match email_provider.locate_message(id, header.as_deref()).await {
            Ok(Some(loc)) => {
                // Still in Spam under the same id: it landed after the listing
                // was taken.
                if loc.id == *id && loc.mailbox == spam {
                    continue;
                }
                // IMAP and Graph re-key a move, and the inbox pass does not
                // re-list the message (both filter on the received date, which
                // a move leaves untouched) — so the row is re-keyed in place,
                // carrying its tags, body and embeddings. When the new id is
                // already stored the Spam row is a duplicate instead.
                let already_stored = loc.id != *id
                    && db
                        .emails_exist_batch(std::slice::from_ref(&loc.id))
                        .map(|found| found.contains(&loc.id))
                        .unwrap_or(false);
                let outcome = if already_stored {
                    db.delete_email(id).map(|()| false)
                } else {
                    db.migrate_email_id(id, &loc.id, &loc.mailbox).map(|()| true)
                };
                match outcome {
                    Ok(true) => moved += 1,
                    Ok(false) => dropped += 1,
                    Err(e) => emit_account_log(
                        "warn",
                        "sync",
                        &account.email,
                        &format!("Could not file message {id} where the provider moved it: {e}"),
                    ),
                }
            }
            // The local row is kept: it still carries the provider's spam
            // label, which the junk detector's golden set reads.
            Ok(None) => gone.push(id),
            Err(e) => emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Could not check whether message {id} is still in Spam: {e}"),
            ),
        }
    }

    let gone_changed = gone.len() != previously_gone.len() || gone.iter().any(|id| !previously_gone.contains(*id));
    if gone_changed {
        let saved = serde_json::to_string(&gone)
            .map_err(AppError::from)
            .and_then(|json| db.set_preference(&gone_key, &json));
        if let Err(e) = saved {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Could not remember spam messages deleted at the provider: {e}"),
            );
        }
    }

    if moved > 0 {
        emit_account_log(
            "success",
            "sync",
            &account.email,
            &format!("Moved {moved} email(s) out of Spam to match the provider"),
        );
    }
    if dropped > 0 {
        emit_account_log(
            "debug",
            "sync",
            &account.email,
            &format!("Removed {dropped} Spam cop(ies) of messages already stored where the provider moved them"),
        );
    }
}

/// Pull the provider's Drafts folder into the local `drafts` table, for
/// providers whose drafts the sync reads (Gmail and Outlook both ways, IMAP
/// read-only). Non-fatal: logs and returns on error so a drafts hiccup never
/// fails the overall sync.
async fn pull_drafts_if_supported(db: &Arc<Database>, account: &Account, email_provider: &dyn EmailProvider) {
    if !crate::sync::provider::provider_reads_drafts(&account.provider) {
        return;
    }
    match super::compose::pull_provider_drafts(db, account, email_provider).await {
        Ok(count) if count > 0 => emit_account_log(
            "debug",
            "sync",
            &account.email,
            &format!(
                "Pulled {count} draft{} from provider",
                if count == 1 { "" } else { "s" }
            ),
        ),
        Ok(_) => {}
        Err(e) => emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!("Draft pull failed (non-fatal): {e}"),
        ),
    }
}

/// A window of one extra mailbox the forward pass could not list in one go,
/// persisted as `"<ceiling>:<high>"`: the part between the watermark and
/// `ceiling` is still to be listed, and `high` is the newest message the
/// truncated listing reached — the watermark once the window is closed.
fn extra_mailbox_forward_gap_key(account_id: &str, target: &SyncTarget) -> String {
    format!("extra_mailbox_forward_gap:{}:{}", account_id, target.mailbox_value())
}

/// Where a folder pass is holding for a failed download, persisted as
/// `"<position>:<since>"`.
fn extra_mailbox_failure_hold_key(account_id: &str, target: &SyncTarget) -> String {
    format!("extra_mailbox_failure_hold:{}:{}", account_id, target.mailbox_value())
}

fn parse_forward_gap(raw: &str) -> Option<(i64, i64)> {
    let (ceiling, high) = raw.split_once(':')?;
    Some((ceiling.parse().ok()?, high.parse().ok()?))
}

/// One listing of the forward pass, ingested.
struct ForwardWindow {
    outcome: IngestOutcome,
    /// The listing came back full, so older messages may remain in the range.
    truncated: bool,
    /// Oldest stored message among the listed ones (new or already known).
    oldest: Option<i64>,
}

/// List `(after, before)` newest-first, capped at [`MAX_EXTRA_MAILBOX_EMAILS`],
/// and ingest it. `None` when the listing itself failed (already logged).
#[allow(clippy::too_many_arguments)]
async fn ingest_forward_window(
    db: &Arc<Database>,
    account: &Account,
    account_id: &str,
    target: &SyncTarget,
    email_provider: &dyn EmailProvider,
    rules_ctx: Option<&RuleSyncCtx<'_>>,
    after_timestamp: Option<i64>,
    before_timestamp: Option<i64>,
) -> Option<ForwardWindow> {
    let mailbox_name = target.mailbox_value();
    let refs = match target
        .list_messages(
            email_provider,
            MAX_EXTRA_MAILBOX_EMAILS,
            after_timestamp,
            before_timestamp,
        )
        .await
    {
        Ok(refs) => refs,
        Err(e) => {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Failed to list {} mailbox: {}", mailbox_name, e),
            );
            return None;
        }
    };
    let truncated = refs.len() >= MAX_EXTRA_MAILBOX_EMAILS as usize;
    let ref_ids: Vec<String> = refs.iter().map(|r| r.id.clone()).collect();
    let outcome = ingest_mailbox_refs(
        db,
        &account.email,
        account_id,
        &account.provider,
        &mailbox_name,
        email_provider,
        refs,
        rules_ctx,
    )
    .await;
    if outcome.inserted > 0 {
        emit_account_log(
            "success",
            "sync",
            &account.email,
            &format!("Synced {} new {} email(s)", outcome.inserted, mailbox_name),
        );
    }
    let oldest = if truncated {
        match db.get_min_timestamp_for_ids(&ref_ids) {
            Ok(oldest) => oldest,
            Err(e) => {
                emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!("Could not read how far the {} listing reached: {}", mailbox_name, e),
                );
                None
            }
        }
    } else {
        None
    };
    Some(ForwardWindow {
        outcome,
        truncated,
        oldest,
    })
}

/// Persist `value` under `key`, logging a failure (the pass then simply
/// repeats work on its next run).
fn set_sync_preference(db: &Database, account: &Account, key: &str, value: &str) {
    if let Err(e) = db.set_preference(key, value) {
        emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!("Failed to persist sync position {key}: {e}"),
        );
    }
}

/// Forward incremental pass for one extra mailbox: fetches the messages newer
/// than the persisted watermark and advances the watermark to the newest one.
///
/// A listing is capped at [`MAX_EXTRA_MAILBOX_EMAILS`] newest-first, so a
/// burst larger than that cannot be taken in one go. Moving the watermark to
/// the newest message then stranded the rest of the burst below it; instead
/// the pass records the unlisted part as a gap (see
/// [`extra_mailbox_forward_gap_key`]) and works it off on the following runs
/// before listing forward again. A window with a failed download keeps the
/// watermark, and a full listing or catch-up window with one stays where it is
/// (see [`hold_for_failed_downloads`]), so the next run lists that message again.
async fn sync_extra_mailbox_incremental(
    db: &Arc<Database>,
    account: &Account,
    account_id: &str,
    target: &SyncTarget,
    email_provider: &dyn EmailProvider,
    rules_ctx: Option<&RuleSyncCtx<'_>>,
) {
    let pref_key = extra_mailbox_forward_key(account_id, target);
    let gap_key = extra_mailbox_forward_gap_key(account_id, target);
    let mut watermark = db
        .get_preference(&pref_key)
        .ok()
        .flatten()
        .and_then(|s| s.parse::<i64>().ok());

    // ── Finish a window a previous run could not list in one go ─────────────
    if let Some((ceiling, high)) = db
        .get_preference(&gap_key)
        .ok()
        .flatten()
        .as_deref()
        .and_then(parse_forward_gap)
    {
        let after_timestamp = extra_mailbox_after_timestamp(account.sync_from_timestamp, watermark);
        let Some(window) = ingest_forward_window(
            db,
            account,
            account_id,
            target,
            email_provider,
            rules_ctx,
            after_timestamp,
            Some(ceiling),
        )
        .await
        else {
            return;
        };
        if window.outcome.failed > 0 && hold_for_failed_downloads(db, account, target, ceiling) {
            return;
        }
        if window.truncated {
            match window.oldest {
                Some(oldest) if oldest < ceiling => {
                    set_sync_preference(db, account, &gap_key, &format!("{oldest}:{high}"));
                    return;
                }
                // Defensive: a full page that does not reach below the ceiling
                // cannot make progress. Close the window rather than loop on it.
                _ => emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!(
                        "Could not finish the {} catch-up window; moving on",
                        target.mailbox_value()
                    ),
                ),
            }
        }
        if window.outcome.failed > 0 {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!(
                    "{} {} message(s) could not be downloaded while catching up",
                    window.outcome.failed,
                    target.mailbox_value()
                ),
            );
        }
        let closed = watermark.map_or(high, |mark| mark.max(high));
        watermark = Some(closed);
        set_sync_preference(db, account, &pref_key, &closed.to_string());
        if let Err(e) = db.delete_preference(&gap_key) {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!("Failed to clear the {} catch-up window: {e}", target.mailbox_value()),
            );
        }
    }

    // ── Forward listing ──────────────────────────────────────────────────────
    // On a mailbox's first pass there is no watermark, so the account's
    // configured sync date is the only thing keeping this from pulling the
    // newest MAX_EXTRA_MAILBOX_EMAILS messages of all time.
    let after_timestamp = extra_mailbox_after_timestamp(account.sync_from_timestamp, watermark);
    let Some(window) = ingest_forward_window(
        db,
        account,
        account_id,
        target,
        email_provider,
        rules_ctx,
        after_timestamp,
        None,
    )
    .await
    else {
        return;
    };

    let newest = after_timestamp.unwrap_or(0).max(window.outcome.max_timestamp);
    if window.truncated {
        // A gap would start below the failed download and never list it again.
        if window.outcome.failed > 0 && hold_for_failed_downloads(db, account, target, after_timestamp.unwrap_or(0)) {
            return;
        }
        // The watermark stays; the unlisted, older part becomes the gap.
        if let Some(oldest) = window.oldest {
            set_sync_preference(db, account, &gap_key, &format!("{oldest}:{newest}"));
        }
        return;
    }
    if window.outcome.failed > 0 {
        // Keep the watermark so the next run lists the failed message again.
        return;
    }
    if window.outcome.inserted > 0 && newest > 0 {
        set_sync_preference(db, account, &pref_key, &newest.to_string());
    }
}

/// Backward backfill pass for one extra mailbox.
///
/// Walks the mailbox history in `MAX_EXTRA_MAILBOX_EMAILS`-sized windows using
/// `before_timestamp = cursor`. The cursor starts at `now()` on first run
/// (or the last persisted position) and moves strictly backward each
/// iteration. This is intentionally NOT anchored at the oldest DB row —
/// real-user gaps live INSIDE the stored history (e.g. the 2024-10 → 2025-12
/// Sent gap where 2018+2026 sent emails are present but 2025 is missing).
/// Anchoring at the oldest row would skip the entire interior gap.
///
/// Each iteration:
/// - Fetch up to `MAX_EXTRA_MAILBOX_EMAILS` refs with `before_timestamp = cursor`.
/// - Ingest (`emails_exist_batch` dedupes against existing DB rows so already-
///   known messages are simply re-confirmed, not re-downloaded).
/// - Advance cursor to the minimum timestamp known for any returned ref
///   (inserted in this pass, or already in DB) so each iteration moves
///   strictly back.
/// - Persist cursor every iteration so partial progress survives crashes.
///
/// Done conditions (sets `extra_mailbox_backfill` to "1"):
/// - Provider returns an empty page — reached the start of mailbox history.
/// - Cursor would fall to/below `sync_from_floor` — user does not want older.
/// - Cannot advance the cursor (defensive — should not happen with the
///   `get_min_timestamp_for_ids` fallback below).
///
/// `budget` caps how many pages this call may walk and is decremented as
/// pages are consumed — canonical mailboxes pass a fresh per-mailbox budget,
/// custom folders share one budget across all folders of the account so a
/// many-folder first sync stays bounded. The manual `resync_mailbox_full`
/// recovery path passes `u32::MAX` to walk to exhaustion.
async fn sync_extra_mailbox_backfill(
    db: &Arc<Database>,
    account: &Account,
    account_id: &str,
    target: &SyncTarget,
    email_provider: &dyn EmailProvider,
    budget: &mut u32,
    rules_ctx: Option<&RuleSyncCtx<'_>>,
) {
    let mailbox_name = target.mailbox_value();
    let mailbox_name = mailbox_name.as_str();
    let done_key = extra_mailbox_backfill_key(account_id, target);
    let cursor_key = extra_mailbox_backfill_cursor_key(account_id, target);

    // Self-heal installs that were latched by an undated message before the
    // guards below existed. Runs before the done check, because a latched
    // mailbox returns there without ever looking at its cursor. Idempotent: the
    // repair drops both keys, so the walk restarts from now() and a healthy
    // mailbox never enters this branch at all.
    if backfill_cursor_is_corrupt(db.get_preference(&cursor_key).ok().flatten().as_deref()) {
        let _ = db.delete_preference(&cursor_key);
        let _ = db.delete_preference(&done_key);
        emit_account_log(
            "info",
            "sync",
            &account.email,
            &format!(
                "Reopening the {} backfill — its saved position was not a date",
                target.mailbox_value()
            ),
        );
    }

    if matches!(db.get_preference(&done_key).ok().flatten().as_deref(), Some("1")) {
        return;
    }

    // Cursor starts at the persisted position, or `now()` for a fresh run.
    // We deliberately do NOT anchor at the oldest DB timestamp — interior
    // gaps would be skipped.
    let mut before_timestamp = db
        .get_preference(&cursor_key)
        .ok()
        .flatten()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or_else(|| chrono::Utc::now().timestamp());

    let sync_from_floor = account.sync_from_timestamp.unwrap_or(0);
    let mut total_inserted: u32 = 0;

    while *budget > 0 {
        if before_timestamp <= sync_from_floor {
            // Past the configured account sync floor — nothing older to fetch.
            let _ = db.set_preference(&done_key, "1");
            break;
        }
        *budget -= 1;

        let refs = match target
            .list_messages(
                email_provider,
                MAX_EXTRA_MAILBOX_EMAILS,
                // The floor has to bound the request itself, not just the
                // decision to make another one: an unbounded page reaches
                // below the account's sync date and every message on it gets
                // ingested regardless of the loop guard above.
                account.sync_from_timestamp,
                Some(before_timestamp),
            )
            .await
        {
            Ok(refs) => refs,
            Err(e) => {
                emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!("Backfill of {} failed: {}", mailbox_name, e),
                );
                return;
            }
        };

        if refs.is_empty() {
            // Reached the start of the mailbox history.
            let _ = db.set_preference(&done_key, "1");
            break;
        }

        let ref_ids: Vec<String> = refs.iter().map(|r| r.id.clone()).collect();
        let outcome = ingest_mailbox_refs(
            db,
            &account.email,
            account_id,
            &account.provider,
            mailbox_name,
            email_provider,
            refs,
            rules_ctx,
        )
        .await;
        total_inserted += outcome.inserted;

        if outcome.failed > 0 && hold_for_failed_downloads(db, account, target, before_timestamp) {
            emit_account_log(
                "warn",
                "sync",
                &account.email,
                &format!(
                    "Backfill of {} paused: {} message(s) could not be downloaded",
                    mailbox_name, outcome.failed
                ),
            );
            break;
        }

        // Determine how far the window actually reached so we can advance
        // strictly backward. Prefer the freshly-inserted min timestamp.
        // If the page was all duplicates, look up min(timestamp) for the
        // returned IDs in the DB — that's how far back the provider's
        // window stretched, regardless of whether anything new came of it.
        let candidate_min = match outcome.min_timestamp {
            Some(min_ts) => Some(min_ts),
            None => db.get_min_timestamp_for_ids(&ref_ids).ok().flatten(),
        };

        match candidate_min {
            Some(min_ts) if min_ts < before_timestamp => {
                before_timestamp = min_ts;
                if let Err(e) = db.set_preference(&cursor_key, &before_timestamp.to_string()) {
                    emit_account_log(
                        "debug",
                        "sync",
                        &account.email,
                        &format!("Failed to persist {} backfill cursor: {}", mailbox_name, e),
                    );
                }
            }
            None if outcome.failed > 0 => {
                // Nothing on the page could be stored, so the cursor cannot
                // move — but the history below it is not swept. Stop for this
                // run and list the page again on the next one.
                emit_account_log(
                    "warn",
                    "sync",
                    &account.email,
                    &format!(
                        "Backfill of {} paused: {} message(s) could not be downloaded",
                        mailbox_name, outcome.failed
                    ),
                );
                break;
            }
            _ => {
                // Cannot advance with the same cursor — provider returned
                // a non-empty page where every ref is at/above the cursor.
                // Mark done so we don't infinite-loop. This is defensive;
                // normal operation should always have a candidate_min < cursor.
                let _ = db.set_preference(&done_key, "1");
                break;
            }
        }
    }

    if total_inserted > 0 {
        emit_account_log(
            "success",
            "sync",
            &account.email,
            &format!("Backfilled {} older {} email(s)", total_inserted, mailbox_name),
        );
    }
}

/// Manually triggered full re-scan of one mailbox. Holds the account's sync
/// lock (see [`sync_account_with_contention`]) for its whole run.
///
/// Clears the per-mailbox backfill done flag and walks the entire history to
/// exhaustion, deduplicating against existing rows. Use this to recover from
/// gaps left by older sync versions that never had a dedicated Sent pass
/// (e.g. the 2024-10 → 2025-12 gap on real user data). Returns the number of
/// newly inserted emails.
pub async fn resync_mailbox_full(
    db: &Arc<Database>,
    account: &Account,
    mailbox: ExtraMailbox,
    email_provider: &dyn EmailProvider,
    rules_ctx: Option<&RuleSyncCtx<'_>>,
    sync_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
) -> Result<u32> {
    let account_id = &account.id;
    let mailbox_name = mailbox.as_str();

    // Same per-account lock as `sync_account_with_contention`, in `Wait` mode:
    // the user asked for this rescan, so it queues behind a running sync
    // instead of being skipped — and never runs beside one.
    let account_lock = {
        let mut locks = sync_locks.lock().unwrap_or_else(PoisonError::into_inner);
        locks
            .entry(account_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    };
    let _sync_guard = tokio::time::timeout(INFLIGHT_SYNC_WAIT, account_lock.lock())
        .await
        .map_err(|_| {
            AppError::SyncError(format!(
                "a sync of {} is still running; try the {mailbox_name} resync again later",
                account.email
            ))
        })?;
    let target = SyncTarget::Canonical(mailbox);
    let done_key = extra_mailbox_backfill_key(account_id, &target);
    let cursor_key = extra_mailbox_backfill_cursor_key(account_id, &target);

    // Reset the done flag and the cursor so the backfill walks the full
    // history from "now" downward, regardless of any prior state — that's
    // the whole point of the recovery path.
    if let Err(e) = db.set_preference(&done_key, "0") {
        emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!("Failed to reset {} backfill flag: {}", mailbox_name, e),
        );
    }
    if let Err(e) = db.set_preference(&cursor_key, &chrono::Utc::now().timestamp().to_string()) {
        emit_account_log(
            "warn",
            "sync",
            &account.email,
            &format!("Failed to reset {} backfill cursor: {}", mailbox_name, e),
        );
    }

    // Snapshot DB size before BOTH passes so the reported delta reflects
    // every email recovered by the manual rescan (forward + backfill).
    let before_count = db.count_emails_in_mailbox(account_id, mailbox_name).unwrap_or(0);

    // Forward pass first to catch anything since the last successful sync.
    sync_extra_mailbox_incremental(db, account, account_id, &target, email_provider, rules_ctx).await;

    let mut budget = u32::MAX;
    sync_extra_mailbox_backfill(db, account, account_id, &target, email_provider, &mut budget, rules_ctx).await;

    let after_count = db
        .count_emails_in_mailbox(account_id, mailbox_name)
        .unwrap_or(before_count);
    Ok(after_count.saturating_sub(before_count) as u32)
}

// ── Sync-pass planner ────────────────────────────────────────────────────────

/// Which list-messages passes the main inbox sync should run, derived from
/// the account's `sync_from_timestamp` and what's already in the local DB.
/// See [`plan_sync_passes`] for the decision logic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SyncPlan {
    /// Lower bound (inclusive) for the uncapped backfill pass. `None` means
    /// the backfill loop is skipped entirely.
    pub backfill_after_timestamp: Option<i64>,
    /// Upper bound for the backfill pass — the oldest email already in the
    /// local DB. `None` on the very first sync, which makes the backfill
    /// fetch everything from `backfill_after_timestamp` up to "now".
    pub backfill_before_timestamp: Option<i64>,
    /// Whether to run the page-capped incremental pass (the
    /// `MAX_INCREMENTAL_EMAILS_PER_SYNC` loop).
    pub run_incremental: bool,
    /// Lower bound for the incremental pass. `None` when the pass is skipped.
    pub incremental_after_timestamp: Option<i64>,
}

#[cfg(test)]
mod contention_progress_tests {
    use super::*;
    use crate::services::events::seam_test_lock;

    /// Every sync that is asked for must close its progress stream, including
    /// the ones that decline to run.
    ///
    /// A caller (the UI, or a queued task) watches `sync-progress` to know when
    /// the account it asked about is done. `Skip` used to return `Ok(())`
    /// silently, so a caller tracking "this account is syncing" from those
    /// events had nothing to clear it with — the account stayed marked busy for
    /// the rest of the session and could never be synced again.
    // Synchronous on purpose: `seam_test_lock` is a `std::sync::MutexGuard`,
    // which must not be held across an `.await`. The call under test is driven
    // on a local runtime instead.
    #[test]
    fn a_skipped_sync_still_emits_a_terminal_progress_event() {
        let _seam = seam_test_lock();
        let sink = crate::services::events::install_for_testing();
        crate::services::logger::install_for_testing();

        let db = Arc::new(Database::new_for_testing().unwrap());
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let sync_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
            Arc::new(Mutex::new(HashMap::from([("acc-skip".to_string(), lock.clone())])));
        // Uncontended here — holding it is what makes the call under test skip.
        let _held = lock.try_lock().unwrap();

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(sync_account_with_contention(
                &db,
                "acc-skip",
                std::path::Path::new("/tmp"),
                None,
                crate::services::task_queue::TaskQueue::new(1, "test"),
                Arc::new(Mutex::new(HashMap::new())),
                sync_locks,
                SyncContention::Skip,
            ))
            .expect("a skipped sync is not an error");

        // Scoped to this account: the event sink is a process-global seam, so
        // tests running in parallel emit their own `sync-progress` into it.
        let statuses: Vec<String> = sink
            .payloads_for("sync-progress")
            .into_iter()
            .filter(|p| p.get("accountId").and_then(|v| v.as_str()) == Some("acc-skip"))
            .filter_map(|p| p.get("status")?.as_str().map(str::to_string))
            .collect();
        assert_eq!(
            statuses,
            vec!["complete".to_string()],
            "a skipped sync must report completion so watchers stop waiting on it"
        );

        crate::services::events::install(Arc::new(crate::services::events::NoopEventSink));
        crate::services::logger::install(Arc::new(crate::services::logger::NoopLogger));
    }
}

#[cfg(test)]
mod inter_batch_pacing_tests {
    use super::*;

    /// The pacing exists to avoid *provoking* throttling; the providers' own
    /// backoff handles it once provoked. Gmail's published limit is 250 quota
    /// units per user per second and `messages.get` costs 5, so a 20-message
    /// batch is 100 units — a batch every 400 ms is the break-even point.
    #[test]
    fn gmail_pacing_keeps_a_backfill_inside_the_documented_quota() {
        assert!(
            inter_batch_delay("gmail") >= Duration::from_millis(400),
            "20 messages = 100 quota units; faster than a batch per 400ms exceeds 250 units/s"
        );
    }

    #[test]
    fn every_known_provider_beats_the_old_flat_two_seconds() {
        // The regression this branch exists to fix: 2s per 20 messages is ~17
        // minutes of pure sleeping in a 10k-message backfill.
        for provider in ["gmail", "outlook", "imap"] {
            let delay = inter_batch_delay(provider);
            assert!(
                delay < Duration::from_secs(2),
                "{provider} still paces like the old flat delay: {delay:?}"
            );
        }
    }

    #[test]
    fn an_unknown_provider_keeps_the_conservative_pacing() {
        // A provider nobody has reasoned about gets the old safe value rather
        // than inheriting a limit that was derived for someone else's API.
        assert_eq!(inter_batch_delay("something-new"), Duration::from_secs(2));
    }
}

/// What one chunk download returns: the provider's per-message results.
type FetchedChunk = Result<
    Vec<
        Result<(
            Email,
            crate::sync::provider::EmailCategory,
            Vec<crate::sync::provider::AttachmentInfo>,
        )>,
    >,
>;

/// Start downloading `chunk` in the background, `pause` after now.
///
/// The pause keeps the provider pacing of [`inter_batch_delay`]: a request
/// still starts at least that long after the previous one answered.
fn spawn_chunk_fetch(
    set: &mut tokio::task::JoinSet<FetchedChunk>,
    provider: &Arc<dyn EmailProvider>,
    chunk: &[crate::sync::provider::MessageRef],
    pause: Duration,
) {
    let provider = Arc::clone(provider);
    let ids: Vec<String> = chunk.iter().map(|r| r.id.clone()).collect();
    set.spawn(async move {
        if !pause.is_zero() {
            sleep(pause).await;
        }
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        provider.batch_get_messages(&ids).await
    });
}

/// Pause between message batches, per provider.
///
/// Throttling is already handled *reactively* by the providers themselves:
/// Gmail and Outlook both retry 429s with exponential backoff and honour
/// `Retry-After`, Gmail gates the account when the hint outlasts its max
/// backoff and adds a growing pause to an account's next batches once one
/// meets the per-user rate limit. This delay only exists to avoid provoking
/// that during a large first sync, so it is derived from each provider's own
/// limit instead of being one flat guess for everybody — which is what it used
/// to be: a 2 s pause after every 20 messages, i.e. ~17 minutes of pure
/// sleeping in a 10k-message backfill, on providers whose quota never needed it.
///
/// - **Gmail** — 250 quota units per user per second, `messages.get` costs 5,
///   so a 20-message batch is 100 units. 500 ms holds a sustained backfill at
///   ~200 units/s, inside the limit with headroom, and the batch endpoint plus
///   its 429 retry absorbs the rest.
/// - **Outlook** — `batch_get_messages` falls back to twenty sequential
///   requests, which paces itself at network speed; Graph throttling is caught
///   by the provider's own backoff.
/// - **IMAP** — no request quota. Servers do throttle *logins*, and a chunk now
///   costs one login rather than twenty, so a short pause is ample.
/// - **Anything else** — keep the old conservative value; a provider nobody has
///   reasoned about should not inherit a limit derived for someone else's API.
fn inter_batch_delay(provider: &str) -> Duration {
    match provider {
        "gmail" => Duration::from_millis(500),
        "outlook" | "imap" => Duration::from_millis(250),
        _ => Duration::from_secs(2),
    }
}

/// Gmail's five inbox categories, in the order its own tabs use them.
const GMAIL_CATEGORIES: [&str; 5] = ["primary", "social", "promotions", "updates", "forums"];

/// Build the Gmail list-query fragment for an account's selected inbox
/// categories.
///
/// The selection is expressed as **negative** terms over `in:inbox` rather than
/// positive `category:` terms. Gmail's inbox tabs are optional — they are
/// commonly off on Google Workspace accounts — and on an account without them
/// `category:primary` matches *nothing at all*. A positive query therefore
/// syncs an empty inbox while `in:sent` keeps working, which is precisely how
/// an account can look "connected" yet never receive a message.
///
/// Negative terms degrade correctly in both worlds: with tabs on, the
/// deselected categories are excluded exactly as before; with tabs off there is
/// nothing to exclude, so the whole inbox comes through.
pub(super) fn gmail_label_filter(selected: &[String]) -> Option<String> {
    if selected.is_empty() {
        return Some("in:sent".to_string());
    }
    let excluded: Vec<String> = GMAIL_CATEGORIES
        .iter()
        .filter(|category| !selected.iter().any(|s| s == *category))
        .map(|category| format!("-category:{}", category))
        .collect();
    let inbox_clause = if excluded.is_empty() {
        "in:inbox".to_string()
    } else {
        format!("in:inbox {}", excluded.join(" "))
    };
    Some(format!("(({}) OR in:sent)", inbox_clause))
}

/// Read the anchors for `account` from the DB and run [`plan_sync_passes`]
/// over them. Split from the plan itself so the derivation stays testable
/// without a provider or the network.
///
/// Both watermarks are **inbox-scoped**. A locally stored Sent email must never
/// move either end of the range: at the top it would push the incremental
/// cursor past unsynced received mail, and at the bottom it would raise the
/// backfill floor above genuinely older inbox messages.
pub(super) fn resolve_sync_plan(db: &Database, account: &Account, account_id: &str) -> Result<SyncPlan> {
    // Clamped to now: a stored row dated in the future (sender clock skew)
    // would otherwise ask the provider for mail newer than that future
    // instant on every sync, i.e. nothing, freezing the inbox.
    let latest_timestamp = db
        .get_latest_email_timestamp_for_mailbox(account_id, "inbox")?
        .map(|latest| latest.min(chrono::Utc::now().timestamp()));
    let oldest_timestamp = db.get_oldest_email_timestamp_for_mailbox(account_id, "inbox")?;
    let backfill_swept_from = db.get_account_backfill_swept_from(account_id)?;
    let effective_sync_from = effective_sync_from(account);
    let resume = db
        .get_preference(&inbox_incremental_resume_key(account_id))?
        .and_then(|raw| raw.parse::<i64>().ok());
    let mut plan = plan_sync_passes(
        effective_sync_from,
        latest_timestamp,
        oldest_timestamp,
        backfill_swept_from,
    );
    plan.incremental_after_timestamp =
        incremental_after_with_resume(plan.incremental_after_timestamp, resume, effective_sync_from);
    let ceiling = db
        .get_preference(&inbox_backfill_ceiling_key(account_id))?
        .and_then(|raw| raw.parse::<i64>().ok());
    let plan = backfill_under_ceiling(plan, ceiling, effective_sync_from);
    let repair_done = db.get_preference(&inbox_gap_repair_key(account_id))?.is_some();
    Ok(apply_inbox_gap_repair(plan, repair_done, effective_sync_from))
}

/// Preference holding the ceiling of an inbox backfill window a sync has not
/// finished.
fn inbox_backfill_ceiling_key(account_id: &str) -> String {
    format!("inbox_backfill_ceiling:{account_id}")
}

/// Keep an unfinished backfill window at its original ceiling.
///
/// The planned ceiling is the oldest stored inbox message, which only tracks a
/// walk that goes down the dates. IMAP walks down the UIDs, and a message
/// imported late has a high UID and an old date: stored first, it would drop
/// the next run's ceiling to its date and strand everything in between. The
/// ceiling is recorded before downloading and dropped once a run lists the
/// window to its end; already-stored ids are skipped on the way.
pub(super) fn backfill_under_ceiling(plan: SyncPlan, ceiling: Option<i64>, floor: Option<i64>) -> SyncPlan {
    match (ceiling, floor) {
        (Some(ceiling), Some(floor)) if floor < ceiling => SyncPlan {
            backfill_after_timestamp: Some(floor),
            backfill_before_timestamp: Some(ceiling),
            ..plan
        },
        _ => plan,
    }
}

/// Preference holding the floor of an inbox incremental window that a sync
/// could not finish (more new mail than `MAX_INCREMENTAL_EMAILS_PER_SYNC`).
fn inbox_incremental_resume_key(account_id: &str) -> String {
    format!("inbox_incremental_resume:{account_id}")
}

/// Floor of the capped incremental pass, given the resume floor a truncated
/// window left behind.
///
/// The listing is newest-first and capped, while the planned floor is the
/// newest stored inbox message — so on its own, the older part of a burst
/// larger than the cap sat below the next floor and was never fetched. The
/// resume floor holds the window open until a pass lists it to the end; the
/// account's own floor still wins, so a narrowed sync range is honoured.
pub(super) fn incremental_after_with_resume(
    planned: Option<i64>,
    resume: Option<i64>,
    floor: Option<i64>,
) -> Option<i64> {
    let planned = planned?;
    Some(match resume {
        Some(resume) => planned.min(floor.map_or(resume, |floor| resume.max(floor))),
        None => planned,
    })
}

/// Preference recording that the account's inbox was listed in full once and
/// every message missing locally was downloaded (see [`apply_inbox_gap_repair`]).
fn inbox_gap_repair_key(account_id: &str) -> String {
    format!("inbox_gap_repair_v1:{account_id}")
}

/// Make the next sync list the account's whole inbox again (see
/// [`apply_inbox_gap_repair`]).
///
/// Called when the user selects another Gmail category: the incremental pass
/// only lists mail newer than the newest stored message, so the new category's
/// existing mail sits below that floor and would never be fetched otherwise.
/// Deleting the marker is safe while a sync runs: a run that started with the
/// repair recorded never writes it back.
pub fn reopen_inbox_gap_repair(db: &Database, account_id: &str) -> Result<()> {
    db.delete_preference(&inbox_gap_repair_key(account_id))
}

/// One-time repair of inbox holes left by versions without the resume floor.
///
/// Before `incremental_after_with_resume`, a catch-up with more new mail than
/// `MAX_INCREMENTAL_EMAILS_PER_SYNC` kept the newest messages and moved the
/// watermark past the rest, leaving a hole between the stored rows that no
/// pass revisits: backfill only reaches below the oldest row, incremental only
/// above the newest. Until the repair is recorded, the backfill window is
/// widened to the whole inbox (floor → now). That pass is uncapped and sliced,
/// already-stored ids are skipped, and its mail is treated as history, so it
/// raises no new-mail notifications.
pub(super) fn apply_inbox_gap_repair(plan: SyncPlan, repair_done: bool, floor: Option<i64>) -> SyncPlan {
    match floor {
        Some(floor) if !repair_done => SyncPlan {
            backfill_after_timestamp: Some(floor),
            backfill_before_timestamp: None,
            ..plan
        },
        _ => plan,
    }
}

/// Whether the plan's backfill, listed to its end, saw every inbox message the
/// account's range covers — true for a first sync and for the gap repair.
pub(super) fn lists_whole_inbox(plan: &SyncPlan, floor: Option<i64>) -> bool {
    floor.is_some() && plan.backfill_after_timestamp == floor && plan.backfill_before_timestamp.is_none()
}

/// The account's history floor with the provider default applied: every
/// provider we ship treats "no explicit choice" as "all mail", i.e. epoch.
fn effective_sync_from(account: &Account) -> Option<i64> {
    account.sync_from_timestamp.or(match account.provider.as_str() {
        "imap" | "outlook" | "gmail" => Some(0),
        _ => None,
    })
}

/// Pure decision: given the user's chosen `sync_from_timestamp` and the
/// timestamps already present locally, decide which passes to run.
///
/// The key invariant we enforce here is: **on the very first sync of an
/// account, the per-sync 500-email cap on the incremental loop must NOT
/// truncate the user's chosen history range**. The old logic ran ONLY the
/// capped incremental loop on first sync (because the backfill condition
/// required an existing `oldest_timestamp` that doesn't exist yet), so a
/// user who picked "sync since 2004" got back the most recent 500 emails
/// and nothing else. The fix promotes first sync to the uncapped backfill
/// loop whenever the user gave us a `sync_from` to honor, and skips
/// incremental on that first pass so we don't double-fetch the same window.
///
/// `effective_sync_from` is the caller's already-resolved
/// `account.sync_from_timestamp.or(provider_default_zero)`. We treat both
/// the explicit user choice and the provider default the same way: any
/// value asks us to make sure that range is covered in full on first sync.
pub(super) fn plan_sync_passes(
    effective_sync_from: Option<i64>,
    latest_timestamp: Option<i64>,
    oldest_timestamp: Option<i64>,
    backfill_swept_from: Option<i64>,
) -> SyncPlan {
    let backfill_after_timestamp = match (effective_sync_from, oldest_timestamp) {
        // History gap: user wants emails older than what's locally stored.
        // The backfill loop pulls them between sync_from (inclusive) and the
        // current oldest (exclusive).
        (Some(sync_from), Some(oldest)) if sync_from < oldest => Some(sync_from),
        // First sync ever, with a sync_from set: pull everything from
        // sync_from to "now" (no upper bound). This is the case that was
        // silently capped at 500 by the old code.
        (Some(sync_from), None) => Some(sync_from),
        _ => None,
    }
    // A completed sweep from `swept` upward found nothing older, so don't
    // re-query that range every sync. Only re-open the window if the user has
    // since asked for history older than what we already swept.
    .filter(|sync_from| backfill_swept_from.is_none_or(|swept| *sync_from < swept));
    let backfill_before_timestamp = oldest_timestamp;
    // Skip incremental on the very first sync — the backfill above already
    // covers the full range without the per-sync cap. Once at least one
    // email has landed (latest_timestamp.is_some()), incremental resumes
    // its normal job of pulling "what's new since last sync".
    let run_incremental = latest_timestamp.is_some();
    // Both anchors are floors and the stricter one wins. Taking the watermark
    // alone (as this used to) ignores a *narrowed* sync range: an account whose
    // stored mail predates the new floor re-lists its whole history on every
    // sync, so lowering "All mail" to "last 7 days" looked like a no-op even
    // after an app restart (issue #50).
    let incremental_after_timestamp = if run_incremental {
        match (latest_timestamp, effective_sync_from) {
            (Some(latest), Some(floor)) => Some(latest.max(floor)),
            (latest, None) => latest,
            (None, floor) => floor,
        }
    } else {
        None
    };
    SyncPlan {
        backfill_after_timestamp,
        backfill_before_timestamp,
        run_incremental,
        incremental_after_timestamp,
    }
}

#[cfg(test)]
mod extra_mailbox_window_tests {
    use super::*;
    use crate::sync::provider::{EmailCategory, FakeEmailProvider};

    fn account_synced_from(sync_from: Option<i64>) -> Account {
        Account {
            id: "acc-1".to_string(),
            provider: "gmail".to_string(),
            email: "me@example.com".to_string(),
            name: "Me".to_string(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: sync_from,
            color: crate::models::AccountColor::Blue,
        }
    }

    fn seed_account_row(db: &Database, account: &Account) {
        db.connection()
            .execute(
                "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, ?2, ?3, ?3, 0, 0, 1)",
                rusqlite::params![account.id, account.provider, account.email],
            )
            .expect("seed account");
    }

    fn sent_email(id: &str, timestamp: i64) -> Email {
        Email {
            id: id.to_string(),
            account_id: "acc-1".to_string(),
            thread_id: format!("t-{id}"),
            message_id: None,
            references: None,
            subject: format!("subject {id}"),
            sender: "Me".to_string(),
            sender_email: "me@example.com".to_string(),
            recipients: vec!["dest@example.com".to_string()],
            cc: Vec::new(),
            body: "body".to_string(),
            snippet: "snip".to_string(),
            timestamp,
            is_read: true,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: "sent".to_string(),
            is_sent: true,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    fn stored_ids(db: &Database) -> Vec<String> {
        let conn = db.reader();
        let mut stmt = conn
            .prepare("SELECT id FROM emails ORDER BY timestamp ASC")
            .expect("prepare");
        let ids = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<std::result::Result<Vec<_>, _>>()
            .expect("collect");
        ids
    }

    const FLOOR: i64 = 1_000_000;

    #[test]
    fn listing_floor_is_the_later_of_sync_from_and_watermark() {
        // No watermark yet (first run of a mailbox): the account's configured
        // sync date is still a hard floor.
        assert_eq!(extra_mailbox_after_timestamp(Some(FLOOR), None), Some(FLOOR));
        // A watermark ahead of the floor wins — don't re-fetch what we have.
        assert_eq!(
            extra_mailbox_after_timestamp(Some(FLOOR), Some(FLOOR + 500)),
            Some(FLOOR + 500)
        );
        // A stale watermark below the floor must not re-open the window.
        assert_eq!(
            extra_mailbox_after_timestamp(Some(FLOOR), Some(FLOOR - 500)),
            Some(FLOOR)
        );
        // "Sync everything" accounts keep their unbounded behaviour.
        assert_eq!(extra_mailbox_after_timestamp(None, None), None);
        assert_eq!(extra_mailbox_after_timestamp(None, Some(42)), Some(42));
    }

    /// A Sent burst larger than one listing: the pass lists newest-first capped
    /// at `MAX_EXTRA_MAILBOX_EMAILS`, and used to move its watermark to the
    /// newest message — so the older part of the burst was never fetched.
    #[tokio::test]
    async fn incremental_pass_completes_a_burst_larger_than_one_listing() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        // IMAP paces its batches the least, which keeps this 800-message test short.
        let mut account = account_synced_from(Some(FLOOR));
        account.provider = "imap".to_string();
        seed_account_row(&db, &account);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        for i in 1..=800 {
            provider.add_message(sent_email(&format!("s{i}"), FLOOR + i), EmailCategory::Primary, vec![]);
        }
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);

        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &provider, None).await;
        // Mail keeps arriving while the burst is being worked off.
        provider.add_message(sent_email("late", FLOOR + 900), EmailCategory::Primary, vec![]);
        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &provider, None).await;

        assert_eq!(
            stored_ids(&db).len(),
            801,
            "every message of the burst, and the late one"
        );
    }

    /// Drafts another client saved in an IMAP Drafts folder reach Drafts on the
    /// sync, as Gmail's and Outlook's do (issue #276).
    #[tokio::test]
    async fn the_sync_pulls_the_drafts_folder_of_an_imap_account() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let mut account = account_synced_from(Some(FLOOR));
        account.provider = "imap".to_string();
        seed_account_row(&db, &account);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_provider_draft(crate::models::ProviderDraft {
            provider_draft_id: "<d1@example.test>".to_string(),
            to_addresses: vec!["dest@example.test".to_string()],
            cc_addresses: Vec::new(),
            bcc_addresses: Vec::new(),
            subject: "Started on the phone".to_string(),
            body: "text".to_string(),
            body_html: None,
            updated_at: Some(FLOOR),
            provider_message_id: Some("7:3".to_string()),
            in_reply_to: None,
            attachments: Vec::new(),
        });

        pull_drafts_if_supported(&db, &account, &provider).await;

        let drafts = db.list_drafts(&account.id).expect("list");
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].provider_draft_id.as_deref(), Some("<d1@example.test>"));
    }

    /// A message whose download failed must be fetched again by a later pass;
    /// the watermark used to move past it, so it was never listed again.
    #[tokio::test]
    async fn incremental_pass_retries_a_failed_download_on_the_next_sync() {
        for target in [
            SyncTarget::Canonical(ExtraMailbox::Sent),
            SyncTarget::CustomFolder {
                server_path: "Projects".to_string(),
            },
        ] {
            let db = Arc::new(Database::new_for_testing().expect("db"));
            let account = account_synced_from(Some(FLOOR));
            seed_account_row(&db, &account);
            let messages = |provider: &FakeEmailProvider| {
                for (id, ts) in [("m1", FLOOR + 10), ("m2", FLOOR + 20), ("m3", FLOOR + 30)] {
                    let mut email = sent_email(id, ts);
                    email.mailbox = target.mailbox_value();
                    provider.add_message(email, EmailCategory::Primary, vec![]);
                }
            };

            let flaky = FakeEmailProvider::new("me@example.com", "Me");
            messages(&flaky);
            flaky.fail_message("m2");
            sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &flaky, None).await;
            assert_eq!(stored_ids(&db), vec!["m1".to_string(), "m3".to_string()]);

            let healthy = FakeEmailProvider::new("me@example.com", "Me");
            messages(&healthy);
            sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &healthy, None).await;
            assert_eq!(
                stored_ids(&db),
                vec!["m1".to_string(), "m2".to_string(), "m3".to_string()],
                "{target:?}: the failed message must be retried"
            );
        }
    }

    /// A backfill page whose downloads all failed cannot move the cursor, and
    /// used to latch the mailbox as fully swept — hiding its history for good.
    #[tokio::test]
    async fn backfill_does_not_latch_done_when_every_download_failed() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);

        let flaky = FakeEmailProvider::new("me@example.com", "Me");
        flaky.add_message(sent_email("b1", FLOOR + 10), EmailCategory::Primary, vec![]);
        flaky.fail_message("b1");
        let mut budget = MAX_BACKFILL_PAGES_PER_SYNC;
        sync_extra_mailbox_backfill(&db, &account, &account.id, &target, &flaky, &mut budget, None).await;
        assert!(stored_ids(&db).is_empty());

        let healthy = FakeEmailProvider::new("me@example.com", "Me");
        healthy.add_message(sent_email("b1", FLOOR + 10), EmailCategory::Primary, vec![]);
        let mut budget = MAX_BACKFILL_PAGES_PER_SYNC;
        sync_extra_mailbox_backfill(&db, &account, &account.id, &target, &healthy, &mut budget, None).await;
        assert_eq!(
            stored_ids(&db),
            vec!["b1".to_string()],
            "the backfill must retry the page"
        );
    }

    /// A page where only some downloads failed still moved the cursor below
    /// them, so the next run never listed the failed message again.
    #[tokio::test]
    async fn backfill_lists_a_page_again_when_one_of_its_downloads_failed() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        let messages = |provider: &FakeEmailProvider| {
            provider.add_message(sent_email("older", FLOOR + 10), EmailCategory::Primary, vec![]);
            provider.add_message(sent_email("newer", FLOOR + 20), EmailCategory::Primary, vec![]);
        };

        let flaky = FakeEmailProvider::new("me@example.com", "Me");
        messages(&flaky);
        flaky.fail_message("newer");
        let mut budget = MAX_BACKFILL_PAGES_PER_SYNC;
        sync_extra_mailbox_backfill(&db, &account, &account.id, &target, &flaky, &mut budget, None).await;
        assert_eq!(stored_ids(&db), vec!["older".to_string()]);

        let healthy = FakeEmailProvider::new("me@example.com", "Me");
        messages(&healthy);
        let mut budget = MAX_BACKFILL_PAGES_PER_SYNC;
        sync_extra_mailbox_backfill(&db, &account, &account.id, &target, &healthy, &mut budget, None).await;
        assert_eq!(
            stored_ids(&db),
            vec!["older".to_string(), "newer".to_string()],
            "the failed message must be retried"
        );
    }

    /// One message that can never be downloaded must not hold the history
    /// below it back for good.
    #[tokio::test]
    async fn backfill_moves_past_a_download_that_keeps_failing() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        let cursor = FLOOR + 100;
        db.set_preference(
            &extra_mailbox_backfill_cursor_key(&account.id, &target),
            &cursor.to_string(),
        )
        .unwrap();
        let now = crate::services::clock::now_secs();
        let held_since = now - FAILED_FOLDER_DOWNLOAD_HOLD_SECS;
        db.set_preference(
            &extra_mailbox_failure_hold_key(&account.id, &target),
            &format!("{cursor}:{held_since}"),
        )
        .unwrap();

        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(sent_email("oldest", FLOOR + 10), EmailCategory::Primary, vec![]);
        provider.add_message(sent_email("older", FLOOR + 20), EmailCategory::Primary, vec![]);
        provider.add_message(sent_email("poison", FLOOR + 30), EmailCategory::Primary, vec![]);
        provider.fail_message("poison");
        let mut budget = 1;
        sync_extra_mailbox_backfill(&db, &account, &account.id, &target, &provider, &mut budget, None).await;

        assert_eq!(
            db.get_preference(&extra_mailbox_backfill_cursor_key(&account.id, &target))
                .unwrap(),
            Some((FLOOR + 10).to_string()),
            "the cursor moves on once the hold has run out"
        );
    }

    /// The window a truncated listing left behind was closed whatever became
    /// of its downloads, moving the watermark past the ones that failed.
    #[tokio::test]
    async fn catch_up_window_lists_again_when_one_of_its_downloads_failed() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let mut account = account_synced_from(Some(FLOOR));
        account.provider = "imap".to_string();
        seed_account_row(&db, &account);
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        let messages = |provider: &FakeEmailProvider| {
            for i in 1..=(MAX_EXTRA_MAILBOX_EMAILS as i64 + 20) {
                provider.add_message(sent_email(&format!("s{i}"), FLOOR + i), EmailCategory::Primary, vec![]);
            }
        };

        let flaky = FakeEmailProvider::new("me@example.com", "Me");
        messages(&flaky);
        flaky.fail_message("s5");
        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &flaky, None).await;
        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &flaky, None).await;
        assert!(!stored_ids(&db).contains(&"s5".to_string()));

        let healthy = FakeEmailProvider::new("me@example.com", "Me");
        messages(&healthy);
        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &healthy, None).await;
        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &healthy, None).await;
        assert!(
            stored_ids(&db).contains(&"s5".to_string()),
            "the failed message must be retried"
        );
    }

    /// The same for a listing that came back full and has a failed download
    /// of its own: the gap below it used to be all that was left to list.
    #[tokio::test]
    async fn a_full_listing_is_repeated_when_one_of_its_downloads_failed() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let mut account = account_synced_from(Some(FLOOR));
        account.provider = "imap".to_string();
        seed_account_row(&db, &account);
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        let burst = MAX_EXTRA_MAILBOX_EMAILS as i64 + 20;
        let messages = |provider: &FakeEmailProvider| {
            for i in 1..=burst {
                provider.add_message(sent_email(&format!("s{i}"), FLOOR + i), EmailCategory::Primary, vec![]);
            }
        };

        let flaky = FakeEmailProvider::new("me@example.com", "Me");
        messages(&flaky);
        flaky.fail_message("s100");
        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &flaky, None).await;

        let healthy = FakeEmailProvider::new("me@example.com", "Me");
        messages(&healthy);
        for _ in 0..3 {
            sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &healthy, None).await;
        }
        assert_eq!(
            stored_ids(&db).len(),
            burst as usize,
            "the failed message must be retried"
        );
    }

    /// The manual full resync used to run beside a scheduler sync of the same
    /// account: two passes writing the same watermarks and downloading the
    /// same messages at once. It has to queue behind the account's sync lock.
    #[tokio::test]
    async fn full_resync_waits_for_the_running_sync_of_the_account() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(sent_email("s1", FLOOR + 10), EmailCategory::Primary, vec![]);

        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let sync_locks = Arc::new(Mutex::new(HashMap::from([(account.id.clone(), lock.clone())])));
        let running_sync = lock.try_lock().expect("uncontended");

        let resync = resync_mailbox_full(&db, &account, ExtraMailbox::Sent, &provider, None, sync_locks);
        tokio::pin!(resync);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut resync)
                .await
                .is_err(),
            "the resync must wait while a sync of the account holds the lock"
        );
        assert!(stored_ids(&db).is_empty(), "nothing may be written while waiting");

        drop(running_sync);
        assert_eq!(resync.await.expect("resync"), 1);
    }

    #[tokio::test]
    async fn incremental_pass_does_not_ingest_below_the_sync_floor() {
        // Regression: on a fresh DB the Sent/Spam/Trash passes had no
        // watermark, so they fetched the newest 500 messages with no lower
        // bound — a 7-day account ended up with a year of sent mail.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);

        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(sent_email("old", FLOOR - 86_400), EmailCategory::Primary, vec![]);
        provider.add_message(sent_email("new", FLOOR + 86_400), EmailCategory::Primary, vec![]);

        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &provider, None).await;

        assert_eq!(
            stored_ids(&db),
            vec!["new".to_string()],
            "sent mail older than the account's sync date must not be ingested"
        );
    }

    #[tokio::test]
    async fn backfill_pass_does_not_ingest_below_the_sync_floor() {
        // The backfill loop checked the floor only to decide whether to fetch
        // another page; each page itself was fetched unbounded, so its
        // contents reached below the floor and were ingested anyway.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);

        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(sent_email("ancient", FLOOR - 400_000), EmailCategory::Primary, vec![]);
        provider.add_message(sent_email("old", FLOOR - 1), EmailCategory::Primary, vec![]);
        provider.add_message(sent_email("recent", FLOOR + 10), EmailCategory::Primary, vec![]);

        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        let mut budget = MAX_BACKFILL_PAGES_PER_SYNC;
        sync_extra_mailbox_backfill(&db, &account, &account.id, &target, &provider, &mut budget, None).await;

        assert_eq!(
            stored_ids(&db),
            vec!["recent".to_string()],
            "backfill must stop at the account's sync date, not walk the whole mailbox"
        );
    }

    #[test]
    fn a_cursor_that_is_not_a_date_is_recognised_as_corrupt() {
        // The cursor is a "walked back to here" timestamp. Zero or negative is
        // not a position in a mailbox's history — it is the trace of an undated
        // message having driven the walk to the epoch.
        assert!(backfill_cursor_is_corrupt(Some("0")));
        assert!(backfill_cursor_is_corrupt(Some("-1")));
        // A real position, an absent cursor, and an unparseable one are all
        // handled by the existing "start from now()" fallback.
        assert!(!backfill_cursor_is_corrupt(Some("1788300000")));
        assert!(!backfill_cursor_is_corrupt(None));
        assert!(!backfill_cursor_is_corrupt(Some("not-a-number")));
    }

    #[tokio::test]
    async fn a_mailbox_latched_by_a_corrupt_cursor_reopens_itself() {
        // Repair path for installs that already hit this: an undated message
        // moved the cursor to the epoch, the next pass read that as "older than
        // the account floor" and marked the mailbox swept, and the done marker
        // then survived every later sync. Nothing older was ever fetched again.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        db.set_preference(&extra_mailbox_backfill_key(&account.id, &target), "1")
            .unwrap();
        db.set_preference(&extra_mailbox_backfill_cursor_key(&account.id, &target), "0")
            .unwrap();

        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(sent_email("older", FLOOR + 10), EmailCategory::Primary, vec![]);

        let mut budget = MAX_BACKFILL_PAGES_PER_SYNC;
        sync_extra_mailbox_backfill(&db, &account, &account.id, &target, &provider, &mut budget, None).await;

        assert_eq!(
            stored_ids(&db),
            vec!["older".to_string()],
            "the reopened backfill must fetch what the latch was hiding"
        );
        assert_ne!(
            db.get_preference(&extra_mailbox_backfill_cursor_key(&account.id, &target))
                .unwrap()
                .as_deref(),
            Some("0"),
            "the corrupt cursor must not survive the repair"
        );
    }

    #[test]
    fn a_queued_reset_reopens_the_backfill_and_is_consumed() {
        // Applied by the sync run, under the account lock, so the run being
        // retired can no longer write its stale markers back (issue #50).
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(None);
        seed_account_row(&db, &account);
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        db.set_preference(&extra_mailbox_backfill_key(&account.id, &target), "1")
            .unwrap();
        db.set_preference(&extra_mailbox_backfill_cursor_key(&account.id, &target), "1700000000")
            .unwrap();
        db.set_preference(&extra_mailbox_forward_key(&account.id, &target), "1800000000")
            .unwrap();

        request_extra_mailbox_backfill_reset(&db, &account.id).expect("queue the reset");
        apply_pending_extra_mailbox_backfill_reset(&db, &account.id);

        assert_eq!(
            db.get_preference(&extra_mailbox_backfill_key(&account.id, &target))
                .unwrap(),
            None,
            "the done marker must be dropped so the backfill walks further back"
        );
        assert_eq!(
            db.get_preference(&extra_mailbox_backfill_cursor_key(&account.id, &target))
                .unwrap(),
            None,
            "the cursor is relative to the old floor and goes with it"
        );
        assert_eq!(
            db.get_preference(&extra_mailbox_forward_key(&account.id, &target))
                .unwrap(),
            Some("1800000000".to_string()),
            "the forward watermark tracks the newest message and stays valid"
        );
        assert_eq!(
            db.get_preference(&extra_mailbox_backfill_reset_key(&account.id))
                .unwrap(),
            None,
            "the request is consumed, so later syncs do not keep reopening"
        );
    }

    #[test]
    fn a_sync_with_no_queued_reset_leaves_the_markers_alone() {
        // Every sync calls the apply step, so a no-op has to stay a no-op —
        // otherwise each pass would re-walk mailboxes that are genuinely done.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        db.set_preference(&extra_mailbox_backfill_key(&account.id, &target), "1")
            .unwrap();

        apply_pending_extra_mailbox_backfill_reset(&db, &account.id);

        assert_eq!(
            db.get_preference(&extra_mailbox_backfill_key(&account.id, &target))
                .unwrap(),
            Some("1".to_string())
        );
    }

    #[tokio::test]
    async fn sent_pass_flags_messages_already_stored_from_the_inbox_pass() {
        // Repair path for existing installs: the main inbox pass ingests Gmail's
        // `in:sent` results first, and a message the user sent to themselves
        // carries INBOX+SENT so it lands as mailbox='inbox'. The Sent pass then
        // saw a known id and skipped it, leaving is_sent unset forever — which
        // is exactly how alias-sent mail stayed invisible in the Sent view.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(Some(FLOOR));
        seed_account_row(&db, &account);

        // Already stored by the inbox pass: filed under inbox, flag unset.
        let mut already_stored = sent_email("self-alias", FLOOR + 500);
        already_stored.mailbox = "inbox".to_string();
        already_stored.sender_email = "me@alias.example".to_string();
        already_stored.is_sent = false;
        db.insert_email(&already_stored).expect("seed existing row");
        assert!(
            !db.get_email_by_id("self-alias").expect("get").expect("row").is_sent,
            "precondition: the stored row is not flagged"
        );

        // The provider lists that same message under Sent.
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(sent_email("self-alias", FLOOR + 500), EmailCategory::Primary, vec![]);

        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        sync_extra_mailbox_incremental(&db, &account, &account.id, &target, &provider, None).await;

        let repaired = db.get_email_by_id("self-alias").expect("get").expect("row");
        assert!(repaired.is_sent, "the Sent pass must correct the flag in place");
        assert_eq!(repaired.mailbox, "inbox", "and leave the inbox placement alone");
    }

    #[tokio::test]
    async fn sync_everything_accounts_still_backfill_the_whole_mailbox() {
        // Guard the other direction: an account with no configured floor
        // (or "all mail") must keep pulling its full history.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = account_synced_from(None);
        seed_account_row(&db, &account);

        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(sent_email("ancient", 10_000), EmailCategory::Primary, vec![]);
        provider.add_message(sent_email("recent", 2_000_000), EmailCategory::Primary, vec![]);

        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        let mut budget = MAX_BACKFILL_PAGES_PER_SYNC;
        sync_extra_mailbox_backfill(&db, &account, &account.id, &target, &provider, &mut budget, None).await;

        assert_eq!(
            stored_ids(&db),
            vec!["ancient".to_string(), "recent".to_string()],
            "an account with no sync floor keeps its full-history backfill"
        );
    }
}

#[cfg(test)]
mod sync_target_tests {
    use super::*;

    #[test]
    fn canonical_targets_keep_historic_watermark_keys() {
        // Existing installs must resume from their persisted watermarks — the
        // key format for Sent/Spam/Trash is frozen.
        let target = SyncTarget::Canonical(ExtraMailbox::Sent);
        assert_eq!(
            extra_mailbox_forward_key("acc-1", &target),
            "extra_mailbox_sync:acc-1:sent"
        );
        assert_eq!(
            extra_mailbox_backfill_key("acc-1", &target),
            "extra_mailbox_backfill:acc-1:sent"
        );
        assert_eq!(
            extra_mailbox_backfill_cursor_key("acc-1", &target),
            "extra_mailbox_backfill_cursor:acc-1:sent"
        );
    }

    #[test]
    fn custom_folder_targets_scope_keys_by_server_path() {
        let target = SyncTarget::CustomFolder {
            server_path: "INBOX.Patienten".to_string(),
        };
        assert_eq!(target.mailbox_value(), "folder:INBOX.Patienten");
        assert_eq!(
            extra_mailbox_forward_key("acc-1", &target),
            "extra_mailbox_sync:acc-1:folder:INBOX.Patienten"
        );
        assert_eq!(
            extra_mailbox_backfill_cursor_key("acc-1", &target),
            "extra_mailbox_backfill_cursor:acc-1:folder:INBOX.Patienten"
        );
    }

    #[test]
    fn folder_upserts_cover_roles_and_custom_with_decoded_display_names() {
        let entries = vec![
            ListedFolder {
                raw_name: "Gesendete Objekte".to_string(),
                delimiter: Some(".".to_string()),
                attributes: vec![],
            },
            ListedFolder {
                raw_name: "Vertr&AOQ-ge".to_string(),
                delimiter: Some(".".to_string()),
                attributes: vec![],
            },
        ];
        let plan = plan_folders(&entries);
        let upserts = folder_upserts_from_plan(&entries, &plan);

        let sent = upserts
            .iter()
            .find(|u| u.server_path == "Gesendete Objekte")
            .expect("sent row");
        assert_eq!(sent.role.as_str(), "sent");
        assert_eq!(sent.delimiter.as_deref(), Some("."));

        let custom = upserts
            .iter()
            .find(|u| u.server_path == "Vertr&AOQ-ge")
            .expect("custom row");
        assert_eq!(custom.role.as_str(), "custom");
        assert_eq!(custom.display_name, "Verträge", "display name is UTF-7 decoded");
    }
}

#[cfg(test)]
mod plan_sync_passes_tests {
    use super::*;

    #[test]
    fn first_sync_with_explicit_sync_from_uses_uncapped_backfill_and_skips_incremental() {
        // Reproduces the production bug: user picked "Sync since 2004" on a
        // brand-new Outlook account. Old code ran the 500-capped incremental
        // pass and stopped, leaving thousands of older messages unsynced.
        let plan = plan_sync_passes(Some(1_088_640_000), None, None, None);
        assert_eq!(
            plan,
            SyncPlan {
                backfill_after_timestamp: Some(1_088_640_000),
                backfill_before_timestamp: None,
                run_incremental: false,
                incremental_after_timestamp: None,
            }
        );
    }

    /// A truncated incremental window leaves a resume floor behind; the next
    /// sync lists from the lower of it and the inbox watermark, never below
    /// the account's own floor.
    #[test]
    fn incremental_floor_resumes_a_truncated_window() {
        let cases = [
            // (planned floor, resume floor, account floor) → effective floor
            (Some(5_000), None, Some(0), Some(5_000)),
            (Some(5_000), Some(3_000), Some(0), Some(3_000)),
            (Some(5_000), Some(3_000), Some(4_000), Some(4_000)),
            (Some(5_000), Some(6_000), Some(0), Some(5_000)),
            (None, Some(3_000), Some(0), None),
        ];
        for (planned, resume, floor, expected) in cases {
            assert_eq!(
                incremental_after_with_resume(planned, resume, floor),
                expected,
                "planned={planned:?} resume={resume:?} floor={floor:?}"
            );
        }
    }

    #[test]
    fn first_sync_without_any_sync_from_runs_neither_pass() {
        // No user date AND no provider default → nothing to anchor on; do
        // nothing rather than backfill from epoch. Currently no provider in
        // the catalog hits this branch (gmail/outlook/imap all pass Some(0)),
        // but the case is reachable for future providers.
        let plan = plan_sync_passes(None, None, None, None);
        assert_eq!(plan.backfill_after_timestamp, None);
        assert!(!plan.run_incremental);
    }

    #[test]
    fn subsequent_sync_with_no_history_gap_runs_incremental_only() {
        // Account has been synced before AND sync_from is newer than the
        // oldest local email — i.e. nothing older to backfill.
        let plan = plan_sync_passes(Some(3_000), Some(5_000), Some(2_500), None);
        assert_eq!(plan.backfill_after_timestamp, None);
        assert_eq!(plan.backfill_before_timestamp, Some(2_500));
        assert!(plan.run_incremental);
    }

    #[test]
    fn subsequent_sync_with_history_gap_runs_backfill_and_incremental() {
        // Classic "user lowered the sync_from date after the initial sync"
        // scenario: local oldest is 2024, but they now want emails since
        // 2004. Backfill fills the gap; incremental keeps up with what's new.
        let plan = plan_sync_passes(Some(1_088_640_000), Some(1_716_000_000), Some(1_700_000_000), None);
        assert_eq!(plan.backfill_after_timestamp, Some(1_088_640_000));
        assert_eq!(plan.backfill_before_timestamp, Some(1_700_000_000));
        assert!(plan.run_incremental);
    }

    #[test]
    fn subsequent_sync_with_sync_from_equal_to_oldest_skips_backfill() {
        // Boundary: sync_from == oldest_timestamp. Nothing older exists by
        // definition, so skip the backfill loop.
        let plan = plan_sync_passes(Some(1_000), Some(2_000), Some(1_000), None);
        assert_eq!(plan.backfill_after_timestamp, None);
        assert!(plan.run_incremental);
    }

    #[test]
    fn subsequent_sync_without_sync_from_runs_incremental_only() {
        // sync_from never set (None) and account has history → just keep
        // pulling new mail; no backfill intent to honor.
        let plan = plan_sync_passes(None, Some(2_000), Some(1_000), None);
        assert_eq!(plan.backfill_after_timestamp, None);
        assert!(plan.run_incremental);
    }

    #[test]
    fn incremental_floor_never_falls_below_the_chosen_sync_range() {
        // Regression for #50: the user narrowed an IMAP account from "All mail"
        // to "last 7 days" after the initial sync had already stored mail from
        // 2018. The incremental pass anchored on the inbox watermark alone, so
        // every subsequent sync re-listed the whole mailbox from 2018 — the
        // range change looked like it had been ignored, even across a restart.
        let sync_from = 1_756_000_000; // "7 days ago"
        let plan = plan_sync_passes(Some(sync_from), Some(1_500_000_000), Some(1_500_000_000), None);
        assert!(plan.run_incremental);
        assert_eq!(
            plan.incremental_after_timestamp,
            Some(sync_from),
            "incremental must start at the user's floor, not at the older watermark"
        );
    }

    #[test]
    fn incremental_floor_stays_on_the_watermark_when_it_is_newer_than_the_range() {
        // The common case: local mail is newer than the floor, so the watermark
        // is the tighter (and correct) anchor — a floor-only anchor would
        // re-list everything already stored on every sync.
        let plan = plan_sync_passes(Some(1_000), Some(5_000), Some(2_000), None);
        assert_eq!(plan.incremental_after_timestamp, Some(5_000));
    }

    #[test]
    fn skipped_incremental_pass_has_no_anchor() {
        let plan = plan_sync_passes(Some(1_000), None, None, None);
        assert!(!plan.run_incremental);
        assert_eq!(plan.incremental_after_timestamp, None);
    }

    #[test]
    fn a_completed_sweep_stops_the_backfill_from_re_running_every_sync() {
        // The watermark's whole job: once we've swept from the floor upward and
        // found nothing older, don't re-query that exhausted range forever.
        let plan = plan_sync_passes(Some(0), Some(5_000), Some(2_000), Some(0));
        assert_eq!(
            plan.backfill_after_timestamp, None,
            "a range already swept from 0 must not be re-opened"
        );
    }

    #[test]
    fn lowering_the_floor_below_a_completed_sweep_re_opens_the_backfill() {
        // The user swept from 2_000 previously, then asked for older history.
        // The watermark must not lock them out of the newly requested range.
        let plan = plan_sync_passes(Some(1_000), Some(5_000), Some(3_000), Some(2_000));
        assert_eq!(
            plan.backfill_after_timestamp,
            Some(1_000),
            "history older than the swept mark must still be reachable"
        );
    }

    #[test]
    fn first_sync_skips_incremental_so_it_cannot_truncate_the_backfill_range() {
        // The behaviour the production bug really hinged on: even with the
        // 500-cap loop wired in elsewhere, this planner must not authorize
        // it on first sync. If this test fails, the cap will silently
        // truncate long-history backfills again.
        let plan = plan_sync_passes(Some(1_088_640_000), None, None, None);
        assert!(
            !plan.run_incremental,
            "first sync must skip incremental; the 500-cap would truncate the backfill"
        );
    }

    /// Before the resume floor existed, a catch-up larger than the incremental
    /// cap left a hole in the middle of the stored inbox that no later sync
    /// revisits. The one-time repair lists the whole inbox through the uncapped
    /// backfill pass so the hole is filled.
    #[test]
    fn pending_gap_repair_lists_the_whole_inbox() {
        let plan = plan_sync_passes(Some(0), Some(5_000), Some(1_000), Some(0));
        assert_eq!(
            apply_inbox_gap_repair(plan, false, Some(0)),
            SyncPlan {
                backfill_after_timestamp: Some(0),
                backfill_before_timestamp: None,
                run_incremental: true,
                incremental_after_timestamp: Some(5_000),
            }
        );
    }

    #[test]
    fn completed_gap_repair_leaves_the_plan_alone() {
        let plan = plan_sync_passes(Some(0), Some(5_000), Some(1_000), Some(0));
        assert_eq!(apply_inbox_gap_repair(plan.clone(), true, Some(0)), plan);
    }

    #[test]
    fn gap_repair_lists_from_the_account_floor_not_from_epoch() {
        let plan = plan_sync_passes(Some(3_000), Some(5_000), Some(3_500), None);
        let repaired = apply_inbox_gap_repair(plan, false, Some(3_000));
        assert_eq!(repaired.backfill_after_timestamp, Some(3_000));
        assert_eq!(repaired.backfill_before_timestamp, None);
    }

    #[test]
    fn gap_repair_without_a_floor_does_nothing() {
        let plan = plan_sync_passes(None, Some(5_000), Some(1_000), None);
        assert_eq!(apply_inbox_gap_repair(plan.clone(), false, None), plan);
    }

    /// Only a backfill from the floor with no upper bound sees every inbox
    /// message; that is what a first sync and the repair both run, and what
    /// lets the repair be recorded as done.
    #[test]
    fn only_an_unbounded_backfill_from_the_floor_lists_the_whole_inbox() {
        let first_sync = plan_sync_passes(Some(0), None, None, None);
        assert!(lists_whole_inbox(&first_sync, Some(0)));

        let history_gap = plan_sync_passes(Some(0), Some(5_000), Some(1_000), None);
        assert!(
            !lists_whole_inbox(&history_gap, Some(0)),
            "bounded above by the oldest row"
        );

        let incremental_only = plan_sync_passes(Some(0), Some(5_000), Some(1_000), Some(0));
        assert!(!lists_whole_inbox(&incremental_only, Some(0)));

        let repaired = apply_inbox_gap_repair(incremental_only, false, Some(0));
        assert!(lists_whole_inbox(&repaired, Some(0)));

        assert!(!lists_whole_inbox(&first_sync, None), "no floor, nothing to anchor on");
    }
}

#[cfg(test)]
mod sync_anchor_tests {
    use super::*;

    fn gmail_account_all_mail() -> Account {
        Account {
            id: "acc-anchor".to_string(),
            provider: "gmail".to_string(),
            email: "contact@example.com".to_string(),
            name: "Contact".to_string(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            // "All mail" — the preference the sync watermark used to destroy.
            sync_from_timestamp: None,
            color: crate::models::AccountColor::Blue,
        }
    }

    fn seed_account_row(db: &Database, account: &Account) {
        db.connection()
            .execute(
                "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, ?2, ?3, ?3, 0, 0, 1)",
                rusqlite::params![account.id, account.provider, account.email],
            )
            .expect("seed account");
    }

    fn email_in(mailbox: &str, id: &str, timestamp: i64) -> Email {
        Email {
            id: id.to_string(),
            account_id: "acc-anchor".to_string(),
            thread_id: format!("t-{id}"),
            message_id: None,
            references: None,
            subject: format!("subject {id}"),
            sender: "Someone".to_string(),
            sender_email: "someone@example.com".to_string(),
            recipients: vec!["contact@example.com".to_string()],
            cc: Vec::new(),
            body: "body".to_string(),
            snippet: "snip".to_string(),
            timestamp,
            is_read: true,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: mailbox.to_string(),
            is_sent: mailbox == "sent",
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    #[test]
    fn a_sent_email_older_than_the_inbox_does_not_raise_the_backfill_floor() {
        // Production bug: the user replied from the app at T=1_000, and that
        // locally stored Sent copy became the account's oldest row. The backfill
        // floor was then pinned to it, permanently hiding inbound mail that had
        // arrived earlier the same day.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = gmail_account_all_mail();
        seed_account_row(&db, &account);

        db.insert_email(&email_in("sent", "my-reply", 1_000))
            .expect("seed sent");
        db.insert_email(&email_in("inbox", "received", 2_000))
            .expect("seed inbox");
        // The steady-state planner, not the one-time whole-inbox repair.
        db.set_preference(&inbox_gap_repair_key(&account.id), "1")
            .expect("mark repair done");

        let plan = resolve_sync_plan(&db, &account, &account.id).expect("plan");

        assert_eq!(
            plan.backfill_before_timestamp,
            Some(2_000),
            "the backfill ceiling must come from the inbox, not from a newer-than-inbox Sent row"
        );
        assert_eq!(
            plan.backfill_after_timestamp,
            Some(0),
            "an 'All mail' account must still backfill from the beginning"
        );
    }

    #[test]
    fn a_future_dated_inbox_row_cannot_push_the_incremental_cursor_past_now() {
        // The cursor is MAX(timestamp) of inbox rows. One stored message
        // stamped years ahead (a sender with a broken clock) used to make every
        // later sync ask the provider for mail newer than that future instant —
        // i.e. nothing — freezing the inbox.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = gmail_account_all_mail();
        seed_account_row(&db, &account);
        let now = chrono::Utc::now().timestamp();
        db.insert_email(&email_in("inbox", "from-the-future", now + 10 * 365 * 86_400))
            .expect("seed future row");

        let plan = resolve_sync_plan(&db, &account, &account.id).expect("plan");

        let after = plan.incremental_after_timestamp.expect("incremental runs");
        assert!(
            after <= chrono::Utc::now().timestamp(),
            "cursor {after} is in the future"
        );
    }

    #[test]
    fn recording_backfill_progress_leaves_the_user_sync_from_preference_alone() {
        // Sync used to write its watermark into `sync_from_timestamp`, which
        // silently converted "All mail" (NULL) into a hard floor the user never
        // chose. Progress and preference are now different columns.
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = gmail_account_all_mail();
        seed_account_row(&db, &account);

        db.set_account_backfill_swept_from(&account.id, Some(1_500))
            .expect("record progress");

        let stored = db.get_account(&account.id).expect("get").expect("account");
        assert_eq!(
            stored.sync_from_timestamp, None,
            "'All mail' must survive a backfill watermark write"
        );
        assert_eq!(
            db.get_account_backfill_swept_from(&account.id).expect("read watermark"),
            Some(1_500),
            "the watermark itself must round-trip"
        );
    }
}

#[cfg(test)]
mod backfill_watermark_persistence_tests {
    use super::*;
    use crate::sync::provider::{EmailCategory, FakeEmailProvider};

    /// End-to-end guard for the production bug: a full sync pass must record its
    /// backfill progress WITHOUT rewriting the user's "All mail" preference.
    #[tokio::test]
    async fn a_completed_backfill_records_progress_without_touching_sync_from() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let temp = tempfile::tempdir().expect("temp dir");

        let account = Account {
            id: "acc-wm".to_string(),
            provider: "gmail".to_string(),
            email: "contact@example.com".to_string(),
            name: "Contact".to_string(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: None, // "All mail"
            color: crate::models::AccountColor::Blue,
        };
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, ?2, ?3, ?3, 0, 0, 1)",
                rusqlite::params![account.id, account.provider, account.email],
            )
            .expect("seed account");

        // One inbox email already stored, so the backfill has a ceiling to work
        // against and the "nothing new found" branch is the one exercised.
        let existing = Email {
            id: "already-here".to_string(),
            account_id: account.id.clone(),
            thread_id: "t-1".to_string(),
            message_id: None,
            references: None,
            subject: "subject".to_string(),
            sender: "Someone".to_string(),
            sender_email: "someone@example.com".to_string(),
            recipients: vec!["contact@example.com".to_string()],
            cc: Vec::new(),
            body: "body".to_string(),
            snippet: "snip".to_string(),
            timestamp: 2_000,
            is_read: true,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: "inbox".to_string(),
            is_sent: false,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        };
        db.insert_email(&existing).expect("seed inbox email");

        let provider = FakeEmailProvider::new("contact@example.com", "Contact");
        provider.add_message(existing.clone(), EmailCategory::Primary, vec![]);

        sync_account_with_provider(
            &db,
            &account,
            temp.path(),
            None,
            crate::services::task_queue::TaskQueue::new(1, "test-sync"),
            Arc::new(Mutex::new(HashMap::new())),
            Box::new(provider),
        )
        .await
        .expect("sync");

        let stored = db.get_account(&account.id).expect("get").expect("account");
        assert_eq!(
            stored.sync_from_timestamp, None,
            "sync must not convert the user's 'All mail' into a hard floor"
        );
    }
}

#[cfg(test)]
mod inbox_gap_repair_tests {
    use super::*;
    use crate::sync::provider::{EmailCategory, FakeEmailProvider};

    fn gmail_account() -> Account {
        Account {
            id: "acc-gap".to_string(),
            provider: "gmail".to_string(),
            email: "me@example.com".to_string(),
            name: "Me".to_string(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: None,
            color: crate::models::AccountColor::Blue,
        }
    }

    fn inbox_email(id: &str, timestamp: i64) -> Email {
        Email {
            id: id.to_string(),
            account_id: "acc-gap".to_string(),
            thread_id: format!("t-{id}"),
            message_id: None,
            references: None,
            subject: format!("subject {id}"),
            sender: "Someone".to_string(),
            sender_email: "someone@example.com".to_string(),
            recipients: vec!["me@example.com".to_string()],
            cc: Vec::new(),
            body: "body".to_string(),
            snippet: "snip".to_string(),
            timestamp,
            is_read: true,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: "inbox".to_string(),
            is_sent: false,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    /// A stored inbox with a hole in the middle: the provider holds five
    /// messages, the local DB only the oldest and the newest — the shape a
    /// catch-up larger than the incremental cap left behind before the resume
    /// floor existed.
    fn db_and_provider_with_a_hole(account: &Account) -> (Arc<Database>, FakeEmailProvider) {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, ?2, ?3, ?3, 0, 0, 1)",
                rusqlite::params![account.id, account.provider, account.email],
            )
            .expect("seed account");
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        for (id, ts) in [
            ("m1", 1_000),
            ("m2", 2_000),
            ("m3", 3_000),
            ("m4", 4_000),
            ("m5", 5_000),
        ] {
            provider.add_message(inbox_email(id, ts), EmailCategory::Primary, vec![]);
        }
        db.insert_email(&inbox_email("m1", 1_000)).expect("seed m1");
        db.insert_email(&inbox_email("m5", 5_000)).expect("seed m5");
        (db, provider)
    }

    async fn run_sync(db: &Arc<Database>, account: &Account, provider: FakeEmailProvider) -> Result<()> {
        let temp = tempfile::tempdir().expect("temp dir");
        sync_account_with_provider(
            db,
            account,
            temp.path(),
            None,
            crate::services::task_queue::TaskQueue::new(1, "test-sync"),
            Arc::new(Mutex::new(HashMap::new())),
            Box::new(provider),
        )
        .await
    }

    fn stored(db: &Database, ids: &[&str]) -> std::collections::HashSet<String> {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        db.emails_exist_batch(&ids).expect("exists")
    }

    #[tokio::test]
    async fn a_hole_in_the_stored_inbox_is_filled_and_the_repair_recorded() {
        let account = gmail_account();
        let (db, provider) = db_and_provider_with_a_hole(&account);

        run_sync(&db, &account, provider).await.expect("sync");

        assert_eq!(stored(&db, &["m2", "m3", "m4"]).len(), 3, "the hole must be downloaded");
        assert!(
            db.get_preference(&inbox_gap_repair_key(&account.id))
                .expect("pref")
                .is_some(),
            "a completed repair is recorded so it never lists the whole inbox again"
        );
    }

    #[tokio::test]
    async fn a_repaired_account_is_not_listed_in_full_again() {
        let account = gmail_account();
        let (db, provider) = db_and_provider_with_a_hole(&account);
        db.set_preference(&inbox_gap_repair_key(&account.id), "1")
            .expect("mark done");

        run_sync(&db, &account, provider).await.expect("sync");

        assert!(
            stored(&db, &["m2", "m3", "m4"]).is_empty(),
            "with the repair recorded, only the incremental window is listed"
        );
    }

    #[tokio::test]
    async fn a_first_sync_counts_as_the_repair() {
        let account = gmail_account();
        let (db, provider) = db_and_provider_with_a_hole(&account);
        db.connection()
            .execute("DELETE FROM emails", [])
            .expect("start from an empty inbox");

        run_sync(&db, &account, provider).await.expect("sync");

        assert!(
            db.get_preference(&inbox_gap_repair_key(&account.id))
                .expect("pref")
                .is_some(),
            "a first sync already lists the whole inbox; a new account must not list it twice"
        );
    }

    #[tokio::test]
    async fn an_interrupted_repair_is_not_recorded() {
        let account = gmail_account();
        let (db, provider) = db_and_provider_with_a_hole(&account);
        provider.fail_message_listing(Some("listing dropped"));

        assert!(run_sync(&db, &account, provider).await.is_err());

        assert!(
            db.get_preference(&inbox_gap_repair_key(&account.id))
                .expect("pref")
                .is_none(),
            "a repair that did not list to the end must run again next sync"
        );
    }
}

#[cfg(test)]
mod gmail_label_filter_tests {
    use super::*;

    fn cats(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_account_with_inbox_tabs_disabled_still_matches_the_whole_inbox() {
        // Production bug: a Google Workspace account with Gmail's inbox tabs
        // turned off matches NOTHING for `category:primary`, so the sync's only
        // route to the inbox evaporated and the account synced sent mail only.
        // The query must reach the inbox without depending on categories.
        let filter = gmail_label_filter(&cats(&["primary", "updates"])).expect("filter");
        assert!(
            filter.contains("in:inbox"),
            "inbox mail must be reachable without category tabs, got: {filter}"
        );
    }

    #[test]
    fn deselected_categories_are_excluded_rather_than_selected_categories_required() {
        // Negative terms degrade correctly: they exclude on accounts that have
        // categories, and match nothing to exclude on accounts that don't.
        let filter = gmail_label_filter(&cats(&["primary", "updates"])).expect("filter");
        assert!(filter.contains("-category:social"), "got: {filter}");
        assert!(filter.contains("-category:promotions"), "got: {filter}");
        assert!(filter.contains("-category:forums"), "got: {filter}");
        assert!(
            !filter.contains("category:primary"),
            "a positive category term reintroduces the bug, got: {filter}"
        );
    }

    #[test]
    fn selecting_every_category_needs_no_exclusions() {
        let filter =
            gmail_label_filter(&cats(&["primary", "social", "promotions", "updates", "forums"])).expect("filter");
        assert!(!filter.contains("-category:"), "nothing to exclude, got: {filter}");
        assert!(filter.contains("in:inbox"), "got: {filter}");
    }

    #[test]
    fn sent_mail_is_always_listed_alongside_the_inbox() {
        let filter = gmail_label_filter(&cats(&["primary"])).expect("filter");
        assert!(filter.contains("in:sent"), "got: {filter}");
    }

    #[test]
    fn no_categories_selected_keeps_listing_sent_only() {
        assert_eq!(gmail_label_filter(&[]), Some("in:sent".to_string()));
    }
}

#[cfg(test)]
mod spam_reconcile_tests {
    //! A message the user rescues from Spam in Gmail ("Not spam") keeps its
    //! Gmail id and only loses the SPAM label. The sync used to be insert-only
    //! — the inbox pass skips ids it already stores and the Spam pass only adds
    //! — so the local row stayed in Spam forever.
    use super::*;
    use crate::sync::provider::{EmailCategory, EmailProvider, FakeEmailProvider, MoveTarget};

    const DAY: i64 = 86_400;
    /// Explicit "now" for tests that drive `reconcile_spam_moves` directly: the
    /// global clock is shared with other modules' tests, which pin it freely.
    const NOW: i64 = 1_800_000_000;

    fn account_on(provider: &str) -> Account {
        Account {
            id: "acc-1".to_string(),
            provider: provider.to_string(),
            email: "me@example.com".to_string(),
            name: "Me".to_string(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: None,
            color: crate::models::AccountColor::Blue,
        }
    }

    fn seeded_db(account: &Account) -> Arc<Database> {
        let db = Database::new_for_testing().expect("db");
        db.connection()
            .execute(
                "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, ?2, ?3, ?3, 0, 0, 1)",
                rusqlite::params![account.id, account.provider, account.email],
            )
            .expect("seed account");
        Arc::new(db)
    }

    fn email_in(id: &str, mailbox: &str, timestamp: i64) -> Email {
        Email {
            id: id.to_string(),
            account_id: "acc-1".to_string(),
            thread_id: format!("t-{id}"),
            message_id: None,
            references: None,
            subject: format!("subject {id}"),
            sender: "Sender".to_string(),
            sender_email: "sender@example.com".to_string(),
            recipients: vec!["me@example.com".to_string()],
            cc: Vec::new(),
            body: "body".to_string(),
            snippet: "snip".to_string(),
            timestamp,
            is_read: false,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: mailbox.to_string(),
            is_sent: false,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    /// What the user sees listed in one mailbox — soft-deleted rows are gone
    /// from here, which is what "the duplicate no longer shows" means.
    fn listed_in(db: &Database, mailbox: &str) -> Vec<String> {
        db.get_emails(
            crate::db::AccountScope::Account("acc-1"),
            50,
            0,
            None,
            Some(mailbox),
            None,
            false,
        )
        .expect("list")
        .into_iter()
        .map(|e| e.id)
        .collect()
    }

    fn stored_mailbox(db: &Database, id: &str) -> String {
        db.get_email(id).expect("read").expect("row still exists").mailbox
    }

    // ── Through the sync entry point ──────────────────────────────────────

    #[tokio::test]
    async fn a_message_rescued_from_spam_upstream_moves_back_to_the_inbox() {
        let account = account_on("gmail");
        let db = seeded_db(&account);
        let received = crate::services::clock::now_secs() - DAY;
        db.insert_emails_batch(&[email_in("m-1", "spam", received)]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(email_in("m-1", "inbox", received), EmailCategory::Primary, vec![]);

        sync_extra_mailboxes(&db, &account, &account.id, &provider, None)
            .await
            .unwrap();

        assert_eq!(stored_mailbox(&db, "m-1"), "inbox");
    }

    #[tokio::test]
    async fn a_message_relocated_under_a_new_id_is_rekeyed() {
        // IMAP gives a moved message a new UID and Graph a new item id, and
        // neither is re-listed by the inbox pass (both filter on the date the
        // message was received, which a move does not change). Finding it by
        // Message-ID and re-keying the row in place is what keeps its tags,
        // embeddings and body instead of leaving a stale copy in Spam.
        let account = account_on("imap");
        let db = seeded_db(&account);
        let received = crate::services::clock::now_secs() - DAY;
        let mut stored = email_in("acc-1::SPAM::8", "spam", received);
        stored.message_id = Some("<m-1@example.com>".to_string());
        db.insert_emails_batch(&[stored]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        let mut moved = email_in("acc-1::12", "inbox", received);
        moved.message_id = Some("<m-1@example.com>".to_string());
        provider.add_message(moved, EmailCategory::Primary, vec![]);

        sync_extra_mailboxes(&db, &account, &account.id, &provider, None)
            .await
            .unwrap();

        assert_eq!(stored_mailbox(&db, "acc-1::12"), "inbox", "row now carries the new id");
        assert!(
            db.get_email("acc-1::SPAM::8").unwrap().is_none(),
            "the stale id is gone"
        );
    }

    #[tokio::test]
    async fn a_relocated_message_already_stored_under_its_new_id_drops_the_stale_row() {
        // Re-keying onto an id the DB already holds would collide, and leaving
        // both rows shows the message in Spam and the inbox at once.
        let account = account_on("imap");
        let db = seeded_db(&account);
        let received = crate::services::clock::now_secs() - DAY;
        let mut stale = email_in("acc-1::SPAM::8", "spam", received);
        stale.message_id = Some("<m-1@example.com>".to_string());
        let mut fresh = email_in("acc-1::12", "inbox", received);
        fresh.message_id = Some("<m-1@example.com>".to_string());
        db.insert_emails_batch(&[stale, fresh.clone()]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(fresh, EmailCategory::Primary, vec![]);

        sync_extra_mailboxes(&db, &account, &account.id, &provider, None)
            .await
            .unwrap();

        assert_eq!(
            listed_in(&db, "inbox"),
            vec!["acc-1::12".to_string()],
            "one copy of the message, under the id the provider now uses"
        );
        assert!(
            listed_in(&db, "spam").is_empty(),
            "the duplicate no longer shows in Spam"
        );
    }

    #[tokio::test]
    async fn a_spam_row_without_a_message_id_header_is_left_alone() {
        // Nothing to search by on a provider that re-keys moves, so the row
        // stays where it is rather than being guessed at.
        let account = account_on("imap");
        let db = seeded_db(&account);
        let received = crate::services::clock::now_secs() - DAY;
        db.insert_emails_batch(&[email_in("acc-1::SPAM::8", "spam", received)])
            .unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        let mut moved = email_in("acc-1::12", "inbox", received);
        moved.message_id = Some("<m-1@example.com>".to_string());
        provider.add_message(moved, EmailCategory::Primary, vec![]);

        sync_extra_mailboxes(&db, &account, &account.id, &provider, None)
            .await
            .unwrap();

        assert_eq!(stored_mailbox(&db, "acc-1::SPAM::8"), "spam");
    }

    #[tokio::test]
    async fn a_message_marked_as_spam_upstream_moves_to_spam_locally() {
        // The other direction: Gmail keeps the id, so the Spam pass lists a
        // message the app already stores and dropped it as "known" — leaving
        // the row sitting in the inbox the user just cleaned it out of.
        let account = account_on("gmail");
        let db = seeded_db(&account);
        let received = crate::services::clock::now_secs() - DAY;
        db.insert_emails_batch(&[email_in("m-1", "inbox", received)]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(email_in("m-1", "spam", received), EmailCategory::Primary, vec![]);

        sync_extra_mailboxes(&db, &account, &account.id, &provider, None)
            .await
            .unwrap();

        assert_eq!(stored_mailbox(&db, "m-1"), "spam");
    }

    #[tokio::test]
    async fn a_message_marked_as_spam_under_a_new_id_hides_the_inbox_copy() {
        // IMAP and Graph re-key the move, so the message arrives as a brand new
        // Spam row and the inbox copy would otherwise stay listed beside it.
        let account = account_on("imap");
        let db = seeded_db(&account);
        let received = crate::services::clock::now_secs() - DAY;
        let mut inbox_row = email_in("acc-1::12", "inbox", received);
        inbox_row.message_id = Some("<m-1@example.com>".to_string());
        db.insert_emails_batch(&[inbox_row]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        let mut spam_copy = email_in("acc-1::SPAM::8", "spam", received);
        spam_copy.message_id = Some("<m-1@example.com>".to_string());
        provider.add_message(spam_copy, EmailCategory::Primary, vec![]);

        sync_extra_mailboxes(&db, &account, &account.id, &provider, None)
            .await
            .unwrap();

        assert_eq!(listed_in(&db, "spam"), vec!["acc-1::SPAM::8".to_string()]);
        assert!(listed_in(&db, "inbox").is_empty(), "the inbox copy is no longer listed");
    }

    // ── The reconciliation pass itself ────────────────────────────────────

    #[tokio::test]
    async fn a_message_moved_from_spam_to_trash_upstream_lands_in_trash() {
        let account = account_on("gmail");
        let db = seeded_db(&account);
        db.insert_emails_batch(&[email_in("m-1", "spam", NOW - DAY)]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(email_in("m-1", "trash", NOW - DAY), EmailCategory::Primary, vec![]);

        reconcile_spam_moves(&db, &account, &account.id, &provider, NOW).await;

        assert_eq!(stored_mailbox(&db, "m-1"), "trash");
    }

    #[tokio::test]
    async fn a_message_still_in_spam_upstream_stays_in_spam() {
        let account = account_on("gmail");
        let db = seeded_db(&account);
        db.insert_emails_batch(&[email_in("m-1", "spam", NOW - DAY)]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(email_in("m-1", "spam", NOW - DAY), EmailCategory::Primary, vec![]);

        reconcile_spam_moves(&db, &account, &account.id, &provider, NOW).await;

        assert_eq!(stored_mailbox(&db, "m-1"), "spam");
    }

    #[tokio::test]
    async fn a_spam_message_deleted_forever_upstream_is_kept_locally() {
        // Gone at Gmail ("Delete forever"). The local row is left alone: it
        // still carries the provider's spam label the junk golden set reads.
        let account = account_on("gmail");
        let db = seeded_db(&account);
        db.insert_emails_batch(&[email_in("m-1", "spam", NOW - DAY)]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        reconcile_spam_moves(&db, &account, &account.id, &provider, NOW).await;

        assert_eq!(stored_mailbox(&db, "m-1"), "spam");
    }

    #[tokio::test]
    async fn a_spam_message_deleted_forever_upstream_is_looked_up_only_once() {
        // "Empty Spam now" in Gmail deletes every spam message at once. Each
        // one is then missing from the listing; asking about it again on every
        // check would cost one request per message until it ages out.
        let account = account_on("gmail");
        let db = seeded_db(&account);
        db.insert_emails_batch(&[email_in("m-1", "spam", NOW - DAY)]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");

        reconcile_spam_moves(&db, &account, &account.id, &provider, NOW).await;
        reconcile_spam_moves(
            &db,
            &account,
            &account.id,
            &provider,
            NOW + SPAM_RECONCILE_INTERVAL_SECS,
        )
        .await;

        let lookups = provider.calls().iter().filter(|c| *c == "locate_message").count();
        assert_eq!(
            lookups, 1,
            "a message the provider no longer has is not asked about again"
        );
    }

    #[tokio::test]
    async fn spam_older_than_the_reconcile_window_is_not_rechecked() {
        // Gmail and Outlook purge Spam after 30 days, so every older local row
        // is missing from the listing. Re-checking them one by one would cost
        // a request per row on every check, forever.
        let account = account_on("gmail");
        let db = seeded_db(&account);
        db.insert_emails_batch(&[email_in("m-1", "spam", NOW - 40 * DAY)])
            .unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(email_in("m-1", "inbox", NOW - 40 * DAY), EmailCategory::Primary, vec![]);

        reconcile_spam_moves(&db, &account, &account.id, &provider, NOW).await;

        assert_eq!(stored_mailbox(&db, "m-1"), "spam");
    }

    #[tokio::test]
    async fn a_busy_spam_folder_reconciles_a_shorter_window_instead_of_being_skipped() {
        // Past the listing cap the diff is unsound (an id cut off the listing
        // looks like a message that left Spam), so the pass used to give up —
        // and heavy-spam accounts reconciled nothing, ever. Narrowing the
        // window until the listing fits keeps recent rescues working.
        let account = account_on("gmail");
        let db = seeded_db(&account);
        db.insert_emails_batch(&[email_in("rescued", "spam", NOW - DAY)])
            .unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(email_in("rescued", "inbox", NOW - DAY), EmailCategory::Primary, vec![]);
        // …sitting behind more spam than one listing can carry, all of it older
        // than a week.
        for i in 0..(MAX_SPAM_RECONCILE_LISTING as i64 + 10) {
            provider.add_message(
                email_in(&format!("bulk-{i}"), "spam", NOW - 10 * DAY - i),
                EmailCategory::Primary,
                vec![],
            );
        }

        reconcile_spam_moves(&db, &account, &account.id, &provider, NOW).await;

        assert_eq!(stored_mailbox(&db, "rescued"), "inbox");
    }

    #[tokio::test]
    async fn spam_is_rechecked_at_most_once_per_interval() {
        // Gmail is polled every minute and a rescue is rare, so re-listing
        // Spam on every poll would be wasted requests. A rescue made right
        // after a check shows up once the interval has passed.
        let account = account_on("gmail");
        let db = seeded_db(&account);
        db.insert_emails_batch(&[email_in("m-1", "spam", NOW - DAY)]).unwrap();
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(email_in("m-1", "spam", NOW - DAY), EmailCategory::Primary, vec![]);
        reconcile_spam_moves(&db, &account, &account.id, &provider, NOW).await;

        provider.move_message("m-1", None, &MoveTarget::Inbox).await.unwrap();
        reconcile_spam_moves(
            &db,
            &account,
            &account.id,
            &provider,
            NOW + SPAM_RECONCILE_INTERVAL_SECS - 1,
        )
        .await;
        assert_eq!(stored_mailbox(&db, "m-1"), "spam", "not re-checked within the interval");

        reconcile_spam_moves(
            &db,
            &account,
            &account.id,
            &provider,
            NOW + SPAM_RECONCILE_INTERVAL_SECS,
        )
        .await;
        assert_eq!(
            stored_mailbox(&db, "m-1"),
            "inbox",
            "re-checked once the interval has passed"
        );
    }
}

#[cfg(test)]
mod interrupted_sync_status_tests {
    //! The sync-status guard resets an interrupted run's status to "error" so
    //! the poll loop retries. Removing an account mid-sync interrupts the run
    //! *after* the account row is gone, and the reset then hit a FOREIGN KEY
    //! failure that surfaced as an error in the output panel.
    use super::*;
    use crate::services::events::seam_test_lock;
    use crate::services::logger;

    #[test]
    fn interrupted_sync_marks_a_live_account_as_errored() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.seed_test_account("acc-1");
        db.upsert_sync_status("acc-1", "syncing", None, None).unwrap();

        reset_interrupted_sync_status(&db, "acc-1");

        assert_eq!(db.get_sync_status("acc-1").unwrap().status, "error");
    }

    #[test]
    fn interrupted_sync_of_a_removed_account_logs_nothing() {
        let _seam = seam_test_lock();
        let logs = logger::install_for_testing();
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.seed_test_account("acc-gone");
        db.upsert_sync_status("acc-gone", "syncing", None, None).unwrap();
        db.delete_account("acc-gone").unwrap();

        reset_interrupted_sync_status(&db, "acc-gone");

        // The logger is process-global, so other tests' lines can land here too.
        let resets: Vec<_> = logs
            .events()
            .into_iter()
            .filter(|e| e.message.contains("sync_status for acc-gone"))
            .collect();
        assert!(
            resets.is_empty(),
            "removed account must not log a reset failure, got: {resets:?}"
        );
    }
}

#[cfg(test)]
mod interrupted_run_tests {
    use super::*;
    use crate::services::events::seam_test_lock;
    use crate::sync::provider::{EmailCategory, FakeEmailProvider};

    fn planned() -> SyncPlan {
        SyncPlan {
            backfill_after_timestamp: None,
            backfill_before_timestamp: Some(2_000),
            run_incremental: true,
            incremental_after_timestamp: Some(9_000),
        }
    }

    #[test]
    fn an_unfinished_backfill_window_stays_open_up_to_its_ceiling() {
        let plan = backfill_under_ceiling(planned(), Some(5_000), Some(1_000));
        assert_eq!(plan.backfill_after_timestamp, Some(1_000));
        assert_eq!(plan.backfill_before_timestamp, Some(5_000));
        assert_eq!(
            plan.incremental_after_timestamp,
            Some(9_000),
            "the forward pass is not its business"
        );
    }

    #[test]
    fn nothing_changes_without_a_ceiling_or_with_a_range_narrowed_past_it() {
        assert_eq!(backfill_under_ceiling(planned(), None, Some(1_000)), planned());
        assert_eq!(backfill_under_ceiling(planned(), Some(5_000), Some(6_000)), planned());
    }

    fn account(id: &str) -> Account {
        Account {
            id: id.to_string(),
            provider: "imap".to_string(),
            email: "me@example.com".to_string(),
            name: "Me".to_string(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: Some(1_000),
            color: crate::models::AccountColor::Blue,
        }
    }

    fn inbox_email(account_id: &str, id: &str, timestamp: i64) -> Email {
        Email {
            id: id.to_string(),
            account_id: account_id.to_string(),
            thread_id: format!("t-{id}"),
            message_id: None,
            references: None,
            subject: "subject".to_string(),
            sender: "Someone".to_string(),
            sender_email: "someone@example.com".to_string(),
            recipients: vec!["me@example.com".to_string()],
            cc: Vec::new(),
            body: "body".to_string(),
            snippet: "snip".to_string(),
            timestamp,
            is_read: true,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: "inbox".to_string(),
            is_sent: false,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    fn database_with(account: &Account) -> Arc<Database> {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.seed_test_account(&account.id);
        db.upsert_sync_status(&account.id, "syncing", None, None).unwrap();
        db
    }

    async fn run_sync(
        db: &Arc<Database>,
        account: &Account,
        flags: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
        provider: FakeEmailProvider,
    ) {
        let temp = tempfile::tempdir().expect("temp dir");
        sync_account_with_provider(
            db,
            account,
            temp.path(),
            None,
            crate::services::task_queue::TaskQueue::new(1, "test-sync"),
            flags.clone(),
            Box::new(provider),
        )
        .await
        .expect("sync");
    }

    /// An IMAP listing runs by UID, and a message imported late has a high UID
    /// and an old date. Stored first, it became the oldest row, the next run's
    /// ceiling dropped to its date, and everything between was never listed.
    #[tokio::test]
    async fn a_backfill_stopped_half_way_resumes_under_its_original_ceiling() {
        let account = account("acc-resume");
        let db = database_with(&account);
        db.set_preference(&inbox_gap_repair_key(&account.id), "1").unwrap();
        let newest_stored = inbox_email(&account.id, "stored", 100_000);
        db.insert_email(&newest_stored).expect("seed");
        let by_uid = || {
            let provider = FakeEmailProvider::new("me@example.com", "Me");
            provider.list_by_arrival();
            provider.add_message(newest_stored.clone(), EmailCategory::Primary, vec![]);
            for i in 0..24 {
                let email = inbox_email(&account.id, &format!("m{i}"), 50_000 + i);
                provider.add_message(email, EmailCategory::Primary, vec![]);
            }
            let imported = inbox_email(&account.id, "imported", 2_000);
            provider.add_message(imported, EmailCategory::Primary, vec![]);
            provider
        };
        let flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>> = Arc::new(Mutex::new(HashMap::new()));

        let stopped = by_uid();
        let abort = (flags.clone(), account.id.clone());
        stopped.after_batch(move || request_sync_abort(&abort.0, &abort.1));
        run_sync(&db, &account, &flags, stopped).await;
        let live = |db: &Database| db.count_emails_in_mailbox(&account.id, "inbox").unwrap();
        assert_eq!(live(&db), 21, "precondition: the first chunk, then the stop");

        run_sync(&db, &account, &flags, by_uid()).await;

        assert_eq!(live(&db), 26, "the rest of the window must still be listed");
    }

    /// The contract of every other way out: whoever asked for a sync sees its
    /// progress stream close, and the poll loop skips an account left "syncing".
    // Synchronous on purpose: `seam_test_lock` must not be held across an await.
    #[test]
    fn a_sync_stopped_half_way_closes_its_progress_and_leaves_no_syncing_status() {
        let _seam = seam_test_lock();
        let sink = crate::services::events::install_for_testing();
        crate::services::logger::install_for_testing();

        let account = account("acc-stopped");
        let db = database_with(&account);
        let provider = FakeEmailProvider::new("me@example.com", "Me");
        provider.add_message(inbox_email(&account.id, "m1", 50_000), EmailCategory::Primary, vec![]);
        let flags: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>> = Arc::new(Mutex::new(HashMap::new()));
        request_sync_abort(&flags, &account.id);

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_sync(&db, &account, &flags, provider));

        let statuses: Vec<String> = sink
            .payloads_for("sync-progress")
            .into_iter()
            .filter(|p| p.get("accountId").and_then(|v| v.as_str()) == Some("acc-stopped"))
            .filter_map(|p| p.get("status")?.as_str().map(str::to_string))
            .collect();
        assert_eq!(statuses.last().map(String::as_str), Some("complete"), "{statuses:?}");
        assert_eq!(db.get_sync_status(&account.id).unwrap().status, "idle");

        crate::services::events::install(Arc::new(crate::services::events::NoopEventSink));
        crate::services::logger::install(Arc::new(crate::services::logger::NoopLogger));
    }
}

#[cfg(test)]
mod failed_download_tests {
    use super::*;

    #[test]
    fn a_failed_download_is_given_up_only_after_its_tries_and_its_time() {
        let now = 1_800_000_000;
        let window_ago = now - FAILED_DOWNLOAD_RETRY_WINDOW_SECS;
        assert!(!failed_download_exhausted(MAX_RETRY_COUNT - 1, window_ago, now));
        assert!(!failed_download_exhausted(MAX_RETRY_COUNT, now - 60, now));
        assert!(failed_download_exhausted(MAX_RETRY_COUNT, window_ago, now));
    }

    /// Each retry waits longer after the first failure: the next sync, then
    /// 10 minutes, an hour, six hours, and a day more for every retry after.
    #[test]
    fn a_failed_download_is_retried_on_a_growing_schedule() {
        const MIN: i64 = 60;
        const HOUR: i64 = 60 * MIN;
        const DAY: i64 = 24 * HOUR;
        let failed_at = 1_800_000_000;
        let cases = [
            (0, 0),
            (1, 10 * MIN),
            (2, HOUR),
            (3, 6 * HOUR),
            (4, 6 * HOUR + DAY),
            (5, 6 * HOUR + 2 * DAY),
        ];
        for (retry_count, wait) in cases {
            assert!(
                !failed_download_due(retry_count, failed_at, failed_at + wait - 1),
                "retry {retry_count} ran before {wait}s"
            );
            assert!(
                failed_download_due(retry_count, failed_at, failed_at + wait),
                "retry {retry_count} not due after {wait}s"
            );
        }
    }

    /// The give-up window still ends retries: a week holds about ten of them,
    /// where every 60-second sync used to retry it about ten thousand times.
    #[test]
    fn a_week_of_retries_is_about_ten_attempts() {
        let failed_at = 1_800_000_000;
        let mut now = failed_at;
        let mut retry_count = 0;
        while !failed_download_exhausted(retry_count, failed_at, now) {
            if failed_download_due(retry_count, failed_at, now) {
                retry_count += 1;
            }
            now += 60;
        }
        assert!((MAX_RETRY_COUNT..=12).contains(&retry_count), "{retry_count} retries");
    }

    fn seed_gmail_account(db: &Database, id: &str) -> Account {
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, 'gmail', 'contact@example.com', 'Contact', 0, 0, 1)",
                rusqlite::params![id],
            )
            .expect("seed account");
        db.get_account(id).expect("get").expect("account")
    }

    /// A failed download whose message is gone from the provider, last tried
    /// `retry_count` times, first failed `age_secs` ago.
    fn seed_failed_download(db: &Database, account_id: &str, retry_count: i32, age_secs: i64) {
        db.add_failed_email(account_id, "gone-1", "rate limited")
            .expect("seed failure");
        db.connection()
            .execute(
                "UPDATE sync_failed_emails SET retry_count = ?1, failed_at = ?2 WHERE email_id = 'gone-1'",
                rusqlite::params![retry_count, crate::services::clock::now_secs() - age_secs],
            )
            .expect("age failure");
    }

    async fn sync_once(db: &Arc<Database>, account: &Account) {
        let temp = tempfile::tempdir().expect("temp dir");
        sync_account_with_provider(
            db,
            account,
            temp.path(),
            None,
            crate::services::task_queue::TaskQueue::new(1, "test-sync"),
            Arc::new(Mutex::new(HashMap::new())),
            Box::new(crate::sync::provider::FakeEmailProvider::new(
                "contact@example.com",
                "Contact",
            )),
        )
        .await
        .expect("sync");
    }

    fn retries_of(db: &Database, account_id: &str) -> Vec<i32> {
        db.get_failed_emails(account_id)
            .expect("failed")
            .into_iter()
            .map(|(_, retry_count, _)| retry_count)
            .collect()
    }

    #[tokio::test]
    async fn a_sync_skips_a_failed_download_whose_retry_is_not_due() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = seed_gmail_account(&db, "acc-not-due");
        seed_failed_download(&db, &account.id, 1, 60);

        sync_once(&db, &account).await;

        assert_eq!(
            retries_of(&db, &account.id),
            vec![1],
            "retried a minute after its last failure"
        );
    }

    #[tokio::test]
    async fn a_sync_retries_a_failed_download_once_it_is_due() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        let account = seed_gmail_account(&db, "acc-due");
        seed_failed_download(&db, &account.id, 1, 11 * 60);

        sync_once(&db, &account).await;

        assert_eq!(retries_of(&db, &account.id), vec![2]);
    }
}

#[cfg(test)]
mod download_pipeline_tests {
    use super::*;
    use crate::sync::provider::{AttachmentInfo, EmailCategory, FakeEmailProvider, FakeLatency};

    fn gmail_account() -> Account {
        Account {
            id: "acc-pipe".to_string(),
            provider: "gmail".to_string(),
            email: "me@example.com".to_string(),
            name: "Me".to_string(),
            created_at: 0,
            sort_order: 0,
            enabled: true,
            sync_from_timestamp: None,
            color: crate::models::AccountColor::Blue,
        }
    }

    fn inbox_email(id: &str, timestamp: i64) -> Email {
        Email {
            id: id.to_string(),
            account_id: "acc-pipe".to_string(),
            thread_id: format!("t-{id}"),
            message_id: None,
            references: None,
            subject: format!("subject {id}"),
            sender: "Someone".to_string(),
            sender_email: "someone@example.com".to_string(),
            recipients: vec!["me@example.com".to_string()],
            cc: Vec::new(),
            body: "body".to_string(),
            snippet: "snip".to_string(),
            timestamp,
            is_read: true,
            triage_status: None,
            category: "primary".to_string(),
            mailbox: "inbox".to_string(),
            is_sent: false,
            is_starred: false,
            size_bytes: None,
            has_attachments: None,
            headers: None,
        }
    }

    /// A new account whose provider holds `count` inbox messages, each with
    /// one attachment the account is set to download during sync.
    fn new_account_with_attachments(account: &Account, count: usize) -> (Arc<Database>, FakeEmailProvider) {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, ?2, ?3, ?3, 0, 0, 1)",
                rusqlite::params![account.id, account.provider, account.email],
            )
            .expect("seed account");
        let settings = crate::models::AccountSettings {
            auto_download_attachment_categories: vec!["primary".to_string()],
            ..Default::default()
        };
        db.set_preference(
            &format!("account_settings:{}", account.id),
            &serde_json::to_string(&settings).expect("settings json"),
        )
        .expect("settings");

        let provider = FakeEmailProvider::new("me@example.com", "Me");
        for n in 0..count {
            let id = format!("m{n}");
            let attachment = AttachmentInfo {
                attachment_id: format!("a{n}"),
                filename: format!("file{n}.pdf"),
                mime_type: "application/pdf".to_string(),
                size: 3,
                inline_data: None,
            };
            provider.add_message(
                inbox_email(&id, 1_000 + n as i64),
                EmailCategory::Primary,
                vec![attachment],
            );
            provider.set_attachment_bytes(&id, format!("a{n}"), b"pdf".to_vec());
        }
        (db, provider)
    }

    async fn run_sync(db: &Arc<Database>, account: &Account, provider: FakeEmailProvider) -> Result<()> {
        let temp = tempfile::tempdir().expect("temp dir");
        sync_account_with_provider(
            db,
            account,
            temp.path(),
            None,
            crate::services::task_queue::TaskQueue::new(1, "test-sync"),
            Arc::new(Mutex::new(HashMap::new())),
            Box::new(provider),
        )
        .await
    }

    #[tokio::test(start_paused = true)]
    async fn the_next_chunk_downloads_while_the_current_one_is_processed() {
        // Four chunks of twenty. Fetching a chunk takes 2 s; processing it
        // (twenty attachment downloads at 100 ms) takes another 2 s.
        let account = gmail_account();
        let (db, provider) = new_account_with_attachments(&account, 80);
        provider.set_latency(FakeLatency {
            batch_get: Duration::from_secs(2),
            attachment: Duration::from_millis(100),
            ..Default::default()
        });

        let started = tokio::time::Instant::now();
        run_sync(&db, &account, provider).await.expect("sync");
        let elapsed = started.elapsed();

        let ids: Vec<String> = (0..80).map(|n| format!("m{n}")).collect();
        assert_eq!(db.emails_exist_batch(&ids).expect("exists").len(), 80);
        // One after the other: 4 × (2 s fetch + 2 s processing) + 3 × 0.5 s
        // pause = 17.5 s. Overlapped, each chunk after the first costs the
        // longer of the two (0.5 s pause + 2 s fetch): 2 + 3 × 2.5 + 2 = 11.5 s.
        assert!(
            elapsed <= Duration::from_millis(12_000),
            "fetching and processing ran one after the other: {elapsed:?}"
        );
    }
}

#[cfg(test)]
mod classification_after_download_tests {
    use super::*;
    use crate::services::task_queue::TaskQueue;

    fn seed_account(db: &Database, id: &str, enabled: bool) {
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at, sort_order, enabled) \
                 VALUES (?1, 'gmail', ?1 || '@example.com', ?1, 0, 0, ?2)",
                rusqlite::params![id, enabled],
            )
            .expect("seed account");
    }

    /// When the chat model lands, the classification that waited for it is
    /// queued for every enabled account — and nothing else: spam, memory and
    /// embeddings follow at the next idle sync.
    #[tokio::test]
    async fn the_finished_model_queues_classification_for_enabled_accounts_only() {
        let db = Arc::new(Database::new_for_testing().expect("db"));
        seed_account(&db, "acc-on", true);
        seed_account(&db, "acc-off", false);
        let queue = TaskQueue::new(1, "test_ai");
        let (release, blocker) = tokio::sync::oneshot::channel::<()>();
        queue
            .submit_named("blocker", async move {
                let _ = blocker.await;
            })
            .await;

        enqueue_classification_for_enabled_accounts(&db, &queue)
            .await
            .expect("enqueue");

        let queued: Vec<String> = queue
            .snapshot()
            .pending
            .into_iter()
            .map(|t| t.name)
            .filter(|name| name != "blocker")
            .collect();
        drop(release);
        assert_eq!(queued, vec!["classify:new_emails:acc-on:model_ready".to_string()]);
    }
}
