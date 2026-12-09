// Tauri commands for the chat-with-your-emails feature.
//
// All heavy work (retrieval + LLM streaming) is pushed onto `ai_queue` so the
// frontend invoke() returns immediately and the UI can render the user's turn
// and a streaming placeholder driven by `chat-stream` / `chat-sources` events.

use tauri::{AppHandle, State};

use crate::models::error::AppError;
use crate::models::{ChatConversation, ChatMessage};
use crate::services;
use crate::services::ai::AiService;
use crate::services::chat;
use crate::AppState;

fn emit_log(_app: &AppHandle, level: &str, message: &str) {
    crate::services::logger::log(level, "chat", message);
}

/// Fire-and-forget prewarm of the chat prompt prefix for `account_id`.
///
/// Called by the frontend when the chat panel opens or the selected account
/// changes, so the embedded llama.cpp KV anchor is seeded before the user's
/// first turn (covers the 30-min idle eviction too). Enqueued on `ai_queue`
/// and returns immediately; failures are logged, never surfaced — the worst
/// case is the normal cold prefill.
#[tauri::command]
pub async fn prewarm_chat(state: State<'_, AppState>, account_id: String) -> Result<(), AppError> {
    let db = state.db.clone();
    // The app's tools plus the external ones the user enabled; the turn
    // below composes the same way, so both build the same prompt prefix.
    let registry = crate::services::mcp::chat_registry(
        state.tool_registry.clone(),
        &state.db,
        crate::services::mcp::ExternalToolsMode::Ask,
    );
    state
        .ai_queue
        .submit_named("chat:prewarm", async move {
            let provider = match AiService::load_provider(&db) {
                Ok(p) => p,
                Err(e) => {
                    crate::services::logger::log("debug", "chat", format!("prewarm skipped: {e}"));
                    return;
                }
            };
            // The guides index shares the idle slot: text index is instant,
            // and the vectors (a few hundred short chunks) get embedded here
            // rather than on the user's first "how do I…" turn.
            if let Err(e) = crate::services::help_docs::ensure_index(&db, provider.as_ref()).await {
                crate::services::logger::log("warn", "ai", format!("help index failed: {e}"));
            }
            if let Err(e) = chat::prewarm_chat(&db, &registry, provider.as_ref(), &account_id).await {
                crate::services::logger::log("debug", "chat", format!("prewarm failed: {e}"));
            }
        })
        .await;
    Ok(())
}

/// Starter requests for an empty conversation on `account_id`: fixed ones plus
/// a recent correspondent and a recent thread from the chat's category scope.
/// A bounded SQLite read, no model call.
#[tauri::command]
pub async fn get_chat_starters(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Vec<chat::starters::ChatStarter>, AppError> {
    chat::starters::chat_starters(&state.db, &account_id)
}

// ── Conversations CRUD ─────────────────────────────────────────────────────

#[tauri::command]
pub async fn list_chat_conversations(
    state: State<'_, AppState>,
    account_id: String,
) -> Result<Vec<ChatConversation>, AppError> {
    chat::list_conversations(&state.db, &account_id)
}

#[tauri::command]
pub async fn create_chat_conversation(
    state: State<'_, AppState>,
    account_id: String,
    title: Option<String>,
) -> Result<ChatConversation, AppError> {
    chat::create_conversation(&state.db, &account_id, title)
}

/// Create a chat session seeded with the cleaned content of an email thread,
/// for the "Chat about this thread" entry point in the inbox row context menu.
///
/// The thread (after quote/signature/footer stripping) is stored as a single
/// role='system' message. `run_chat_turn` detects its presence and runs in
/// thread-bound mode (no RAG retrieval, no tool calls).
#[tauri::command]
pub async fn create_chat_conversation_with_thread(
    state: State<'_, AppState>,
    account_id: String,
    thread_id: String,
) -> Result<ChatConversation, AppError> {
    chat::create_conversation_with_thread(&state.db, &account_id, &thread_id)
}

#[tauri::command]
pub async fn rename_chat_conversation(
    state: State<'_, AppState>,
    account_id: String,
    id: String,
    title: String,
) -> Result<(), AppError> {
    services::ownership::conversation_in_account(&state.db, &account_id, &id)?;
    chat::rename_conversation(&state.db, &id, &title)
}

#[tauri::command]
pub async fn delete_chat_conversation(
    state: State<'_, AppState>,
    account_id: String,
    id: String,
) -> Result<(), AppError> {
    services::ownership::conversation_in_account(&state.db, &account_id, &id)?;
    chat::delete_conversation(&state.db, &id)
}

#[tauri::command]
pub async fn get_chat_messages(
    state: State<'_, AppState>,
    account_id: String,
    conversation_id: String,
) -> Result<Vec<ChatMessage>, AppError> {
    services::ownership::conversation_in_account(&state.db, &account_id, &conversation_id)?;
    chat::get_messages(&state.db, &conversation_id)
}

// ── Research mode ──────────────────────────────────────────────────────────

/// Plan and gather a research question, and say how many emails it would read
/// and how long that would take, for the user to confirm before it starts.
#[tauri::command]
pub async fn estimate_research(
    state: State<'_, AppState>,
    conversation_id: String,
    content: String,
    categories: Option<Vec<String>>,
    // Set when this research retries a rejected answer: the estimate covers
    // the original question plus the user's correction, as the run will.
    correction: Option<crate::models::ChatCorrection>,
) -> Result<crate::models::ResearchEstimate, AppError> {
    if !state.db.is_ai_enabled()? {
        return Err(AppError::AiDisabled);
    }
    let question = content.trim();
    if question.is_empty() {
        return Err(AppError::InvalidInput("Message is empty".into()));
    }
    let categories = resolve_categories(&state, categories);
    let account_id = state
        .db
        .get_chat_conversation_account(&conversation_id)?
        .ok_or_else(|| AppError::NotFound(format!("conversation {}", conversation_id)))?;
    // Keyed on the question the turn will run: a leading `/name` is a skill
    // invocation, not part of what is researched.
    let question = crate::services::skills::question_of(question, &crate::services::skills::catalog_for(&state.db));
    let question = chat::research::research_question(&state.db, &conversation_id, &question, correction.as_ref());
    chat::research::estimate_for_account(&state.db, &account_id, &categories, &question).await
}

/// Cancel the chat turn answering `message_id` — a normal turn stops at its
/// next chance (mid-reply included) and keeps what was shown; a research run
/// stops at its next batch. `false` when no turn is running.
#[tauri::command]
pub async fn cancel_chat_turn(message_id: String) -> Result<bool, AppError> {
    Ok(chat::cancel::request_cancel(&message_id))
}

/// The user's answer to the approval card of an external tool call. `false`
/// when the request is gone (answered, timed out, or its turn was cancelled).
/// `always` also remembers the approval for that tool; if it cannot be
/// stored the request stays open, so the user is not told "always" falsely.
#[tauri::command]
pub async fn answer_tool_approval(
    state: State<'_, AppState>,
    request_id: String,
    approved: bool,
    always: Option<bool>,
) -> Result<bool, AppError> {
    if approved && always == Some(true) {
        if let Some(tool) = chat::approval::pending_tool(&request_id) {
            crate::services::mcp::always_allow_exposed(&state.db, &tool)?;
        }
    }
    Ok(chat::approval::answer(&request_id, approved))
}

/// The user chose to quit while research runs: let the next exit through and
/// quit now. The runs are lost — their answers stay empty.
#[tauri::command]
pub async fn confirm_exit(app: AppHandle) -> Result<(), AppError> {
    chat::research::confirm_exit();
    app.exit(0);
    Ok(())
}

// ── Send a message ─────────────────────────────────────────────────────────

/// Response from `send_chat_message`: contains the pre-created user and
/// assistant message rows so the UI can render the turn immediately and key
/// incoming stream events off `assistant_message_id`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendChatResponse {
    pub user_message: ChatMessage,
    pub assistant_message: ChatMessage,
}

/// Resolve the category filter for a turn:
///   - `Some(list)` from the frontend → validate + use
///   - `None` → the persisted `chat.default_categories` preference (shared
///     with the CLI and the eval harness in `services::chat`)
fn resolve_categories(state: &AppState, requested: Option<Vec<String>>) -> Vec<String> {
    match requested {
        Some(list) => crate::services::chat::normalize_categories(list),
        None => crate::services::chat::default_categories(&state.db),
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri command boundary — one argument per piece of per-turn context
pub async fn send_chat_message(
    app: AppHandle,
    state: State<'_, AppState>,
    conversation_id: String,
    content: String,
    categories: Option<Vec<String>>,
    // Thread the user currently has open in the main view, sent by the chat
    // panel as ambient context so the turn is answered from that thread
    // instead of running retrieval. `None` when nothing is open, or when the
    // user dismissed the context chip.
    context_thread_id: Option<String>,
    // Account that owns `context_thread_id`. Sent separately because it need
    // not be the account this chat runs on: in unified ("All accounts") mode
    // the panel runs on the first enabled account while the user can be
    // reading a thread from any of them. Looking the thread up under the chat's
    // account found nothing and silently dropped the context.
    context_account_id: Option<String>,
    // PDF attachment (attachment meta id) open in the viewer, owned by
    // `context_account_id`. The turn reads its text as context in place of
    // the thread it came from.
    context_attachment_id: Option<String>,
    // What the user has on screen this turn: `view/<name>`, `settings/<tab>`,
    // or `form/<form id>` plus that form's current values. Lets "esto"/"aquí"
    // resolve, and lets "añade una columna de IVA" edit the form in front of
    // the user. Validated backend-side (`chat::view_context`), so an
    // unrecognised token is dropped rather than prompted.
    context_view: Option<crate::models::ChatViewContext>,
    // Set when the user pressed "this answer is wrong" and said why. Runs an
    // ordinary new turn with a short correction instruction; the rejected
    // answer stays in the conversation.
    correction: Option<crate::models::ChatCorrection>,
    // Research mode for this one message: read many more emails in batches
    // (map-reduce) — slower, for questions that need a broad analysis.
    research: Option<bool>,
    // The estimate the user confirmed (`estimate_research`): the run reads
    // exactly the emails it counted.
    research_estimate_id: Option<String>,
    // The draft the user is writing (compose tab or inline reply), as
    // read-only context for this turn. `None` when no composer is on screen
    // or the user switched its chip off.
    context_draft: Option<crate::models::ChatDraftContext>,
    // A composer is open, whether or not its draft is sent: the turn then
    // refuses `generate_email_draft`, which would replace that draft's body.
    composer_open: Option<bool>,
) -> Result<SendChatResponse, AppError> {
    if !state.db.is_ai_enabled()? {
        return Err(AppError::AiDisabled);
    }

    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidInput("Message is empty".into()));
    }
    // Before any row is written: a draft that fails validation must not leave
    // a question without an answer in the conversation.
    if let Some(draft) = context_draft.as_ref() {
        draft.validate()?;
    }

    let categories = resolve_categories(&state, categories);

    // Persist the current selection as the per-user default so the next
    // session starts with the same filter.
    if let Err(e) = state
        .db
        .set_preference("chat.default_categories", &categories.join(","))
    {
        emit_log(
            &app,
            "warn",
            &format!("failed to persist chat.default_categories: {}", e),
        );
    }

    // Resolve account from the conversation; refuse if the conversation does
    // not exist. This prevents the frontend from injecting an arbitrary account id.
    let account_id = state
        .db
        .get_chat_conversation_account(&conversation_id)?
        .ok_or_else(|| AppError::NotFound(format!("conversation {}", conversation_id)))?;

    // Log the chat turn to memory (best-effort, must not fail the command).
    crate::services::memory::on_chat_turn(&state.db, &account_id, trimmed);

    // Resolve the model name from preferences. For providers that have a
    // dynamic model list (Ollama), fall back to listing available models.
    let preferred_model = state.db.get_preference("ai_model")?.unwrap_or_default();
    let model = if preferred_model.is_empty() {
        AiService::load_provider(&state.db)
            .ok()
            .map(|p| p.model_name().to_string())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "qwen3.5-4b-q4_k_m".to_string())
    } else {
        preferred_model
    };

    // 1. Persist the user turn immediately (sync, fast).
    let user_message = state.db.insert_chat_message(&conversation_id, "user", trimmed, None)?;

    // 2. Pre-create an empty assistant row so the UI can stream into it.
    let assistant_message = state
        .db
        .insert_chat_message(&conversation_id, "assistant", "", Some(&model))?;

    // 3. Gather conversation history (excludes the just-inserted assistant
    //    placeholder because its content is empty — build_prompt filters
    //    non-user/assistant but still, we pass everything up to and including
    //    the user turn, not the placeholder). We query fresh from the DB so
    //    prior turns in long conversations are included correctly.
    let mut history = state.db.get_recent_chat_turns(&conversation_id, 20)?;
    // Drop the empty assistant placeholder and the new user turn — chat
    // service re-adds the user question as the final message itself.
    history.retain(|m| m.id != assistant_message.id && m.id != user_message.id);

    // 4. Dispatch the heavy work to the AI queue and return immediately.
    let db = state.db.clone();
    // The app's tools plus the external ones the user enabled; the turn
    // below composes the same way, so both build the same prompt prefix.
    let registry = crate::services::mcp::chat_registry(
        state.tool_registry.clone(),
        &state.db,
        crate::services::mcp::ExternalToolsMode::Ask,
    );
    let app_for_task = app.clone();
    let conv_id = conversation_id.clone();
    let user_id = user_message.id.clone();
    let assistant_id = assistant_message.id.clone();
    let user_q = trimmed.to_string();
    let model_for_task = model.clone();

    let categories_for_task = categories.clone();
    let ambient_thread_for_task = context_thread_id.clone();
    let ambient_account_for_task = context_account_id.clone();
    let ambient_attachment_for_task = context_attachment_id.clone();
    let view_for_task = context_view.clone();
    let correction_for_task = correction.clone();
    let task_label = format!("chat:turn:{}", conversation_id);
    // Registered before it queues: Cancel can be pressed while it waits.
    let turn_guard = chat::cancel::register_turn(&assistant_message.id);
    // The user is watching this turn: it goes ahead of queued classification and
    // embedding work. If a task is already running it still waits for that one,
    // so say so instead of leaving a bare placeholder until the turn starts.
    let queue = state.ai_queue.snapshot();
    if chat::turn_waits_in_queue(queue.running.len(), queue.concurrency) {
        chat::emit_phase(
            &conversation_id,
            &assistant_message.id,
            crate::models::ChatPhase::Queued,
        );
    }
    state
        .ai_queue
        .submit_priority(&task_label, async move {
            let _turn_guard = turn_guard;
            if let Err(e) = chat::run_chat_turn(
                db,
                registry,
                conv_id,
                user_id,
                assistant_id,
                account_id,
                user_q,
                model_for_task,
                history,
                categories_for_task,
                chat::TurnContext {
                    ambient_thread_id: ambient_thread_for_task,
                    ambient_account_id: ambient_account_for_task,
                    ambient_attachment_id: ambient_attachment_for_task,
                    view: view_for_task,
                    correction: correction_for_task,
                    research: research.unwrap_or(false),
                    research_estimate_id: research_estimate_id.clone(),
                    draft: context_draft,
                    composer_open: composer_open.unwrap_or(false),
                },
            )
            .await
            {
                emit_log(&app_for_task, "error", &format!("chat turn failed: {}", e));
            }
        })
        .await;

    Ok(SendChatResponse {
        user_message,
        assistant_message,
    })
}

#[cfg(test)]
mod tests {
    use crate::services::chat::normalize_categories;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn keeps_a_valid_single_scope() {
        assert_eq!(normalize_categories(v(&["primary"])), v(&["primary"]));
    }

    #[test]
    fn empty_falls_back_to_primary_not_everything() {
        // The whole point: empty must NOT become "all categories" downstream.
        assert_eq!(normalize_categories(v(&[])), v(&["primary"]));
    }

    #[test]
    fn all_invalid_falls_back_to_primary() {
        assert_eq!(normalize_categories(v(&["bogus", "spam"])), v(&["primary"]));
    }

    #[test]
    fn lowercases_and_drops_unknowns_keeping_valid() {
        assert_eq!(
            normalize_categories(v(&["Updates", "PROMOTIONS", "nope"])),
            v(&["updates", "promotions"])
        );
    }

    #[test]
    fn preserves_a_full_explicit_all_selection() {
        let all = v(&["primary", "updates", "promotions", "social", "forums"]);
        assert_eq!(normalize_categories(all.clone()), all);
    }
}
