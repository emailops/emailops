// Per-case runner.
//
// Creates a fresh conversation in the (copied, throwaway) DB, inserts user and
// assistant message rows, invokes `services::chat::run_chat_turn`, and reads
// back the final assistant row + trace + auto-derived title.
//
// Cases that declare `as_of:` pin the global `services::clock` to a fixed
// instant around `run_chat_turn` so time-dependent prompts (e.g. "summarize
// today's emails") resolve deterministically against a static fixture. This
// uses the global clock registry, so eval cases must be driven sequentially —
// concurrent cases would race the swap. The current CLI/runner drivers loop
// over cases serially, which keeps that invariant trivially satisfied.

use std::sync::Arc;
use std::time::Instant;

use chrono::NaiveDate;

use crate::db::Database;
use crate::evals::case_loader::{AsOf, EvalCase};
use crate::evals::{EvalError, EvalResult};
use crate::models::{ChatConversation, ChatMessage, ChatTrace};
use crate::services::chat;
use crate::services::chat::{smart_body_slice, MAX_SOURCE_BODY_CHARS};
use crate::services::clock::{Clock, FixedClock, SystemClock};
use crate::util::html::strip_html_for_fts;

/// Resolve a case's `as_of` directive to the unix-seconds the harness should
/// install on the global clock, or `Ok(None)` when the case opted out (leave
/// the system clock alone).
///
/// `AsOf::Date(d)` anchors to midnight UTC of `d`.
///
/// `AsOf::Latest` reads `MAX(timestamp)` from the account's inbox **filtered
/// to the same Gmail categories the chat will see at retrieval time**
/// (`DEFAULT_RAG_CATEGORIES` — typically `["primary"]`). Without that filter,
/// pinning "today" to the newest email overall can land on an `updates` or
/// `social` mail that `search_emails` then refuses to surface because the
/// chat turn is scoped to primary — yielding the exact "no emails for today"
/// regression the demo case is meant to prevent. An empty `categories` slice
/// means "no category filter", which preserves the unscoped MAX semantics.
///
/// If no email in scope exists for the account we fail loudly instead of
/// silently falling back to the system clock — a `Latest` directive against
/// an empty inbox-in-scope is almost certainly an environment setup bug.
fn resolve_as_of(
    db: &Database,
    account_id: &str,
    categories: &[String],
    as_of: Option<&AsOf>,
) -> EvalResult<Option<i64>> {
    match as_of {
        None => Ok(None),
        Some(AsOf::Date(d)) => Ok(Some(date_midnight_utc_secs(*d))),
        Some(AsOf::Latest) => {
            let conn = db.reader();
            let max: Option<i64> = if categories.is_empty() {
                conn.query_row(
                    "SELECT MAX(timestamp) FROM emails WHERE account_id = ?1 AND is_deleted = 0",
                    rusqlite::params![account_id],
                    |row| row.get::<_, Option<i64>>(0),
                )?
            } else {
                // Build `category IN (?, ?, …)` dynamically so the scope tracks
                // whatever the chat turn will pass at retrieval time.
                let placeholders = (0..categories.len())
                    .map(|i| format!("?{}", i + 2))
                    .collect::<Vec<_>>()
                    .join(",");
                let sql = format!(
                    "SELECT MAX(timestamp) FROM emails \
                     WHERE account_id = ?1 AND is_deleted = 0 AND category IN ({placeholders})"
                );
                let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(1 + categories.len());
                params.push(&account_id);
                for c in categories {
                    params.push(c);
                }
                conn.query_row(&sql, params.as_slice(), |row| row.get::<_, Option<i64>>(0))?
            };
            match max {
                Some(secs) => Ok(Some(secs)),
                None => Err(EvalError::Config(format!(
                    "as_of=latest requested but no emails found for account {account_id} in categories {categories:?} — ensure the fixture is seeded before running the case"
                ))),
            }
        }
    }
}

fn date_midnight_utc_secs(d: NaiveDate) -> i64 {
    d.and_hms_opt(0, 0, 0)
        .map(|dt| dt.and_utc().timestamp())
        // Out-of-range dates are caught by NaiveDate's own range; this branch
        // exists so the helper stays infallible without an .expect().
        .unwrap_or(0)
}

/// RAII guard: installs `pinned` on the global clock at construction and
/// restores `SystemClock` on drop, so a panic or early-return inside the
/// chat turn cannot leave the registry pointing at a stale FixedClock.
struct ClockGuard;

impl ClockGuard {
    fn install(pinned_secs: i64) -> Self {
        crate::services::clock::install(Arc::new(FixedClock::new(pinned_secs)) as Arc<dyn Clock>);
        Self
    }
}

impl Drop for ClockGuard {
    fn drop(&mut self) {
        crate::services::clock::install(Arc::new(SystemClock));
    }
}

/// RAII guard: pins the embedded model's context window for one case and puts
/// back whatever was pinned before (a run-wide `--n-ctx`, or nothing) on drop.
struct NCtxGuard(u32);

impl NCtxGuard {
    fn install(n_ctx: u32) -> Self {
        Self(crate::services::ai::pin_run_n_ctx(n_ctx))
    }
}

impl Drop for NCtxGuard {
    fn drop(&mut self) {
        crate::services::ai::pin_run_n_ctx(self.0);
    }
}

/// RAII guard: runs one case in a UI language. Sets `ui_language`, clears the
/// AI output overrides so the reply follows the UI, and puts all three back
/// on drop — the demo DB is shared, and the next case must find it as it was.
struct UiLanguageGuard {
    db: Arc<Database>,
    saved: Vec<(&'static str, Option<String>)>,
}

impl UiLanguageGuard {
    const KEYS: [&'static str; 3] = [
        crate::services::i18n::PREF_UI_LANGUAGE,
        crate::services::i18n::PREF_AI_OUTPUT_LANGUAGE_LEGACY,
        crate::services::i18n::PREF_AI_OUTPUT_LANGUAGE_V2,
    ];

    fn install(db: &Arc<Database>, language: &str) -> EvalResult<Self> {
        let mut saved = Vec::with_capacity(Self::KEYS.len());
        for key in Self::KEYS {
            saved.push((key, db.get_preference(key)?));
        }
        let guard = Self { db: db.clone(), saved };
        db.set_preference(crate::services::i18n::PREF_UI_LANGUAGE, language)?;
        db.delete_preference(crate::services::i18n::PREF_AI_OUTPUT_LANGUAGE_LEGACY)?;
        db.delete_preference(crate::services::i18n::PREF_AI_OUTPUT_LANGUAGE_V2)?;
        Ok(guard)
    }
}

impl Drop for UiLanguageGuard {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            let restored = match value {
                Some(v) => self.db.set_preference(key, v),
                None => self.db.delete_preference(key),
            };
            if let Err(e) = restored {
                eprintln!("[eval] could not restore preference {key}: {e}");
            }
        }
    }
}

/// Outcome of running one eval case end to end.
pub struct CaseOutcome {
    pub conversation_id: String,
    pub conversation_title: String,
    pub assistant_message_id: String,
    pub assistant_content: String,
    pub assistant_trace: Option<ChatTrace>,
    pub assistant_token_count: Option<i32>,
    pub assistant_latency_ms: Option<i64>,
    /// Wall-clock time inside the harness (turn dispatch + DB readback).
    pub wall_elapsed_ms: i64,
    pub sources_used: Vec<SourceSummary>,
    /// Text of what the turn ran against — the bound thread (`thread_id`),
    /// the open PDF (its whole text) or the open email (`ambient_thread_id`).
    /// It is the answer's grounding when the case used neither RAG sources nor
    /// tools, so the judge and the report get it too.
    pub open_thread: Option<String>,
    /// The guide sections the turn's help lookup served, as
    /// `"<Page › Heading>\n<content>"` — the grounding of an answer about the
    /// app, which the judge must see like any other source.
    pub help_sections: Vec<String>,
    /// The `<memory>…</memory>` header the turn prepended to the user
    /// message — grounding for an answer taken from memory, which the judge
    /// must see like any other source.
    pub memory: Option<String>,
}

/// Cut the `<memory>…</memory>` header out of the user message as it was
/// prompted (`ChatMessage::prompt_content`). `None` when the turn had none.
pub(crate) fn memory_block(prompted: &str) -> Option<String> {
    const CLOSE: &str = "</memory>";
    let start = prompted.find("<memory>")?;
    let end = prompted[start..].find(CLOSE)? + start + CLOSE.len();
    Some(prompted[start..end].to_string())
}

/// Lightweight view of a `ChatMessageSource` for the report.
#[derive(Debug, Clone)]
pub struct SourceSummary {
    pub citation_number: i32,
    pub email_id: String,
    pub subject: String,
    pub sender: String,
    pub sender_email: String,
    pub relevance_score: Option<f32>,
    /// The exact body snippet that was fed to the model (post HTML-strip, smart-sliced).
    pub body_snippet: String,
}

/// What the user had open for a turn, which the judge gets as grounding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenGrounding<'a> {
    /// A thread id: the bound thread or the open email.
    Thread(&'a str),
    /// The attachment id of the open PDF.
    Document(&'a str),
}

/// Pure: what the turn ran against, in the precedence the chat uses — the
/// thread the conversation is bound to, then the open PDF, then the open
/// email.
pub fn plan_open_grounding<'a>(
    bound_thread: Option<&'a str>,
    attachment_id: Option<&'a str>,
    ambient_thread: Option<&'a str>,
) -> Option<OpenGrounding<'a>> {
    bound_thread
        .map(OpenGrounding::Thread)
        .or(attachment_id.map(OpenGrounding::Document))
        .or(ambient_thread.map(OpenGrounding::Thread))
}

/// How a case names the thread it binds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadRef<'a> {
    /// A literal `thread_id`. Only safe for fixtures whose ids are stable.
    Id(&'a str),
    /// A subject to look the thread up by. Preferred for the demo DB, whose
    /// thread ids are drawn at random on every `make demo-db`.
    Subject(&'a str),
    /// The case binds no thread.
    None,
}

/// Pure: decide how a case names its thread. Rejects a case that sets both,
/// rather than picking one — two sources of truth that can disagree would let
/// a case quietly test something other than what it reads like.
pub fn plan_thread_ref<'a>(id: Option<&'a str>, subject: Option<&'a str>) -> EvalResult<ThreadRef<'a>> {
    match (id, subject) {
        (Some(_), Some(_)) => Err(EvalError::Config(
            "set thread_id or thread_subject, not both — they can disagree".into(),
        )),
        (Some(id), None) => Ok(ThreadRef::Id(id)),
        (None, Some(subject)) => Ok(ThreadRef::Subject(subject)),
        (None, None) => Ok(ThreadRef::None),
    }
}

/// Turn a [`ThreadRef`] into a concrete thread id, looking a subject up in
/// `account_id`'s mailbox.
///
/// Fails loudly on no match and on several matches. Silence is exactly how the
/// hardcoded ids rotted: the case still ran, bound to nothing, and reported a
/// generic answer failure instead of "your fixture moved".
pub fn resolve_thread_ref(db: &Database, account_id: &str, thread: ThreadRef<'_>) -> EvalResult<Option<String>> {
    let subject = match thread {
        ThreadRef::None => return Ok(None),
        ThreadRef::Id(id) => return Ok(Some(id.to_string())),
        ThreadRef::Subject(s) => s,
    };

    let conn = db.reader();
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT thread_id FROM emails
             WHERE account_id = ?1 AND subject = ?2 AND is_deleted = 0",
        )
        .map_err(|e| EvalError::Config(format!("thread lookup failed: {e}")))?;
    let ids: Vec<String> = stmt
        .query_map(rusqlite::params![account_id, subject], |row| row.get(0))
        .map_err(|e| EvalError::Config(format!("thread lookup failed: {e}")))?
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| EvalError::Config(format!("thread lookup failed: {e}")))?;

    match ids.len() {
        1 => Ok(Some(ids[0].clone())),
        0 => Err(EvalError::Config(format!(
            "no thread in account '{account_id}' has subject '{subject}' — \
             the fixture moved or the demo DB was regenerated"
        ))),
        n => Err(EvalError::Config(format!(
            "subject '{subject}' matches {n} threads in account '{account_id}' — \
             make it unique, or pin thread_id"
        ))),
    }
}

/// A case's `ambient_draft` as the chat panel would send it. A reply answers
/// the newest email of the thread its `reply_to_subject` names. Checked like
/// the app's draft, so a case cannot exercise a draft the app would refuse.
pub fn resolve_case_draft(
    db: &Database,
    account_id: &str,
    draft: &crate::evals::case_loader::DraftCase,
) -> EvalResult<crate::models::ChatDraftContext> {
    let reply_to_email_id = match draft.reply_to_subject.as_deref() {
        Some(subject) => {
            let thread = resolve_thread_ref(db, account_id, ThreadRef::Subject(subject))?
                .ok_or_else(|| EvalError::Config(format!("ambient_draft: no thread '{subject}'")))?;
            let newest: String = db
                .reader()
                .query_row(
                    "SELECT id FROM emails WHERE account_id = ?1 AND thread_id = ?2 AND is_deleted = 0
                     ORDER BY timestamp DESC LIMIT 1",
                    rusqlite::params![account_id, thread],
                    |row| row.get(0),
                )
                .map_err(|e| EvalError::Config(format!("ambient_draft: newest email of '{subject}': {e}")))?;
            Some(newest)
        }
        None => None,
    };
    let context = crate::models::ChatDraftContext {
        kind: draft.kind,
        subject: draft.subject.clone(),
        to: draft.to.clone(),
        cc: draft.cc.clone(),
        body: draft.body.clone(),
        reply_to_email_id,
    };
    context
        .validate()
        .map_err(|e| EvalError::Config(format!("ambient_draft: {e}")))?;
    Ok(context)
}

/// Run a single case against `services::chat::run_chat_turn`.
///
/// Returns `Err` only on infrastructure-level failures (DB unavailable,
/// assistant row missing, etc). LLM-side failures are captured inside the
/// assistant content / trace and reported as-is.
pub async fn run_case(db: Arc<Database>, account_id: &str, model: &str, case: &EvalCase) -> EvalResult<CaseOutcome> {
    let start = Instant::now();

    // Category scope the chat turn will use at retrieval time — computed up
    // front so `resolve_as_of` can apply the same filter when resolving
    // `AsOf::Latest`. Same `chat.default_categories` preference the app and
    // the CLI honour, so an eval searches the slice the user would.
    let categories: Vec<String> = crate::services::chat::default_categories(&db);

    // Cases name accounts the way humans do; the grounding lookup keys on the
    // account *id*. `account:` already accepts either form (see
    // `runner.rs`'s per-case override), so `ambient_account:` must too —
    // passing an email straight through silently finds no thread and the turn
    // falls back to retrieval, i.e. it reproduces the very bug the case exists
    // to catch and looks like a product regression.
    fn resolve_ambient_account(db: &Database, hint: Option<&str>) -> Option<String> {
        let hint = hint.map(str::trim).filter(|h| !h.is_empty())?;
        let resolved = db.list_accounts().ok().and_then(|accounts| {
            accounts
                .into_iter()
                .find(|a| a.id.eq_ignore_ascii_case(hint) || a.email.eq_ignore_ascii_case(hint))
                .map(|a| a.id)
        });
        // Unresolved: hand the raw hint through so the case fails on its own
        // assertions rather than the harness silently dropping the context.
        Some(resolved.unwrap_or_else(|| hint.to_string()))
    }

    // 0. Pin "today" if the case opted in via `as_of:`. The guard restores
    //    `SystemClock` on drop, so a panic or early-return inside the chat
    //    turn cannot leave the global registry pointing at a stale clock.
    let _clock_guard = resolve_as_of(&db, account_id, &categories, case.as_of.as_ref())?.map(ClockGuard::install);
    let _n_ctx_guard = case.n_ctx.map(NCtxGuard::install);
    let _ui_language_guard = case
        .ui_language
        .as_deref()
        .map(|language| UiLanguageGuard::install(&db, language))
        .transpose()?;
    // The case's own skills, removed again when the case ends.
    let _skills_guard =
        crate::evals::skill_fixtures::SkillFixtureGuard::install(&db, &case.skills, &case.bundled_skills)?;
    // The case's own external tools, removed again when the case ends.
    let external_tools =
        crate::evals::external_tool_fixtures::ExternalToolsGuard::install(&db, &case.external_tools).await?;

    // 1. Fresh conversation. Thread-bound cases seed it with the cleaned
    //    thread (role='system' message) so `run_chat_turn` takes the
    //    thread-bound short-circuit; everything else starts as an empty chat
    //    whose title defaults to "New chat" so the auto-title logic triggers.
    let bound_thread = resolve_thread_ref(
        &db,
        account_id,
        plan_thread_ref(case.thread_id.as_deref(), case.thread_subject.as_deref())?,
    )?;
    // Same for the ambient ("open email") thread, resolved under its own
    // account when the case names one.
    let ambient_owner = resolve_ambient_account(&db, case.ambient_account.as_deref());
    let ambient_thread_id = resolve_thread_ref(
        &db,
        ambient_owner.as_deref().unwrap_or(account_id),
        plan_thread_ref(
            case.ambient_thread_id.as_deref(),
            case.ambient_thread_subject.as_deref(),
        )?,
    )?;

    let ambient_attachment_id = match case.ambient_attachment_filename.as_deref() {
        Some(filename) => Some(
            db.find_attachment_meta_id(ambient_owner.as_deref().unwrap_or(account_id), filename)?
                .ok_or_else(|| EvalError::Config(format!("case {}: no attachment named {filename}", case.id)))?,
        ),
        None => None,
    };

    let ambient_draft = case
        .ambient_draft
        .as_ref()
        .map(|d| resolve_case_draft(&db, ambient_owner.as_deref().unwrap_or(account_id), d))
        .transpose()?;

    let conv: ChatConversation = match bound_thread.as_deref() {
        Some(thread_id) => crate::services::chat::create_conversation_with_thread(&db, account_id, thread_id)?,
        None => db.create_chat_conversation(account_id, "New chat")?,
    };

    // 2–4. One turn per question: the case's earlier questions first, then
    //    the one under evaluation. Each turn mirrors the production command
    //    flow — user + empty assistant rows, then the conversation's recent
    //    turns minus those two as history (the service re-adds the question
    //    as the final message itself). Errors here are service-level (e.g.
    //    Ollama unreachable), so we wrap them into EvalError but do not
    //    swallow — the runner decides whether that aborts the whole suite.
    let mut user_msg: Option<ChatMessage> = None;
    let mut assistant_msg: Option<ChatMessage> = None;
    for question in case
        .previous_questions
        .iter()
        .map(String::as_str)
        .chain([case.question.as_str()])
    {
        let user: ChatMessage = db.insert_chat_message(&conv.id, "user", question, None)?;
        let assistant: ChatMessage = db.insert_chat_message(&conv.id, "assistant", "", Some(model))?;
        let mut history = db.get_recent_chat_turns(&conv.id, 20)?;
        history.retain(|m| m.id != assistant.id && m.id != user.id);

        // run_chat_turn takes an injected ToolRegistry so production code can
        // hold a single Arc on AppState. Evals don't share state with the
        // running app, so build a fresh default registry per turn.
        let base = std::sync::Arc::new(crate::services::chat::tools::default_registry());
        let registry = match &external_tools {
            Some(guard) => guard.registry(base),
            None => base,
        };
        chat::run_chat_turn(
            db.clone(),
            registry,
            conv.id.clone(),
            user.id.clone(),
            assistant.id.clone(),
            account_id.to_string(),
            question.to_string(),
            model.to_string(),
            history,
            categories.clone(),
            // A case may set `ambient_thread_id` to reproduce the chat panel's
            // context chip, including the cross-account shape where the thread
            // belongs to an account other than the one the chat runs on. Nothing
            // else: a headless case has no view on screen and never retries.
            chat::TurnContext {
                ambient_thread_id: ambient_thread_id.clone(),
                ambient_account_id: ambient_owner.clone(),
                ambient_attachment_id: ambient_attachment_id.clone(),
                research: case.research,
                draft: ambient_draft.clone(),
                composer_open: ambient_draft.is_some(),
                ..Default::default()
            },
        )
        .await?;
        user_msg = Some(user);
        assistant_msg = Some(assistant);
    }
    let (Some(user_msg), Some(assistant_msg)) = (user_msg, assistant_msg) else {
        return Err(EvalError::Config(format!("case {} ran no turn", case.id)));
    };

    let wall_elapsed_ms = start.elapsed().as_millis() as i64;

    // 5. Read back the assistant row (final content + trace + stats + sources).
    let messages = db.get_chat_messages(&conv.id)?;
    let memory = messages
        .iter()
        .find(|m| m.id == user_msg.id)
        .and_then(|m| m.prompt_content.as_deref())
        .and_then(memory_block);
    let assistant = messages.into_iter().find(|m| m.id == assistant_msg.id).ok_or_else(|| {
        EvalError::Config(format!(
            "assistant message {} missing from conversation {}",
            assistant_msg.id, conv.id
        ))
    })?;

    // 6. Re-read the conversation to pick up the auto-derived title.
    let final_title = db
        .get_chat_conversation(&conv.id)?
        .map(|c| c.title)
        .unwrap_or_else(|| "New chat".into());

    let sources_used = assistant
        .sources
        .iter()
        .map(|s| {
            // Re-derive the exact body snippet that was fed to the model so
            // the report can show exactly what context the LLM received for
            // each source. Mirrors the logic in services::chat::build_prompt.
            let raw_body = db.get_email_body(&s.email_id).unwrap_or_default();
            let plain = strip_html_for_fts(&raw_body);
            let snippet = smart_body_slice(&plain, &case.question, MAX_SOURCE_BODY_CHARS);
            SourceSummary {
                citation_number: s.citation_number,
                email_id: s.email_id.clone(),
                subject: s.subject.clone(),
                sender: s.sender.clone(),
                sender_email: s.sender_email.clone(),
                relevance_score: s.relevance_score,
                body_snippet: snippet,
            }
        })
        .collect();

    // What the turn ran against: the thread the conversation is bound to,
    // the open PDF, or the open ("ambient") email under its own account. A
    // PDF read in parts reached the model as notes, so the judge gets the
    // whole text the notes were taken from.
    let open_owner = ambient_owner.as_deref().unwrap_or(account_id);
    let open_thread = match plan_open_grounding(
        bound_thread.as_deref(),
        ambient_attachment_id.as_deref(),
        ambient_thread_id.as_deref(),
    ) {
        Some(OpenGrounding::Thread(thread_id)) => {
            let owner = if bound_thread.is_some() { account_id } else { open_owner };
            Some(crate::services::chat::build_thread_context(&db, owner, thread_id)?.0)
        }
        Some(OpenGrounding::Document(attachment_id)) => {
            let doc = chat::open_document::load_open_document(&db, open_owner, attachment_id).await?;
            Some(chat::open_document::open_document_block(&doc))
        }
        None => None,
    };

    // The trace keeps only the ids of the guide sections the turn served.
    let help_ids: Vec<String> = assistant
        .trace
        .as_ref()
        .and_then(|t| t.help.as_ref())
        .map(|h| h.chunk_ids.clone())
        .unwrap_or_default();
    let help_sections = db
        .get_help_chunks_by_chunk_ids(&help_ids)?
        .into_iter()
        .map(|c| {
            let title = if c.heading == c.page_title {
                c.page_title
            } else {
                format!("{} › {}", c.page_title, c.heading)
            };
            format!("{title}\n{}", c.content)
        })
        .collect();

    Ok(CaseOutcome {
        conversation_id: conv.id,
        conversation_title: final_title,
        assistant_message_id: assistant.id,
        assistant_content: assistant.content,
        assistant_trace: assistant.trace,
        assistant_token_count: assistant.token_count,
        assistant_latency_ms: assistant.latency_ms,
        wall_elapsed_ms,
        sources_used,
        open_thread,
        help_sections,
        memory,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    /// Serialise tests that touch the global clock registry; otherwise the
    /// guard install / restore can race a parallel test reading `now_secs`.
    fn clock_lock() -> std::sync::MutexGuard<'static, ()> {
        static M: std::sync::Mutex<()> = std::sync::Mutex::new(());
        M.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn seed_account(db: &Database, id: &str) {
        db.connection()
            .execute(
                "INSERT INTO accounts (id, provider, email, name, created_at)
                     VALUES (?1, 'gmail', ?1, 'Test', 0)",
                rusqlite::params![id],
            )
            .expect("seed account");
    }

    fn seed_email(db: &Database, account_id: &str, id: &str, timestamp: i64) {
        seed_email_cat(db, account_id, id, timestamp, "primary");
    }

    fn seed_email_cat(db: &Database, account_id: &str, id: &str, timestamp: i64, category: &str) {
        db.connection()
            .execute(
                "INSERT INTO emails (
                    id, account_id, thread_id, subject, sender, sender_email,
                    sender_domain, recipients_json, cc_json, snippet,
                    timestamp, is_read, is_deleted, category, mailbox, raw_json, created_at
                ) VALUES (?1, ?2, ?3, 'Subject', 'Alice', 'alice@ex.com',
                    'ex.com', '[]', '[]', '', ?4, 0, 0, ?5, 'inbox', NULL, ?4)",
                rusqlite::params![id, account_id, format!("th-{id}"), timestamp, category],
            )
            .expect("seed email");
    }

    fn primary_only() -> Vec<String> {
        vec!["primary".to_string()]
    }

    fn seed_email_subject(db: &Database, account_id: &str, id: &str, thread_id: &str, subject: &str) {
        db.connection()
            .execute(
                "INSERT INTO emails (
                    id, account_id, thread_id, subject, sender, sender_email,
                    sender_domain, recipients_json, cc_json, snippet,
                    timestamp, is_read, is_deleted, category, mailbox, raw_json, created_at
                ) VALUES (?1, ?2, ?3, ?4, 'Alice', 'alice@ex.com',
                    'ex.com', '[]', '[]', '', 1000, 0, 0, 'primary', 'inbox', NULL, 1000)",
                rusqlite::params![id, account_id, thread_id, subject],
            )
            .expect("seed email");
    }

    // ── memory_block ──────────────────────────────────────────────────────────

    // ── ambient_draft ─────────────────────────────────────────────────────────

    fn case_draft(reply_to_subject: Option<&str>, body: &str) -> crate::evals::case_loader::DraftCase {
        crate::evals::case_loader::DraftCase {
            kind: if reply_to_subject.is_some() {
                crate::models::DraftKind::Reply
            } else {
                crate::models::DraftKind::New
            },
            subject: "Re: Q3 report".to_string(),
            to: vec!["ana@example.com".to_string()],
            cc: Vec::new(),
            body: body.to_string(),
            reply_to_subject: reply_to_subject.map(str::to_string),
        }
    }

    #[test]
    fn a_reply_draft_answers_the_newest_email_of_the_thread_its_subject_names() {
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct");
        seed_email_subject(&db, "acct", "e1", "th-1", "Q3 report");
        seed_email_subject(&db, "acct", "e2", "th-1", "Re: Q3 report");
        db.connection()
            .execute("UPDATE emails SET timestamp = 2000 WHERE id = 'e2'", [])
            .expect("newer reply");

        let draft =
            resolve_case_draft(&db, "acct", &case_draft(Some("Q3 report"), "The report is attached.")).expect("draft");
        assert_eq!(draft.reply_to_email_id.as_deref(), Some("e2"));
        assert_eq!(draft.body, "The report is attached.");
    }

    #[test]
    fn a_new_email_draft_answers_no_email() {
        let db = Database::new_for_testing().expect("test db");
        let draft = resolve_case_draft(&db, "acct", &case_draft(None, "Hi Ana")).expect("draft");
        assert!(draft.reply_to_email_id.is_none());
    }

    #[test]
    fn a_case_draft_the_app_would_refuse_is_a_config_error() {
        let db = Database::new_for_testing().expect("test db");
        let err = resolve_case_draft(&db, "acct", &case_draft(None, "   ")).expect_err("blank body");
        assert!(matches!(err, EvalError::Config(_)), "{err:?}");
    }

    #[test]
    fn memory_block_is_cut_out_of_the_prompted_user_message() {
        let prompted = "<memory>\nTasks: open=2 overdue=0 due_today=1\n</memory>\n\nEMAILOPS HELP …\n\nwhat is due?";
        assert_eq!(
            memory_block(prompted).as_deref(),
            Some("<memory>\nTasks: open=2 overdue=0 due_today=1\n</memory>")
        );
    }

    #[test]
    fn memory_block_is_none_when_the_turn_had_no_header() {
        assert_eq!(memory_block("what is due?"), None);
        assert_eq!(memory_block("<memory>\nunterminated"), None);
    }

    // ── plan_open_grounding ───────────────────────────────────────────────────

    /// The long-PDF case scored faithfulness 0 with a correct answer: the
    /// judge got no document text, so every figure read as invented.
    #[test]
    fn an_open_pdf_is_the_grounding_the_judge_gets() {
        assert_eq!(
            plan_open_grounding(None, Some("att-1"), Some("th-1")),
            Some(OpenGrounding::Document("att-1"))
        );
    }

    #[test]
    fn a_bound_thread_wins_over_what_is_open() {
        assert_eq!(
            plan_open_grounding(Some("th-b"), Some("att-1"), Some("th-1")),
            Some(OpenGrounding::Thread("th-b"))
        );
    }

    #[test]
    fn an_open_email_is_the_grounding_when_no_pdf_is_open() {
        assert_eq!(
            plan_open_grounding(None, None, Some("th-1")),
            Some(OpenGrounding::Thread("th-1"))
        );
        assert_eq!(plan_open_grounding(None, None, None), None);
    }

    // ── plan_thread_ref ───────────────────────────────────────────────────────

    #[test]
    fn a_case_with_neither_field_binds_no_thread() {
        assert_eq!(plan_thread_ref(None, None).expect("plan"), ThreadRef::None);
    }

    #[test]
    fn a_literal_id_is_used_as_is() {
        assert_eq!(
            plan_thread_ref(Some("th-1"), None).expect("plan"),
            ThreadRef::Id("th-1")
        );
    }

    #[test]
    fn a_subject_is_resolved_against_the_db() {
        assert_eq!(
            plan_thread_ref(None, Some("Hello")).expect("plan"),
            ThreadRef::Subject("Hello")
        );
    }

    #[test]
    fn setting_both_is_rejected_rather_than_silently_preferring_one() {
        // Two sources of truth for the same binding: if they disagree the case
        // would quietly test something other than what it reads like.
        let err = plan_thread_ref(Some("th-1"), Some("Hello")).expect_err("must reject");
        assert!(
            err.to_string().contains("thread_id") && err.to_string().contains("thread_subject"),
            "the error must name both fields, got: {err}"
        );
    }

    // ── resolve_thread_ref ────────────────────────────────────────────────────

    #[test]
    fn a_subject_resolves_to_the_thread_that_carries_it() {
        // The point of the whole mechanism: the demo generator draws thread ids
        // at random, so a case pinned to a literal id dies on the next
        // `make demo-db`. Subjects are authored content and survive.
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct");
        seed_email_subject(&db, "acct", "e1", "th-random-1", "How do I add a new account?");

        let got = resolve_thread_ref(&db, "acct", ThreadRef::Subject("How do I add a new account?")).expect("resolve");
        assert_eq!(got.as_deref(), Some("th-random-1"));
    }

    #[test]
    fn every_email_of_the_thread_resolves_to_one_id() {
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct");
        seed_email_subject(&db, "acct", "e1", "th-1", "Shared subject");
        seed_email_subject(&db, "acct", "e2", "th-1", "Shared subject");

        let got = resolve_thread_ref(&db, "acct", ThreadRef::Subject("Shared subject")).expect("resolve");
        assert_eq!(got.as_deref(), Some("th-1"));
    }

    #[test]
    fn a_subject_matching_nothing_fails_loudly() {
        // Silence here is how the old hardcoded ids rotted: the case still ran
        // and reported a generic failure instead of "your fixture moved".
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct");

        let err =
            resolve_thread_ref(&db, "acct", ThreadRef::Subject("Nothing matches this")).expect_err("must not resolve");
        assert!(
            err.to_string().contains("Nothing matches this"),
            "the error must quote the subject, got: {err}"
        );
    }

    #[test]
    fn a_subject_matching_several_threads_fails_rather_than_guessing() {
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct");
        seed_email_subject(&db, "acct", "e1", "th-1", "Ambiguous");
        seed_email_subject(&db, "acct", "e2", "th-2", "Ambiguous");

        let err = resolve_thread_ref(&db, "acct", ThreadRef::Subject("Ambiguous")).expect_err("must not guess");
        assert!(
            err.to_string().contains("2"),
            "the error must say how many threads matched, got: {err}"
        );
    }

    #[test]
    fn a_subject_is_scoped_to_the_cases_account() {
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "mine");
        seed_account(&db, "theirs");
        seed_email_subject(&db, "theirs", "e1", "th-theirs", "Only over there");

        let err = resolve_thread_ref(&db, "mine", ThreadRef::Subject("Only over there"))
            .expect_err("must not cross accounts");
        assert!(
            err.to_string().contains("mine"),
            "the error must name the account, got: {err}"
        );
    }

    #[test]
    fn resolve_as_of_returns_none_when_not_set() {
        let db = Database::new_for_testing().expect("test db");
        let got = resolve_as_of(&db, "acct", &primary_only(), None).expect("resolve");
        assert_eq!(got, None);
    }

    #[test]
    fn resolve_as_of_date_anchors_to_midnight_utc() {
        let db = Database::new_for_testing().expect("test db");
        let d = NaiveDate::from_ymd_opt(2024, 1, 15).expect("valid date");
        let got = resolve_as_of(&db, "acct", &primary_only(), Some(&AsOf::Date(d))).expect("resolve");
        // 2024-01-15T00:00:00Z = 1_705_276_800.
        assert_eq!(got, Some(1_705_276_800));
    }

    #[test]
    fn resolve_as_of_latest_uses_max_timestamp_for_account() {
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct-1");
        seed_account(&db, "acct-2");
        seed_email(&db, "acct-1", "e1", 100);
        seed_email(&db, "acct-1", "e2", 5_000);
        seed_email(&db, "acct-1", "e3", 1_500);
        seed_email(&db, "acct-2", "other", 9_999); // unrelated account, ignored

        let got = resolve_as_of(&db, "acct-1", &primary_only(), Some(&AsOf::Latest)).expect("resolve");
        assert_eq!(got, Some(5_000));
    }

    /// Regression for the demo_daily_summary bug: with `categories=["primary"]`
    /// the resolver must IGNORE newer-but-out-of-scope emails, because the
    /// today-shortcut later filters `search_emails` by the same category set.
    /// Without this filter, `as_of: latest` lands on an `updates` mail and
    /// the chat then surfaces "no emails found for today".
    #[test]
    fn resolve_as_of_latest_respects_category_scope() {
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct-1");
        seed_email_cat(&db, "acct-1", "p-old", 1_000, "primary");
        seed_email_cat(&db, "acct-1", "u-new", 9_999, "updates");
        seed_email_cat(&db, "acct-1", "p-mid", 5_000, "primary");

        // Scoped to primary: must skip the `updates` mail even though it is newer.
        let got = resolve_as_of(&db, "acct-1", &primary_only(), Some(&AsOf::Latest)).expect("resolve");
        assert_eq!(got, Some(5_000), "must pin to the newest primary, not the updates mail");

        // Empty categories slice means "no filter" — falls back to unscoped MAX.
        let unscoped = resolve_as_of(&db, "acct-1", &[], Some(&AsOf::Latest)).expect("resolve");
        assert_eq!(unscoped, Some(9_999));
    }

    /// Soft-deleted mails must not anchor `Latest` either — the chat won't
    /// retrieve them, so neither should the clock pinning.
    #[test]
    fn resolve_as_of_latest_ignores_soft_deleted_emails() {
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct-1");
        seed_email(&db, "acct-1", "alive", 1_000);
        // Insert a deleted email with a newer timestamp.
        db.connection()
            .execute(
                "INSERT INTO emails (
                    id, account_id, thread_id, subject, sender, sender_email,
                    sender_domain, recipients_json, cc_json, snippet,
                    timestamp, is_read, is_deleted, category, mailbox, raw_json, created_at
                ) VALUES ('dead', 'acct-1', 'th-dead', '', '', '', '', '[]', '[]', '',
                          9_999, 0, 1, 'primary', 'inbox', NULL, 9_999)",
                [],
            )
            .expect("seed deleted email");

        let got = resolve_as_of(&db, "acct-1", &primary_only(), Some(&AsOf::Latest)).expect("resolve");
        assert_eq!(got, Some(1_000));
    }

    #[test]
    fn resolve_as_of_latest_errors_when_account_inbox_is_empty() {
        let db = Database::new_for_testing().expect("test db");
        seed_account(&db, "acct-1");
        let err =
            resolve_as_of(&db, "acct-1", &primary_only(), Some(&AsOf::Latest)).expect_err("must fail on empty inbox");
        match err {
            EvalError::Config(msg) => {
                assert!(msg.contains("as_of=latest"), "msg should explain the failure: {msg}");
                assert!(msg.contains("acct-1"), "msg should name the account: {msg}");
                assert!(msg.contains("primary"), "msg should name the category scope: {msg}");
            }
            other => panic!("expected EvalError::Config, got {other:?}"),
        }
    }

    #[test]
    fn clock_guard_installs_pinned_and_restores_system_clock_on_drop() {
        let _g = clock_lock();
        // Baseline: system clock is whatever was last installed (default
        // SystemClock at module init). Snapshot it so we can assert we
        // restored *something near wall-clock* after the guard drops.
        crate::services::clock::install(Arc::new(SystemClock));
        let baseline = crate::services::clock::now_secs();

        {
            let _guard = ClockGuard::install(1_705_276_800);
            assert_eq!(crate::services::clock::now_secs(), 1_705_276_800);
        }

        // After drop, the SystemClock is back — the pinned value cannot
        // survive the guard's scope.
        let after = crate::services::clock::now_secs();
        assert!(
            after >= baseline,
            "clock should advance forward after restore, baseline={baseline} after={after}"
        );
        assert_ne!(after, 1_705_276_800, "pinned value must not leak past the guard");
    }
}
