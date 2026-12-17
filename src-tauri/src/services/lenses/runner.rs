//! Run orchestration for Lenses: backfill, incremental, re-extract, single-row.
//!
//! Heavy work is intended to run on `AppState::ai_background` (concurrency 1)
//! so an in-flight backfill never starves the interactive `ai_queue`. The
//! Tauri command layer is responsible for submitting these futures to the queue.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::services::app_handle::AppHandle;

use crate::ai::provider::AIProvider;
use crate::db::Database;
use crate::models::error::Result;
use crate::models::lens::{Lens, LensRunKind};

use super::emit_log;
use super::extractor::{self, ExtractionStatus};
use super::scope;

/// Stopped by the user from the Lens itself (`flag`), or from the queue
/// because the AI provider is about to change.
fn is_cancelled(flag: Option<&Arc<AtomicBool>>) -> bool {
    flag.is_some_and(|f| f.load(Ordering::Relaxed)) || crate::services::task_queue::cancel_requested()
}

/// Run a backfill: extract every scope-matching email that isn't already
/// covered by a current, non-failed `lens_rows` entry or `lens_exclusions`.
/// Rows left stale by a prompt or column edit are extracted again.
///
/// Returns the run id (also written to `lens_runs`).
pub async fn backfill_lens(
    db: Arc<Database>,
    provider: Arc<dyn AIProvider>,
    lens_id: String,
    app: Option<AppHandle>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<String> {
    let lens = db.get_lens(&lens_id)?;

    // Evaluate scope first so we know `total` before inserting the run row —
    // that way the UI can render a real progress bar from the very first poll
    // instead of showing "running" with no denominator.
    let candidates = scope::evaluate(&db, &lens.scope)?;
    let total = candidates.len() as i64;
    let run_id = db.insert_lens_run(&lens_id, LensRunKind::Backfill, total)?;

    emit_log(
        app.as_ref(),
        "info",
        format!("Lens '{}': backfill started ({} candidates)", lens.name, total),
    );

    // Best-effort warm-up — first call on llamacpp loads the GGUF.
    let _ = provider.warmup().await;

    let mut processed = 0i64;
    let mut succeeded = 0i64;
    let mut failed = 0i64;

    // Batch-load already-completed and excluded email IDs once instead of
    // issuing up to 5,000 per-row lookups inside the extraction loop.
    let already_done = db.completed_or_excluded_lens_email_ids(&lens_id).unwrap_or_default();

    let mut cancelled = false;
    for email_id in candidates {
        if is_cancelled(cancel.as_ref()) {
            cancelled = true;
            break;
        }
        // Skip emails that already have a current non-failed row OR are
        // excluded. Failed and stale rows are retried, so a prompt fix or a
        // new column reaches emails a previous run already extracted.
        if already_done.contains(&email_id) {
            continue;
        }

        match extract_one(&db, provider.clone(), &lens, &email_id, app.as_ref()).await {
            Ok(ExtractionStatus::Ok) => succeeded += 1,
            Ok(ExtractionStatus::Failed) => failed += 1,
            Err(e) => {
                // Hard pipeline error (DB write failed, etc.) — abort the run.
                let msg = format!("backfill aborted: {e}");
                db.finish_lens_run(&run_id, "failed", Some(&msg))?;
                emit_log(app.as_ref(), "error", format!("Lens '{}': {msg}", lens.name));
                return Err(e);
            }
        }
        processed += 1;

        // Cheap progress update every 5 rows to bound write traffic.
        // Also emit an app-log event so the frontend's status listener wakes
        // and refreshes the on-screen counter — otherwise long runs look stuck.
        if processed % 5 == 0 {
            db.update_lens_run_progress(&run_id, processed, succeeded, failed)?;
            emit_log(
                app.as_ref(),
                "debug",
                format!(
                    "Lens '{}': backfill {}/{} processed ({} ok, {} failed)",
                    lens.name, processed, total, succeeded, failed
                ),
            );
        }
    }

    db.update_lens_run_progress(&run_id, processed, succeeded, failed)?;
    if cancelled {
        db.finish_lens_run(&run_id, "cancelled", Some("cancelled by user"))?;
        emit_log(
            app.as_ref(),
            "info",
            format!(
                "Lens '{}': backfill cancelled ({} ok, {} failed)",
                lens.name, succeeded, failed
            ),
        );
    } else {
        db.finish_lens_run(&run_id, "complete", None)?;
        emit_log(
            app.as_ref(),
            "success",
            format!(
                "Lens '{}': backfill complete ({} ok, {} failed, {} skipped)",
                lens.name,
                succeeded,
                failed,
                total - processed,
            ),
        );
    }
    Ok(run_id)
}

/// Re-extract every row whose `prompt_version < lens.prompt_version`.
/// Overrides are preserved by the `upsert_lens_row` UPSERT shape.
pub async fn reextract_lens(
    db: Arc<Database>,
    provider: Arc<dyn AIProvider>,
    lens_id: String,
    app: Option<AppHandle>,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<String> {
    let lens = db.get_lens(&lens_id)?;
    let stale = db.list_stale_row_email_ids(&lens_id)?;
    let total = stale.len() as i64;
    let run_id = db.insert_lens_run(&lens_id, LensRunKind::Reextract, total)?;

    emit_log(
        app.as_ref(),
        "info",
        format!("Lens '{}': re-extracting {} rows", lens.name, total),
    );

    let _ = provider.warmup().await;

    let mut processed = 0i64;
    let mut succeeded = 0i64;
    let mut failed = 0i64;

    let mut cancelled = false;
    for email_id in stale {
        if is_cancelled(cancel.as_ref()) {
            cancelled = true;
            break;
        }
        match extract_one(&db, provider.clone(), &lens, &email_id, app.as_ref()).await {
            Ok(ExtractionStatus::Ok) => succeeded += 1,
            Ok(ExtractionStatus::Failed) => failed += 1,
            Err(e) => {
                let msg = format!("re-extract aborted: {e}");
                db.finish_lens_run(&run_id, "failed", Some(&msg))?;
                return Err(e);
            }
        }
        processed += 1;
        if processed % 5 == 0 {
            db.update_lens_run_progress(&run_id, processed, succeeded, failed)?;
            emit_log(
                app.as_ref(),
                "debug",
                format!(
                    "Lens '{}': re-extract {}/{} processed ({} ok, {} failed)",
                    lens.name, processed, total, succeeded, failed
                ),
            );
        }
    }

    db.update_lens_run_progress(&run_id, processed, succeeded, failed)?;
    if cancelled {
        db.finish_lens_run(&run_id, "cancelled", Some("cancelled by user"))?;
        emit_log(
            app.as_ref(),
            "info",
            format!(
                "Lens '{}': re-extract cancelled ({} ok, {} failed)",
                lens.name, succeeded, failed
            ),
        );
    } else {
        db.finish_lens_run(&run_id, "complete", None)?;
        emit_log(
            app.as_ref(),
            "success",
            format!(
                "Lens '{}': re-extract complete ({} ok, {} failed)",
                lens.name, succeeded, failed
            ),
        );
    }
    Ok(run_id)
}

/// Re-extract one row as part of `run_id`, the single run the click joined
/// (`Database::enqueue_single_lens_run`), and count it there.
pub async fn reextract_row(
    db: Arc<Database>,
    provider: Arc<dyn AIProvider>,
    lens_id: String,
    email_id: String,
    run_id: String,
    app: Option<AppHandle>,
) -> Result<()> {
    // Cancel ends the run while clicks still wait in the queue: they spend no
    // model call on a run nobody is waiting for.
    if !db.lens_run_is_running(&run_id)? {
        return Ok(());
    }
    let result = match db.get_lens(&lens_id) {
        Ok(lens) => extract_one(&db, provider, &lens, &email_id, app.as_ref()).await,
        Err(e) => Err(e),
    };
    let error = result.as_ref().err().map(|e| format!("single re-extract failed: {e}"));
    let succeeded = matches!(result, Ok(ExtractionStatus::Ok));
    db.record_single_lens_row(&run_id, succeeded, error.as_deref())?;
    if succeeded {
        // A `success` log makes the view reload its rows and status.
        emit_log(app.as_ref(), "success", "Lens: row re-extracted");
    }
    result.map(|_| ())
}

/// Sync-hook entry point: filter `email_ids` against every enabled Lens and
/// extract the matching ones. Cheap on the hot path because we only re-evaluate
/// scope against the supplied IDs, not the whole mailbox.
///
/// Returns the total number of (lens, email) extractions performed.
pub async fn on_emails_synced(
    db: Arc<Database>,
    provider: Arc<dyn AIProvider>,
    email_ids: &[String],
    app: Option<&AppHandle>,
) -> Result<usize> {
    if email_ids.is_empty() {
        return Ok(0);
    }
    let lenses = db.list_lenses()?;
    let mut total = 0usize;

    for summary in lenses.iter().filter(|l| l.is_enabled) {
        let lens = match db.get_lens(&summary.id) {
            Ok(l) => l,
            Err(e) => {
                emit_log(app, "error", format!("Lens '{}': load failed: {e}", summary.name));
                continue;
            }
        };

        // Batch-evaluate scope and existing rows once per lens instead of
        // O(emails) SQL queries per lens on every sync batch.
        let matched = match scope::matching_emails(&db, &lens.scope, email_ids) {
            Ok(m) => m,
            Err(e) => {
                // One broken Lens must not stop incremental extraction for
                // the others; skip the rest of its emails this sync.
                emit_log(app, "error", format!("Lens '{}': scope check failed: {e}", lens.name));
                continue;
            }
        };
        if matched.is_empty() {
            continue;
        }
        let matched_ids: Vec<String> = email_ids.iter().filter(|id| matched.contains(*id)).cloned().collect();
        let existing = db.existing_lens_email_ids(&lens.id, &matched_ids).unwrap_or_default();

        for email_id in &matched_ids {
            if is_cancelled(None) {
                emit_log(
                    app,
                    "info",
                    "Lens incremental extraction stopped by the user".to_string(),
                );
                return Ok(total);
            }
            if existing.contains(email_id) {
                continue;
            }
            if let Err(e) = extract_one(&db, provider.clone(), &lens, email_id, app).await {
                emit_log(
                    app,
                    "error",
                    format!("Lens '{}': incremental extract failed: {e}", lens.name),
                );
                continue;
            }
            total += 1;
        }
    }
    Ok(total)
}

/// Run extraction for one email and persist the row. Returns the resolved
/// `ExtractionStatus` so the caller can keep per-run counters.
async fn extract_one(
    db: &Database,
    provider: Arc<dyn AIProvider>,
    lens: &Lens,
    email_id: &str,
    app: Option<&AppHandle>,
) -> Result<ExtractionStatus> {
    let email = match db.get_email_by_id(email_id)? {
        Some(e) => e,
        None => {
            emit_log(
                app,
                "warn",
                format!("Lens '{}': email {email_id} not found — skipping", lens.name),
            );
            return Ok(ExtractionStatus::Failed);
        }
    };

    let result = extractor::extract_email(db, provider, lens, email_id, app).await?;

    if result.status == ExtractionStatus::Failed {
        let reason = result.error_message.as_deref().unwrap_or("unknown reason");
        emit_log(
            app,
            "warn",
            format!(
                "Lens '{}': extraction failed for '{}' — {reason}",
                lens.name, email.subject
            ),
        );
    }

    let extracted_json = serde_json::to_string(&result.data)?;
    db.upsert_lens_row(
        &lens.id,
        email_id,
        &email.account_id,
        &extracted_json,
        lens.prompt_version,
        email.timestamp,
        result.status.as_str(),
        result.error_message.as_deref(),
    )?;
    Ok(result.status)
}

#[cfg(test)]
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    //! End-to-end integration tests for the Lens runner.
    //!
    //! These tests substitute a `MockProvider` for the real AI backend so the
    //! whole pipeline — scope eval → prompt build → tool-call response →
    //! schema validation → `lens_rows` upsert — exercises every layer that
    //! ships in production. They guard against the "extractor runs but no
    //! row appears" failure mode the user hit on a real invoice.
    use super::*;
    use crate::ai::provider::{
        AiMessage, AiToolCall, AiToolCallFunction, BackendCapabilities, ChatStreamResult, CompletionOptions,
        CompletionResult, EmbeddingResult, ModelInfo, ProviderType,
    };
    use crate::db::Database;
    use crate::models::error::Result as AppResult;
    use crate::models::lens::{
        CreateLensInput, DateRange, Direction, LensColumn, LensColumnType, LensSchema, LensScope, UpdateLensInput,
    };
    use async_trait::async_trait;

    /// Canned-response AIProvider. The `chat_with_tools` impl just returns
    /// whatever JSON value the test installed under `tool_args`, packaged as a
    /// tool_call against the `submit_extraction` function — exactly what
    /// llama.cpp / Ollama emit when they succeed.
    struct MockProvider {
        tool_args: serde_json::Value,
    }

    #[async_trait]
    impl crate::ai::provider::AIProvider for MockProvider {
        fn provider_type(&self) -> ProviderType {
            ProviderType::LlamaCpp
        }
        fn model_name(&self) -> &str {
            "mock"
        }
        fn embedding_model_name(&self) -> &str {
            "mock-embed"
        }
        async fn is_available(&self) -> bool {
            true
        }
        async fn list_models(&self) -> AppResult<Vec<ModelInfo>> {
            Ok(vec![])
        }
        async fn list_embedding_models(&self) -> AppResult<Vec<ModelInfo>> {
            Ok(vec![])
        }
        async fn complete(&self, _prompt: &str, _opts: CompletionOptions) -> AppResult<CompletionResult> {
            unimplemented!("not used in lens tests")
        }
        async fn embed(&self, _text: &str) -> AppResult<EmbeddingResult> {
            unimplemented!("not used in lens tests")
        }
        async fn embed_batch(&self, _texts: &[String]) -> AppResult<Vec<EmbeddingResult>> {
            unimplemented!("not used in lens tests")
        }
        async fn chat_with_tools(&self, _messages: &[AiMessage], _tools: &[serde_json::Value]) -> AppResult<AiMessage> {
            Ok(AiMessage {
                role: "assistant".into(),
                content: String::new(),
                tool_calls: Some(vec![AiToolCall {
                    function: AiToolCallFunction {
                        name: "submit_extraction".into(),
                        arguments: self.tool_args.clone(),
                    },
                }]),
            })
        }
        async fn chat_stream(
            &self,
            _messages: Vec<AiMessage>,
            _on_token: Box<dyn FnMut(String) -> bool + Send>,
        ) -> AppResult<ChatStreamResult> {
            unimplemented!("not used in lens tests")
        }
        fn capabilities(&self) -> BackendCapabilities {
            BackendCapabilities {
                tools: true,
                streaming: false,
                embeddings: false,
            }
        }
    }

    fn insert_account(db: &Database, id: &str, email: &str) {
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at)
                 VALUES (?1, 'gmail', ?2, 'Test', 0)",
                rusqlite::params![id, email],
            )
            .expect("insert account");
    }

    /// Insert an email with full FTS-searchable fields, mirroring what the
    /// Gmail sync writes. Both `emails` and `emails_fts` are populated so the
    /// scope evaluator's FTS5 query branch works.
    #[allow(clippy::too_many_arguments)]
    fn insert_invoice_email(
        db: &Database,
        id: &str,
        account_id: &str,
        sender_name: &str,
        sender_email: &str,
        subject: &str,
        body: &str,
        mailbox: &str,
        category: &str,
        ts: i64,
    ) {
        let sender_domain = sender_email
            .rsplit_once('@')
            .map(|(_, d)| d.to_lowercase())
            .unwrap_or_default();
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
                 VALUES (?1, 'gmail', ?1, 'Test', 0)",
            rusqlite::params![account_id],
        )
        .expect("seed account");
        conn.execute(
            "INSERT INTO emails
                     (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                      recipients_json, cc_json, snippet, timestamp, is_read, category, mailbox, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '[]', '[]', ?8, ?9, 0, ?10, ?11, ?9)",
            rusqlite::params![
                id,
                account_id,
                format!("t-{id}"),
                subject,
                sender_name,
                sender_email,
                sender_domain,
                body.chars().take(100).collect::<String>(),
                ts,
                category,
                mailbox,
            ],
        )
        .expect("insert email");
        conn.execute(
            "INSERT INTO email_bodies (email_id, body) VALUES (?1, ?2)",
            rusqlite::params![id, body],
        )
        .expect("insert email body");
        // Mirror the sync's FTS insert. emails_fts is the FTS5 virtual table.
        conn.execute(
            "INSERT INTO emails_fts(email_id, subject, sender, body) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![id, subject, sender_name, body],
        )
        .expect("insert fts");
    }

    fn invoices_lens_input(account_id: &str) -> CreateLensInput {
        // The scope mirrors what a corrected version of the user's UI config
        // would send: account = gmail, inbox only, Primary+Updates, inbound,
        // last 30 days, and the FTS query (with straight quotes only).
        let scope = LensScope {
            account_ids: Some(vec![account_id.into()]),
            mailboxes: Some(vec!["inbox".into()]),
            categories: Some(vec!["Primary".into(), "Updates".into()]),
            direction: Some(Direction::Inbound),
            date_range: Some(DateRange {
                last_days: Some(30),
                from: None,
                to: None,
            }),
            query: Some("invoice OR receipt OR \"amount due\" OR factura".into()),
            ..Default::default()
        };
        let schema = LensSchema {
            columns: vec![
                LensColumn {
                    key: "vendor".into(),
                    label: "Vendor".into(),
                    column_type: LensColumnType::String,
                    description: "Vendor name".into(),
                    enum_values: None,
                    required: true,
                    is_unique_key: false,
                },
                LensColumn {
                    key: "amount".into(),
                    label: "Amount".into(),
                    column_type: LensColumnType::Currency,
                    description: "Total due".into(),
                    enum_values: None,
                    required: true,
                    is_unique_key: false,
                },
                LensColumn {
                    key: "invoice_number".into(),
                    label: "Invoice #".into(),
                    column_type: LensColumnType::String,
                    description: "Invoice number".into(),
                    enum_values: None,
                    required: false,
                    is_unique_key: true,
                },
                LensColumn {
                    key: "status".into(),
                    label: "Status".into(),
                    column_type: LensColumnType::Enum,
                    description: "Status".into(),
                    enum_values: Some(vec!["unpaid".into(), "paid".into(), "overdue".into(), "unknown".into()]),
                    required: true,
                    is_unique_key: false,
                },
            ],
        };
        CreateLensInput {
            name: "Invoices received".into(),
            icon: Some("🧾".into()),
            template_key: Some("invoices_received".into()),
            account_id: None,
            scope,
            schema,
            prompt_text: "Extract invoice fields.".into(),
            model_provider: None,
            model_name: None,
        }
    }

    /// Full happy path: scope matches the invoice email, mock provider returns
    /// schema-valid tool args, `extract_one` persists a `lens_rows` row, and
    /// `get_lens_rows` returns it with the fields exposed under `data`.
    #[tokio::test]
    async fn extracts_and_persists_invoice_row() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        let acct = "acct1";
        insert_account(&db, acct, "alex@northwindlabs.io");

        // Real invoice-like email — Spanish "factura" so the FTS query hits.
        let now = now_secs();
        let email_id = "19e3f60ef87746cc";
        insert_invoice_email(
            &db,
            email_id,
            acct,
            "Impact Hub Madrid Barceló",
            "madrid.barcelo@impacthub.net",
            "Tu factura de marzo",
            "Hola, adjuntamos tu factura número INV-2026-0142 por un importe de 145,00 EUR. \
             El pago vence el 2026-04-15.",
            "inbox",
            "Primary",
            now - 86_400, // yesterday — well within 30 day window
        );

        // Sanity: scope alone should pick the email up. If this fails, the
        // user's filter has nothing to extract from — diagnose before going
        // further.
        let lens = db.create_lens(&invoices_lens_input(acct)).expect("create lens");
        let picks = scope::evaluate(&db, &lens.scope).expect("scope eval");
        assert!(
            picks.iter().any(|p| p == email_id),
            "scope did not match email_id={email_id}; got {picks:?}"
        );

        // Mock the AI: return a fully-populated, schema-valid tool_call.
        let provider = Arc::new(MockProvider {
            tool_args: serde_json::json!({
                "vendor": "Impact Hub Madrid",
                "amount": { "amount": 145.0, "currency": "EUR" },
                "invoice_number": "INV-2026-0142",
                "status": "unpaid",
            }),
        });

        // Run the full backfill: this also exercises the run-lifecycle
        // bookkeeping (lens_runs insert, processed/succeeded counters,
        // finish_lens_run).
        backfill_lens(db.clone(), provider.clone(), lens.id.clone(), None, None)
            .await
            .expect("backfill");

        // Row must exist with status=ok and the mocked data.
        let page = db.get_lens_rows(&lens.id, None, 50, 0).expect("get lens rows");
        assert_eq!(page.rows.len(), 1, "expected exactly one row");
        let row = &page.rows[0];
        assert_eq!(row.email_id, email_id);
        assert_eq!(row.status, "ok");
        assert_eq!(row.data["vendor"], "Impact Hub Madrid");
        assert_eq!(row.data["amount"]["amount"], 145.0);
        assert_eq!(row.data["amount"]["currency"], "EUR");
        assert_eq!(row.data["invoice_number"], "INV-2026-0142");
        assert_eq!(row.data["status"], "unpaid");

        // Run history reflects 1 processed / 1 succeeded / 0 failed.
        let runs = db.list_lens_runs(&lens.id, 5).expect("list runs");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, "complete");
        assert_eq!(runs[0].succeeded, 1);
        assert_eq!(runs[0].failed, 0);
    }

    /// Two row re-extracts clicked in a row count in one run: the header
    /// reads 0/2, then 1/2, and the run ends with the second row.
    #[tokio::test]
    async fn row_reextracts_clicked_together_count_in_one_run() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        insert_account(&db, "acct1", "me@example.com");
        let now = now_secs();
        for id in ["inv-a", "inv-b"] {
            insert_invoice_email(
                &db,
                id,
                "acct1",
                "Example Cloud",
                "billing@cloud.example",
                "Your invoice",
                "Invoice EC-1 for 87.40 USD.",
                "inbox",
                "Primary",
                now - 86_400,
            );
        }
        let lens = db.create_lens(&invoices_lens_input("acct1")).expect("create lens");
        let provider = Arc::new(MockProvider {
            tool_args: serde_json::json!({
                "vendor": "Example Cloud",
                "amount": { "amount": 87.4, "currency": "USD" },
                "invoice_number": "EC-1",
                "status": "unpaid",
            }),
        });
        let run = db.enqueue_single_lens_run(&lens.id).expect("first click");
        db.enqueue_single_lens_run(&lens.id).expect("second click");

        reextract_row(
            db.clone(),
            provider.clone(),
            lens.id.clone(),
            "inv-a".into(),
            run.clone(),
            None,
        )
        .await
        .expect("first row");
        let (_, _, processed, total, _, _) = db.current_lens_run(&lens.id).expect("read").expect("running");
        assert_eq!((processed, total), (1, 2));
        reextract_row(db.clone(), provider, lens.id.clone(), "inv-b".into(), run, None)
            .await
            .expect("second row");

        let runs = db.list_lens_runs(&lens.id, 5).expect("list runs");
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].status.as_str(), runs[0].succeeded), ("complete", 2));
    }

    /// Cancelling a run of row re-extracts stops the rows still queued: they
    /// call no model, and the cancelled run keeps its counts.
    #[tokio::test]
    async fn a_row_queued_in_a_cancelled_run_is_not_re_extracted() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        insert_account(&db, "acct1", "me@example.com");
        insert_invoice_email(
            &db,
            "inv-a",
            "acct1",
            "Example Cloud",
            "billing@cloud.example",
            "Your invoice",
            "Invoice EC-1 for 87.40 USD.",
            "inbox",
            "Primary",
            now_secs() - 86_400,
        );
        let lens = db.create_lens(&invoices_lens_input("acct1")).expect("create lens");
        let provider = Arc::new(MockProvider {
            tool_args: serde_json::json!({ "vendor": "Example Cloud", "invoice_number": "EC-1" }),
        });
        let run = db.enqueue_single_lens_run(&lens.id).expect("click");
        db.force_cancel_running_lens_runs(&lens.id).expect("cancel");

        reextract_row(db.clone(), provider, lens.id.clone(), "inv-a".into(), run, None)
            .await
            .expect("skipped");

        let extracted: i64 = db
            .reader()
            .query_row("SELECT COUNT(*) FROM lens_rows WHERE email_id = 'inv-a'", [], |r| {
                r.get(0)
            })
            .expect("count rows");
        assert_eq!(extracted, 0);
        let runs = db.list_lens_runs(&lens.id, 5).expect("list runs");
        assert_eq!((runs[0].status.as_str(), runs[0].processed), ("cancelled", 0));
    }

    /// Adding a column after a first backfill makes the existing rows stale;
    /// the next backfill must re-extract them so the new column gets filled,
    /// keeping the user's manual overrides.
    #[tokio::test]
    async fn backfill_after_adding_a_column_fills_it_for_already_extracted_emails() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        let acct = "acct1";
        insert_account(&db, acct, "owner@example.com");
        let email_id = "e1";
        insert_invoice_email(
            &db,
            email_id,
            acct,
            "Example Supplies",
            "billing@example.com",
            "Your invoice",
            "Invoice INV-1 for 10,00 EUR, due 2026-04-15.",
            "inbox",
            "Primary",
            now_secs() - 60,
        );
        let lens = db.create_lens(&invoices_lens_input(acct)).expect("create lens");
        let first = Arc::new(MockProvider {
            tool_args: serde_json::json!({
                "vendor": "Example Supplies",
                "amount": { "amount": 10.0, "currency": "EUR" },
                "status": "unpaid",
            }),
        });
        backfill_lens(db.clone(), first, lens.id.clone(), None, None)
            .await
            .expect("first backfill");
        db.set_lens_row_override(&lens.id, email_id, &serde_json::json!({ "status": "paid" }))
            .expect("override");

        let mut schema = lens.schema.clone();
        schema.columns.push(LensColumn {
            key: "due_date".into(),
            label: "Due date".into(),
            column_type: LensColumnType::String,
            description: "Payment due date".into(),
            enum_values: None,
            required: false,
            is_unique_key: false,
        });
        db.update_lens(
            &lens.id,
            &UpdateLensInput {
                schema: Some(schema),
                ..Default::default()
            },
        )
        .expect("add column");

        let second = Arc::new(MockProvider {
            tool_args: serde_json::json!({
                "vendor": "Example Supplies",
                "amount": { "amount": 10.0, "currency": "EUR" },
                "status": "unpaid",
                "due_date": "2026-04-15",
            }),
        });
        backfill_lens(db.clone(), second, lens.id.clone(), None, None)
            .await
            .expect("second backfill");

        let rows = db.get_lens_rows(&lens.id, None, 50, 0).expect("rows").rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].data["due_date"], "2026-04-15");
        assert_eq!(rows[0].data["status"], "paid", "manual override must survive");
        assert_eq!(db.count_stale_rows(&lens.id).expect("stale"), 0);
    }

    /// A run stopped from the queue (the provider is about to change) ends
    /// like one the user cancelled: no model call, and a `cancelled` run row
    /// instead of one left `running`.
    #[tokio::test]
    async fn a_run_stopped_from_the_queue_ends_cancelled_without_calling_the_model() {
        use crate::services::task_queue::run_cancelled;
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        let acct = "acct1";
        insert_account(&db, acct, "owner@example.com");
        let email_id = "19e3f60ef87746cc";
        insert_invoice_email(
            &db,
            email_id,
            acct,
            "Example Supplies",
            "billing@example.com",
            "Tu factura de marzo",
            "Hola, adjuntamos tu factura número INV-2026-0142 por un importe de 145,00 EUR.",
            "inbox",
            "Primary",
            now_secs() - 86_400,
        );
        let lens = db.create_lens(&invoices_lens_input(acct)).expect("create lens");
        let provider = Arc::new(MockProvider {
            tool_args: serde_json::json!({
                "vendor": "Example Supplies",
                "amount": { "amount": 145.0, "currency": "EUR" },
                "invoice_number": "INV-2026-0142",
                "status": "unpaid",
            }),
        });

        run_cancelled(backfill_lens(db.clone(), provider.clone(), lens.id.clone(), None, None))
            .await
            .expect("backfill");
        let synced = run_cancelled(on_emails_synced(
            db.clone(),
            provider.clone(),
            &[email_id.to_string()],
            None,
        ))
        .await
        .expect("incremental");

        assert_eq!(synced, 0);
        assert!(db.get_lens_rows(&lens.id, None, 50, 0).expect("rows").rows.is_empty());
        let runs = db.list_lens_runs(&lens.id, 5).expect("list runs");
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, "cancelled");
    }

    /// The sync hook must select exactly what `scope::evaluate` selects. When
    /// `last_days` is set the evaluator ignores `from`/`to`; the hook used to
    /// apply both and silently skipped emails the backfill would extract.
    #[tokio::test]
    async fn on_emails_synced_matches_scope_evaluate_on_last_days_with_stale_to() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        let acct = "acct1";
        insert_account(&db, acct, "owner@example.com");
        let email_id = "e1";
        insert_invoice_email(
            &db,
            email_id,
            acct,
            "Vendor",
            "billing@example.com",
            "Your invoice",
            "Invoice INV-1 for 10,00 EUR.",
            "inbox",
            "Primary",
            now_secs() - 60,
        );
        let mut input = invoices_lens_input(acct);
        input.scope.date_range = Some(DateRange {
            last_days: Some(30),
            from: None,
            to: Some(1),
        });
        let lens = db.create_lens(&input).expect("create lens");
        let picks = scope::evaluate(&db, &lens.scope).expect("scope eval");
        assert_eq!(picks, vec![email_id.to_string()]);

        let provider = Arc::new(MockProvider {
            tool_args: serde_json::json!({
                "vendor": "Vendor",
                "amount": { "amount": 10.0, "currency": "EUR" },
                "status": "unpaid",
            }),
        });
        let total = on_emails_synced(db.clone(), provider, &[email_id.to_string()], None)
            .await
            .expect("hook");
        assert_eq!(total, 1, "hook must agree with scope::evaluate");
    }

    /// One Lens whose scope fails to evaluate must not stop incremental
    /// extraction for the other Lenses on the same sync.
    #[tokio::test]
    async fn on_emails_synced_isolates_a_lens_whose_scope_fails() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        let acct = "acct1";
        insert_account(&db, acct, "owner@example.com");
        let email_id = "e1";
        insert_invoice_email(
            &db,
            email_id,
            acct,
            "Vendor",
            "billing@example.com",
            "Your invoice",
            "Invoice INV-1 for 10,00 EUR.",
            "inbox",
            "Primary",
            now_secs() - 60,
        );

        // Lens A (evaluated first) uses the FTS branch; Lens B does not.
        let broken = db.create_lens(&invoices_lens_input(acct)).expect("create lens A");
        let mut plain_input = invoices_lens_input(acct);
        plain_input.name = "Plain".into();
        plain_input.scope.query = None;
        let plain = db.create_lens(&plain_input).expect("create lens B");
        // Make Lens A's scope evaluation fail at the DB layer.
        db.connection()
            .execute_batch("DROP TABLE emails_fts")
            .expect("drop fts");

        let provider = Arc::new(MockProvider {
            tool_args: serde_json::json!({
                "vendor": "Vendor",
                "amount": { "amount": 10.0, "currency": "EUR" },
                "status": "unpaid",
            }),
        });
        let total = on_emails_synced(db.clone(), provider, &[email_id.to_string()], None)
            .await
            .expect("a failing Lens must not fail the whole hook");

        assert_eq!(total, 1);
        assert_eq!(db.get_lens_rows(&plain.id, None, 50, 0).expect("rows B").rows.len(), 1);
        assert!(db
            .get_lens_rows(&broken.id, None, 50, 0)
            .expect("rows A")
            .rows
            .is_empty());
    }

    /// Reproduces the user's mis-configuration: they put a full email address
    /// in the `senderDomains` field. The scope evaluator does exact-match on
    /// the email's denormalized `sender_domain` (here `impacthub.net`), so
    /// the filter rejects everything and zero rows are extracted. This test
    /// pins that behavior so the UI / docs guidance stays honest.
    #[tokio::test]
    async fn sender_domain_field_with_full_email_yields_no_matches() {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        let acct = "acct1";
        insert_account(&db, acct, "alex@northwindlabs.io");

        let now = now_secs();
        let email_id = "19e3f60ef87746cc";
        insert_invoice_email(
            &db,
            email_id,
            acct,
            "Impact Hub",
            "madrid.barcelo@impacthub.net",
            "Tu factura de marzo",
            "Factura INV-2026-0142 importe 145,00 EUR.",
            "inbox",
            "Primary",
            now - 86_400,
        );

        let mut input = invoices_lens_input(acct);
        // The user's exact mistake: a full email in senderDomains.
        input.scope.sender_domains = Some(vec!["madrid.barcelo@impacthub.net".into()]);

        let lens = db.create_lens(&input).expect("create lens");
        let picks = scope::evaluate(&db, &lens.scope).expect("scope eval");
        assert!(
            picks.is_empty(),
            "domain field with a full email should NOT match (sender_domain is 'impacthub.net'); got {picks:?}"
        );

        // And the correct configuration — same value moved to senderEmails —
        // should match.
        let mut fixed = invoices_lens_input(acct);
        fixed.name = "Invoices received fixed".into();
        fixed.scope.sender_emails = Some(vec!["madrid.barcelo@impacthub.net".into()]);
        let lens2 = db.create_lens(&fixed).expect("create lens (fixed)");
        let picks2 = scope::evaluate(&db, &lens2.scope).expect("scope eval (fixed)");
        assert!(
            picks2.iter().any(|p| p == email_id),
            "senderEmails with the full address should match the email"
        );
    }
}
