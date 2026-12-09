//! Chat tool registry.
//!
//! The chat's `run_tool_loop` used to know about every tool via two giant
//! match statements in `services/chat.rs` (`tool_definitions()` for the JSON
//! schema array sent to the LLM and `execute_tool()` for the dispatch). This
//! module replaces both with a typed `Tool` trait + a `ToolRegistry` that
//! collects one impl per tool. New tools land as a new file under this
//! directory; nothing else has to change.
//!
//! Two cross-cutting concerns are baked into the registry:
//!
//! 1. **Feature gating.** Each tool advertises `is_available(&db)`; the
//!    registry filters tools whose backing feature is disabled in Settings
//!    (`memory_enabled`, `task_enabled`, `lenses_enabled`,
//!    `ai_drafts_enabled` — see `Database::is_*_enabled` helpers). The LLM
//!    never sees a tool it can't use.
//! 2. **Tool effects.** `execute()` returns `ToolOutput { text, effects }`.
//!    The `text` flows back to the LLM as the tool-result message (same as
//!    today); each `ToolEffect` is dispatched by the chat loop as a
//!    `chat-tool-effect` Tauri event so the frontend can react (e.g. open the
//!    composer after a draft is generated) without adding a separate
//!    "open the composer" tool.

pub mod create_task;
pub mod generate_email_draft;
pub mod get_attachments;
pub mod get_email_body;
pub mod get_lens_data;
pub mod get_thread;
pub mod list_calendar_events;
pub mod list_drafts;
pub mod list_lenses;
pub mod list_open_threads;
pub mod list_pending_tasks;
pub mod load_skill;
pub mod memory_search;
pub mod next_page;
pub mod recall_entity;
pub mod remember;
pub mod search_contacts;
pub mod search_emails;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;

use crate::db::Database;

/// Resources every tool execution needs. Passed by reference so a single
/// chat turn can reuse the same context across multiple tool calls without
/// cloning the DB handle.
pub struct ToolCtx<'a> {
    pub db: &'a Arc<Database>,
    pub account_id: &'a str,
    /// Active category filter for this chat turn. Empty = all categories.
    /// Today only `search_emails` consults it.
    pub categories: &'a [String],
    /// Where `search_emails` leaves the page it just returned so `next_page`
    /// can continue it. `None` in tests that never paginate.
    pub page: Option<&'a PageState>,
}

impl ToolCtx<'_> {
    /// The email `email_id` names, when this turn may read it: one of the
    /// chat's account, or of the thread the user has open, which in unified
    /// mode can belong to another account. Any other id comes back as `None`,
    /// like one that does not exist, so the answer never confirms that it is
    /// valid elsewhere.
    pub(crate) fn readable_email(&self, email_id: &str) -> crate::models::error::Result<Option<crate::models::Email>> {
        let open_thread = self
            .page
            .is_some_and(|page| page.open_thread.iter().any(|id| id == email_id));
        Ok(self
            .db
            .get_email_by_id(email_id)?
            .filter(|email| open_thread || email.account_id == self.account_id))
    }
}

/// One page of `search_emails` results: the call that produced it and where
/// the next page starts. `args` is the original argument object, so the
/// continuation re-runs the very same filters.
#[derive(Debug, Clone)]
pub struct SearchPage {
    pub args: serde_json::Value,
    pub next_offset: i32,
    pub total: i32,
}

/// What a chat turn's tools see of the page in front of the user: the
/// conversation's current search page and the thread open this turn. The
/// search page is interior-mutable because tools run behind a shared
/// `&ToolCtx`; a chat turn seeds it from the previous assistant message's
/// trace, so "show me the next ones" works across turns.
#[derive(Debug, Default)]
pub struct PageState {
    search: std::sync::Mutex<Option<SearchPage>>,
    /// Emails of the thread the user has open this turn.
    open_thread: Vec<String>,
}

impl PageState {
    pub fn seeded(page: Option<SearchPage>) -> Self {
        Self {
            search: std::sync::Mutex::new(page),
            open_thread: Vec::new(),
        }
    }

    /// This turn's state with the thread the user has open.
    pub fn with_open_thread(mut self, email_ids: Vec<String>) -> Self {
        self.open_thread = email_ids;
        self
    }

    pub fn remember(&self, page: SearchPage) {
        if let Ok(mut slot) = self.search.lock() {
            *slot = Some(page);
        }
    }

    /// The page as the last search left it — exhausted or not — so a turn can
    /// persist it and the next turn continue (or not) from exactly there.
    pub fn snapshot(&self) -> Option<SearchPage> {
        self.search.lock().ok().and_then(|slot| slot.clone())
    }

    /// The page to continue, or `None` when the last search had no more
    /// results (or no search ran in this conversation).
    pub fn pending(&self) -> Option<SearchPage> {
        self.search
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .filter(|p| p.next_offset < p.total)
    }
}

/// What a tool returns to the chat loop.
///
/// - `text` is what the LLM sees in the tool-result message — same contract
///   as `execute_tool()` returned today. Tools that need to surface an error
///   to the model put a human-readable message here (`"Error: invalid date"`)
///   instead of bubbling a `ToolError`.
/// - `effects` are side-effects the *frontend* should react to after the
///   tool runs. The chat loop dispatches each one as a `chat-tool-effect`
///   Tauri event. The LLM never sees them.
/// - `email_refs` are the email IDs this tool handed back to the LLM —
///   the *structural truth* the model saw. The chat loop aggregates these
///   across every tool call in a turn and persists them on the assistant
///   message, so the frontend can validate any `email://EMAIL_ID` link the
///   LLM emits against an allowlist (drop hallucinations, log a warning,
///   render the rest as clickable pills). Populated by every tool that
///   returns email metadata to the model (search_emails, get_thread,
///   get_email_body, list_drafts, list_open_threads, recall_entity).
/// - `draft_refs` mirror `email_refs` for *draft* ids — populated by
///   tools that touch the saved-drafts table (`generate_email_draft`,
///   `list_drafts`). The frontend uses them to render
///   `[label](draft://DRAFT_ID)` chips that re-open the draft (inline
///   reply for replies, compose tab for new mail). Same allowlist
///   guarantee: ids the tools never returned are dropped + warned.
#[derive(Debug, Clone, Default)]
pub struct ToolOutput {
    pub text: String,
    pub effects: Vec<ToolEffect>,
    pub email_refs: Vec<String>,
    pub draft_refs: Vec<String>,
    /// Attachment `ns/id` keys (`meta/<id>` or `attach/<id>`) emitted by
    /// `get_attachments`, aggregated onto `ChatTrace.referenced_attachment_ids`.
    pub attachment_refs: Vec<String>,
}

impl ToolOutput {
    /// Convenience: a text-only result with no effects and no refs (the
    /// shape used by tools that don't return email IDs — `create_task`,
    /// `remember`, `memory_search`, etc.).
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            effects: Vec::new(),
            email_refs: Vec::new(),
            draft_refs: Vec::new(),
            attachment_refs: Vec::new(),
        }
    }

    /// Convenience for tools that hand a list of emails to the LLM — sets
    /// the text body and the structural ref list in one call. The LLM
    /// sees the text; the chat loop's aggregator sees the refs and uses
    /// them to validate links the LLM later emits.
    pub fn text_with_email_refs(text: impl Into<String>, refs: Vec<String>) -> Self {
        Self {
            text: text.into(),
            effects: Vec::new(),
            email_refs: refs,
            draft_refs: Vec::new(),
            attachment_refs: Vec::new(),
        }
    }

    /// Convenience for tools that hand drafts to the LLM (`list_drafts`,
    /// `generate_email_draft`). Same wire as `text_with_email_refs` but
    /// the refs go on the `draft_refs` slot so the dispatcher routes them
    /// to `referenced_draft_ids` on the assistant message.
    pub fn text_with_draft_refs(text: impl Into<String>, drafts: Vec<String>) -> Self {
        Self {
            text: text.into(),
            effects: Vec::new(),
            email_refs: Vec::new(),
            draft_refs: drafts,
            attachment_refs: Vec::new(),
        }
    }

    /// Attach `attachment://<ns>/<id>` allowlist keys produced by this tool.
    pub fn with_attachment_refs(mut self, attachment_refs: Vec<String>) -> Self {
        self.attachment_refs = attachment_refs;
        self
    }
}

/// Side-effects a tool can request the frontend perform after a successful
/// run. The chat loop serialises each variant as `{"kind": "...", ...fields}`
/// over the `chat-tool-effect` Tauri event so a single frontend listener
/// switches once on `kind` and routes to the right handler.
///
/// Adding a new effect = add a variant here + handle the new `kind` in the
/// frontend listener; no per-effect plumbing.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ToolEffect {
    /// Open the composer pre-loaded with a draft. Fired by
    /// `generate_email_draft` so the user can review/send without an extra
    /// "open the composer" tool call. Carries the full draft contents
    /// inline so the frontend listener does not need to round-trip back to
    /// the backend to fetch them — it just calls `openComposeTab(...)`.
    ///
    /// `email_id` is `Some` for replies (the id of the inbound email being
    /// replied to) and `None` for brand-new drafts. The frontend uses it to
    /// open the reply inline inside the matching thread — mirroring what
    /// clicking Reply on the thread does — instead of a standalone compose
    /// tab. New-mail drafts continue to open in a standalone tab because
    /// there is no thread to attach to.
    #[serde(rename_all = "camelCase")]
    OpenComposer {
        draft_id: String,
        account_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        email_id: Option<String>,
        to_addresses: Vec<String>,
        subject: String,
        body: String,
    },
    /// Open a part of the app. Fired by `run_chat_turn` (not a tool) when
    /// the final answer cites a guide section that carries a `nav:` target —
    /// "how do I enable lenses?" answers and opens Settings › Lenses.
    /// `target` is `settings/<tab>` or `view/<mode>` (validated on both
    /// sides, see `services::help_docs::nav`); `title` names the section so
    /// the UI can say what it opened.
    #[serde(rename_all = "camelCase")]
    NavigateTo { target: String, title: String },
    /// Open one of the app's forms with the fields the model filled in, for
    /// the user to review and submit. Fired by `run_form_fill_turn` (not a
    /// tool) after the query planner returns a `form` verdict.
    ///
    /// `form_id` is a key of `services::forms::registry::FORMS` and `target`
    /// is that form's `view/<name>#<anchor>`; both are re-validated on the
    /// frontend. `values` carries only keys the form declares, already coerced
    /// to their declared kinds, so the receiving component can spread it onto
    /// its state without re-checking types.
    ///
    /// `missing_required` names the fields the model could not fill, so the UI
    /// can focus the first one instead of the user hunting for it.
    #[serde(rename_all = "camelCase")]
    FillForm {
        form_id: String,
        target: String,
        values: serde_json::Value,
        missing_required: Vec<String>,
    },
}

/// Errors the registry surfaces to the chat loop.
///
/// Tool *content* errors (DB lookup failed, bad date, no results) stay
/// inside `ToolOutput::text` so the LLM can read them — this enum is
/// reserved for the cases where the tool can't even be called.
#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    /// LLM requested a tool name we don't know about.
    #[error("unknown tool: {0}")]
    Unknown(String),
    /// LLM requested a tool whose feature is currently disabled in Settings.
    /// Should be rare — gated tools are omitted from `definitions()` so the
    /// LLM normally doesn't even see their name — but a stale conversation
    /// context can still produce a call.
    #[error("tool '{0}' is currently disabled in Settings")]
    Disabled(String),
}

#[async_trait]
pub trait Tool: Send + Sync {
    /// Unique tool name. Matches the `function.name` the LLM sends back.
    fn name(&self) -> &str;

    /// One-line tool description shown to the LLM. Be precise — small models
    /// route entirely on this text.
    fn description(&self) -> &str;

    /// JSON Schema for the `arguments` object. Returned to the LLM as
    /// `function.parameters`. Build with `serde_json::json!({...})`.
    fn parameters_schema(&self) -> serde_json::Value;

    /// The schema as it should be advertised right now, given user settings —
    /// e.g. a parameter whose accepted values come from Settings (the
    /// classifier's tag list). Default: the static `parameters_schema()`.
    /// The registry always goes through this hook; `parameters_schema()`
    /// stays the settings-free form for tests and static rendering.
    fn parameters_schema_for(&self, _db: &Database) -> serde_json::Value {
        self.parameters_schema()
    }

    /// Short summary inlined into the chat system prompt's `Tools:` section.
    /// Default: full `description()`. Override with a tight one-liner —
    /// small models pick tools off this list, so it must be precise but
    /// short. The rich `description()` still flows through
    /// `parameters_schema()` to the LLM's function-calling menu.
    /// True when `execute` fences the mailbox text in its own output (with
    /// `prompt_guard::frame_untrusted_email`) and keeps its notes to the model
    /// outside the fence, so the chat must not fence the whole result again.
    fn fences_its_output(&self) -> bool {
        false
    }

    fn prompt_summary(&self) -> &str {
        self.description()
    }

    /// True for a tool that belongs to another app (an MCP server's). Its
    /// text is third-party, so it is left out of the compact catalogue, which
    /// has no room for it, and a nameless call is never attributed to it.
    fn external(&self) -> bool {
        false
    }

    /// True when the chat turn must ask the user before running this tool
    /// (see `chat::approval`).
    fn needs_approval(&self) -> bool {
        false
    }

    /// Whether this tool should be advertised to the LLM right now. Default:
    /// always available. Override only for tools whose underlying feature
    /// has a Settings toggle. Returns plain `bool` (not `Result<bool>`) so
    /// `ToolRegistry::definitions` is infallible — gating that can't read
    /// the DB fails closed (tool omitted).
    fn is_available(&self, _db: &Database) -> bool {
        true
    }

    async fn execute(&self, ctx: &ToolCtx<'_>, args: serde_json::Value) -> Result<ToolOutput, ToolError>;
}

/// How much of the tool catalogue a prompt can afford.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogDetail {
    /// Every tool with its full description and parameter notes.
    Full,
    /// For a small context window: each tool's one-line summary, and only the
    /// first sentence of every parameter note.
    Compact,
}

/// Whether a tool appears in a catalogue of this detail: an external tool is
/// advertised only in the full one.
fn advertised(tool: &dyn Tool, detail: CatalogDetail) -> bool {
    detail == CatalogDetail::Full || !tool.external()
}

/// The first sentence of `text`, its full stop included. An abbreviation's
/// stop ("e.g.", "i.e.") does not end one.
pub(crate) fn first_sentence(text: &str) -> &str {
    for (i, _) in text.match_indices('.') {
        let ends_here = text[i + 1..].chars().next().is_none_or(|c| c == ' ');
        let abbreviation = text[..i].ends_with("e.g") || text[..i].ends_with("i.e");
        if ends_here && !abbreviation {
            return &text[..=i];
        }
    }
    text
}

/// `schema` with every `description` cut to its first sentence.
fn compact_schema(schema: &serde_json::Value) -> serde_json::Value {
    match schema {
        serde_json::Value::Object(map) => map
            .iter()
            .map(|(key, value)| {
                let value = match value.as_str() {
                    Some(text) if key == "description" => serde_json::Value::from(first_sentence(text)),
                    _ => compact_schema(value),
                };
                (key.clone(), value)
            })
            .collect::<serde_json::Map<_, _>>()
            .into(),
        serde_json::Value::Array(items) => items.iter().map(compact_schema).collect(),
        other => other.clone(),
    }
}

/// Collection of all tools the chat can call. Built once at startup
/// (`AppState::tool_registry`) and shared across every chat turn.
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self { tools: HashMap::new() }
    }

    pub fn with_tools(tools: Vec<Arc<dyn Tool>>) -> Self {
        let mut map = HashMap::new();
        for tool in tools {
            map.insert(tool.name().to_string(), tool);
        }
        Self { tools: map }
    }

    /// This registry plus `extra`. A tool whose name is already taken is
    /// dropped: an added tool never replaces one of the app's own.
    pub fn extended(&self, extra: Vec<Arc<dyn Tool>>) -> Self {
        let mut tools = self.tools.clone();
        for tool in extra {
            tools.entry(tool.name().to_string()).or_insert(tool);
        }
        Self { tools }
    }

    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.name().to_string(), tool);
    }

    /// JSON array of `{type:"function", function:{name, description, parameters}}`
    /// objects in Ollama / OpenAI function-calling format. Filtered by
    /// `is_available(&db)` so the LLM never sees tools whose backing feature
    /// is turned off.
    pub fn definitions(&self, db: &Database) -> Vec<serde_json::Value> {
        self.definitions_with(db, CatalogDetail::Full)
    }

    /// [`definitions`](Self::definitions) at the given level of detail.
    pub fn definitions_with(&self, db: &Database, detail: CatalogDetail) -> Vec<serde_json::Value> {
        let mut defs: Vec<_> = self
            .tools
            .values()
            .filter(|t| t.is_available(db) && advertised(t.as_ref(), detail))
            .map(|t| {
                let schema = t.parameters_schema_for(db);
                let (description, parameters) = match detail {
                    CatalogDetail::Full => (t.description(), schema),
                    CatalogDetail::Compact => (t.prompt_summary(), compact_schema(&schema)),
                };
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": t.name(),
                        "description": description,
                        "parameters": parameters,
                    },
                })
            })
            .collect();
        // Stable ordering — HashMap iteration order is non-deterministic, but
        // some eval harnesses snapshot the definitions array, and a stable
        // order also helps when manually diffing the JSON.
        defs.sort_by_key(|def| {
            def.get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string()
        });
        defs
    }

    /// Look up a tool by name, honouring feature gating. Returns `None` if
    /// the tool isn't registered OR its feature flag is off — the chat loop
    /// turns either into a `ToolError` for the LLM.
    pub fn get(&self, name: &str, db: &Database) -> Option<&Arc<dyn Tool>> {
        self.tools.get(name).filter(|t| t.is_available(db))
    }

    /// Distinct from `get()`: returns the tool ignoring the feature gate,
    /// used by the chat loop to distinguish "unknown" from "disabled" so the
    /// user gets a clearer error message.
    pub fn lookup(&self, name: &str) -> Option<&Arc<dyn Tool>> {
        self.tools.get(name)
    }

    /// All registered tool names (independent of feature gating). Used by
    /// the chat-turn salvager so a bare `name(args)` line emitted as text
    /// can be recognised as a tool call only when `name` is one we know
    /// about — keeps prose mentions of other identifiers from triggering
    /// phantom dispatches.
    pub fn names(&self) -> Vec<&str> {
        self.tools.keys().map(String::as_str).collect()
    }

    /// Render the chat system prompt's `Tools:` section from the available
    /// tools. Each line follows the format
    ///     `  - tool_name(required, optional?): summary`
    /// derived from `parameters_schema()`. Adding a new tool automatically
    /// updates the prompt — no template edit needed.
    pub fn render_system_prompt_section(&self, db: &Database) -> String {
        self.render_system_prompt_section_with(db, CatalogDetail::Full, false)
    }

    /// [`render_system_prompt_section`](Self::render_system_prompt_section)
    /// at the given level of detail. A compact section states each tool once:
    /// as its schema in the `<tools>` block, or — when the provider is sent
    /// the schemas through its API (`schemas_via_api`) — as its summary line.
    pub fn render_system_prompt_section_with(
        &self,
        db: &Database,
        detail: CatalogDetail,
        schemas_via_api: bool,
    ) -> String {
        let compact = detail == CatalogDetail::Compact;
        let mut entries: Vec<(&str, String)> = self
            .tools
            .values()
            .filter(|t| t.is_available(db) && advertised(t.as_ref(), detail))
            .map(|t| {
                (
                    t.name(),
                    format!(
                        "  - {}({}): {}",
                        t.name(),
                        tool_arg_signature(&t.parameters_schema_for(db)),
                        t.prompt_summary()
                    ),
                )
            })
            .collect();
        entries.sort_by_key(|(name, _)| *name);
        let mut out = String::new();
        if !compact || schemas_via_api {
            out.push_str("Tools:\n");
            for (_, line) in entries {
                out.push_str(&line);
                out.push('\n');
            }
        }

        // Qwen 3 under embedded llama.cpp expects the tool catalogue as a
        // structured `<tools>…</tools>` JSON block in the system prompt
        // because plain `apply_chat_template` does not accept a `tools=`
        // parameter. HTTP providers (`schemas_via_api == true`: Ollama,
        // OpenRouter, OpenAI-compatible) already receive the full tool schemas
        // via their native API `tools` field, so duplicating the JSON block
        // inside the system prompt wastes ~2.5–3.5k input tokens every round.
        let defs = if schemas_via_api {
            Vec::new()
        } else {
            self.definitions_with(db, detail)
        };
        if !defs.is_empty() {
            out.push_str("\n<tools>\n");
            // One JSON object per line — easier for the model to read and
            // matches the format Qwen 3 was trained on (line-delimited JSON
            // inside the wrapper tags).
            for def in &defs {
                if let Ok(s) = serde_json::to_string(def) {
                    out.push_str(&s);
                    out.push('\n');
                }
            }
            out.push_str("</tools>\n");
        }

        out
    }

    /// `(name, property keys, required keys)` per AVAILABLE tool — used to infer
    /// the target of a NAMELESS tool-call block from its argument keys (Qwen 3.6
    /// under no-think batches body reads but drops the function name).
    pub fn arg_key_schemas(&self, db: &Database) -> Vec<(&str, Vec<String>, Vec<String>)> {
        self.tools
            .values()
            .filter(|t| t.is_available(db) && !t.external())
            .map(|t| {
                let schema = t.parameters_schema_for(db);
                let props = schema
                    .get("properties")
                    .and_then(|p| p.as_object())
                    .map(|o| o.keys().cloned().collect())
                    .unwrap_or_default();
                let required = schema
                    .get("required")
                    .and_then(|r| r.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                (t.name(), props, required)
            })
            .collect()
    }
}

/// Derive the `name, name?, …` parenthesised arg list from a JSON Schema
/// object. Properties present in the schema's `required` array are emitted
/// without a `?`; everything else gets one. Property ordering follows the
/// JSON insertion order so tool authors control display order via their
/// schema's `properties` definition.
pub(crate) fn tool_arg_signature(schema: &serde_json::Value) -> String {
    let properties = match schema.get("properties").and_then(|p| p.as_object()) {
        Some(p) => p,
        None => return String::new(),
    };
    let required: std::collections::HashSet<&str> = schema
        .get("required")
        .and_then(|r| r.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
        .unwrap_or_default();
    let parts: Vec<String> = properties
        .keys()
        .map(|k| {
            if required.contains(k.as_str()) {
                k.clone()
            } else {
                format!("{k}?")
            }
        })
        .collect();
    parts.join(", ")
}

/// Models sometimes quote scalars (`"unread":"true"`, `"limit":"5"`), and the
/// tools read them with `as_bool()` / `as_i64()`, which drop a string without a
/// word. Convert a string argument to the boolean or integer its schema
/// property declares. A string that is not a valid value for that type, or a
/// key the schema does not declare, is left for the tool's own validation.
pub(crate) fn coerce_args_to_schema(args: &mut serde_json::Value, schema: &serde_json::Value) {
    let (Some(args), Some(props)) = (
        args.as_object_mut(),
        schema.get("properties").and_then(|p| p.as_object()),
    ) else {
        return;
    };
    for (key, value) in args.iter_mut() {
        let Some(text) = value.as_str().map(str::trim) else {
            continue;
        };
        let declared = props.get(key).and_then(|p| p.get("type")).and_then(|t| t.as_str());
        let coerced = match declared {
            Some("boolean") if text.eq_ignore_ascii_case("true") => Some(serde_json::Value::Bool(true)),
            Some("boolean") if text.eq_ignore_ascii_case("false") => Some(serde_json::Value::Bool(false)),
            Some("integer") => text.parse::<i64>().ok().map(serde_json::Value::from),
            _ => None,
        };
        if let Some(c) = coerced {
            *value = c;
        }
    }
}

/// Models sometimes nest the whole argument object under one extra key (Qwen
/// 3.6 35B used the schema's own `parameters`). When the arguments are a lone
/// key the schema does not declare, holding a non-empty object whose keys the
/// schema all declares, lift that inner object. The same goes for a
/// one-element array holding such an object (`[{"from":"x"}]`, also Qwen 3.6
/// 35B). Anything else is left for the tool's own validation.
pub(crate) fn unwrap_nested_args(args: &mut serde_json::Value, schema: &serde_json::Value) {
    let Some(props) = schema.get("properties").and_then(|p| p.as_object()) else {
        return;
    };
    let declared = |inner: &serde_json::Map<String, serde_json::Value>| {
        !inner.is_empty() && inner.keys().all(|k| props.contains_key(k))
    };
    let lifted = match args {
        serde_json::Value::Object(obj) => match (obj.len(), obj.iter().next()) {
            (1, Some((key, serde_json::Value::Object(inner)))) if !props.contains_key(key) && declared(inner) => {
                inner.clone()
            }
            _ => return,
        },
        serde_json::Value::Array(items) => match items.as_slice() {
            [serde_json::Value::Object(inner)] if declared(inner) => inner.clone(),
            _ => return,
        },
        _ => return,
    };
    *args = serde_json::Value::Object(lifted);
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Build a registry pre-loaded with every production chat tool.
///
/// Called once during `AppState` construction; the resulting `Arc<ToolRegistry>`
/// is shared across every chat turn. Adding a new tool = add the file under
/// `services/chat/tools/`, declare the module above, and append it here.
pub fn default_registry() -> ToolRegistry {
    ToolRegistry::with_tools(vec![
        Arc::new(search_contacts::SearchContactsTool),
        Arc::new(search_emails::SearchEmailsTool),
        Arc::new(get_email_body::GetEmailBodyTool),
        Arc::new(get_thread::GetThreadTool),
        Arc::new(get_attachments::GetAttachmentsTool),
        Arc::new(memory_search::MemorySearchTool),
        Arc::new(recall_entity::RecallEntityTool),
        Arc::new(list_calendar_events::ListCalendarEventsTool),
        Arc::new(list_pending_tasks::ListPendingTasksTool),
        Arc::new(list_open_threads::ListOpenThreadsTool),
        Arc::new(remember::RememberTool),
        Arc::new(create_task::CreateTaskTool),
        Arc::new(generate_email_draft::GenerateEmailDraftTool),
        Arc::new(list_drafts::ListDraftsTool),
        Arc::new(list_lenses::ListLensesTool),
        Arc::new(get_lens_data::GetLensDataTool),
        Arc::new(next_page::NextPageTool),
        Arc::new(load_skill::LoadSkillTool),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    // Tests below (date-window cases for list_pending_tasks etc.) call into
    // the chat module's shared date parser; the helper lives one level up.
    use crate::services::chat::parse_iso_date_secs;

    /// Minimal tool impl used by the registry tests. `available_when` lets
    /// each test wire its own gating predicate without depending on real
    /// pref keys.
    struct FakeTool {
        name: &'static str,
        description: &'static str,
        params: serde_json::Value,
        available_when: fn(&Database) -> bool,
        result_text: String,
    }

    #[async_trait]
    impl Tool for FakeTool {
        fn name(&self) -> &'static str {
            self.name
        }
        fn description(&self) -> &'static str {
            self.description
        }
        fn parameters_schema(&self) -> serde_json::Value {
            self.params.clone()
        }
        fn is_available(&self, db: &Database) -> bool {
            (self.available_when)(db)
        }
        async fn execute(&self, _ctx: &ToolCtx<'_>, _args: serde_json::Value) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput::text(self.result_text.clone()))
        }
    }

    fn always(_db: &Database) -> bool {
        true
    }

    fn only_when_lenses(db: &Database) -> bool {
        db.is_lenses_enabled().unwrap_or(false)
    }

    fn make_tool(name: &'static str, gate: fn(&Database) -> bool) -> Arc<dyn Tool> {
        Arc::new(FakeTool {
            name,
            description: "fake",
            params: serde_json::json!({"type": "object", "properties": {}}),
            available_when: gate,
            result_text: format!("{} ran", name),
        })
    }

    #[test]
    fn definitions_includes_every_registered_tool_when_all_available() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![make_tool("alpha", always), make_tool("beta", always)]);
        let defs = registry.definitions(&db);
        let names: Vec<&str> = defs
            .iter()
            .map(|d| d["function"]["name"].as_str().expect("name"))
            .collect();
        assert_eq!(names, vec!["alpha", "beta"]);
    }

    #[test]
    fn definitions_omits_tools_whose_feature_is_disabled() {
        // Lenses is the only tool here, gated on `lenses_enabled`, which the
        // user turned off. Registry should expose zero tools to the LLM.
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("lenses_enabled", "false").expect("pref");
        let registry = ToolRegistry::with_tools(vec![make_tool("get_lens_data", only_when_lenses)]);
        assert!(
            registry.definitions(&db).is_empty(),
            "lenses-gated tool should be hidden when lenses_enabled is false"
        );
    }

    #[test]
    fn definitions_re_includes_tool_after_feature_is_enabled() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![make_tool("get_lens_data", only_when_lenses)]);
        db.set_preference("lenses_enabled", "true").expect("set pref");
        let defs = registry.definitions(&db);
        let names: Vec<&str> = defs
            .iter()
            .map(|d| d["function"]["name"].as_str().expect("name"))
            .collect();
        assert_eq!(names, vec!["get_lens_data"]);
    }

    /// A tool whose parameter menu depends on user settings (the classifier's
    /// tag list) overrides `parameters_schema_for(db)`; both the function
    /// catalogue and the prompt section must go through that hook.
    struct DbAwareTool;
    #[async_trait]
    impl Tool for DbAwareTool {
        fn name(&self) -> &'static str {
            "db_aware"
        }
        fn description(&self) -> &'static str {
            "db aware"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {"static_arg": {}}, "required": []})
        }
        fn parameters_schema_for(&self, db: &Database) -> serde_json::Value {
            let extra = db.get_preference("db_aware_arg").ok().flatten().unwrap_or_default();
            serde_json::json!({"type": "object", "properties": {extra: {}}, "required": []})
        }
        async fn execute(&self, _ctx: &ToolCtx<'_>, _args: serde_json::Value) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput::text("ran"))
        }
    }

    #[test]
    fn definitions_and_prompt_section_use_the_db_aware_schema() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("db_aware_arg", "dynamic_arg").expect("set pref");
        let registry = ToolRegistry::with_tools(vec![Arc::new(DbAwareTool)]);
        let defs = registry.definitions(&db);
        assert!(
            defs[0]["function"]["parameters"]["properties"]
                .get("dynamic_arg")
                .is_some(),
            "definitions must call parameters_schema_for(db): {defs:?}"
        );
        let section = registry.render_system_prompt_section(&db);
        assert!(section.contains("db_aware(dynamic_arg?)"), "{section}");
        assert!(!section.contains("static_arg"), "{section}");
    }

    #[test]
    fn parameters_schema_for_defaults_to_the_static_schema() {
        let db = Database::new_for_testing().expect("test db");
        let tool = FakeToolWithSummary;
        assert_eq!(tool.parameters_schema_for(&db), tool.parameters_schema());
    }

    #[test]
    fn definitions_use_function_calling_shape() {
        // Guards against accidental schema drift — the LLM provider expects
        // exactly this envelope (Ollama + OpenAI function-calling format).
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![make_tool("alpha", always)]);
        let defs = registry.definitions(&db);
        assert_eq!(defs.len(), 1);
        let def = &defs[0];
        assert_eq!(def["type"], "function");
        assert_eq!(def["function"]["name"], "alpha");
        assert_eq!(def["function"]["description"], "fake");
        assert_eq!(def["function"]["parameters"]["type"], "object");
    }

    #[test]
    fn get_returns_some_for_available_tool() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![make_tool("alpha", always)]);
        assert!(registry.get("alpha", &db).is_some());
    }

    #[test]
    fn get_returns_none_for_unknown_tool() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![make_tool("alpha", always)]);
        assert!(registry.get("does_not_exist", &db).is_none());
    }

    #[test]
    fn get_returns_none_for_disabled_tool() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("lenses_enabled", "false").expect("pref");
        let registry = ToolRegistry::with_tools(vec![make_tool("get_lens_data", only_when_lenses)]);
        assert!(registry.get("get_lens_data", &db).is_none());
    }

    #[test]
    fn lookup_returns_some_for_disabled_tool_so_loop_can_distinguish() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("lenses_enabled", "false").expect("pref");
        let registry = ToolRegistry::with_tools(vec![make_tool("get_lens_data", only_when_lenses)]);
        // Distinguishing "unknown" from "disabled" lets the chat loop give
        // the LLM a better error message.
        assert!(registry.get("get_lens_data", &db).is_none());
        assert!(registry.lookup("get_lens_data").is_some());
    }

    #[tokio::test]
    async fn execute_returns_text_in_tool_output() {
        let db = Database::new_for_testing().expect("test db");
        let db = Arc::new(db);
        let categories: Vec<String> = Vec::new();
        let tool = make_tool("alpha", always);
        let ctx = ToolCtx {
            db: &db,
            account_id: "acct",
            categories: &categories,
            page: None,
        };
        let out = tool.execute(&ctx, serde_json::json!({})).await.expect("ok");
        assert_eq!(out.text, "alpha ran");
        assert!(out.effects.is_empty());
    }

    struct FakeToolWithSummary;
    #[async_trait]
    impl Tool for FakeToolWithSummary {
        fn name(&self) -> &'static str {
            "fake_summary"
        }
        fn description(&self) -> &'static str {
            "full long description for the LLM function-calling menu"
        }
        fn prompt_summary(&self) -> &'static str {
            "short summary for the system prompt"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({
                "type": "object",
                "properties": {"q": {"type": "string"}, "limit": {"type": "integer"}},
                "required": ["q"],
            })
        }
        async fn execute(&self, _ctx: &ToolCtx<'_>, _args: serde_json::Value) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput::text("ran"))
        }
    }

    #[test]
    fn render_system_prompt_section_uses_summary_and_arg_signature() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![Arc::new(FakeToolWithSummary)]);
        let section = registry.render_system_prompt_section(&db);
        assert!(section.starts_with("Tools:\n"));

        // Split the rendering into its two distinct regions: the human-readable
        // `Tools:` summary block (kept terse for the model's quick-reference
        // reading) and the structured `<tools>` JSON catalogue (consumed by
        // Qwen 3 as its training-pinned tool-call schema, MUST include the
        // full description for correct tool selection).
        let (summary, structured) = section.split_once("<tools>").unwrap_or((section.as_str(), ""));

        // Required arg has no `?`; optional arg has `?` suffix. Order
        // follows serde_json::Map's default sort, so just assert presence.
        assert!(summary.contains("fake_summary("), "missing tool name: {summary}");
        assert!(summary.contains("limit?"), "missing optional arg: {summary}");
        assert!(
            summary.contains(", q)") || summary.contains("(q,") || summary.contains("(q)"),
            "missing required arg without ?: {summary}"
        );
        // Conversational summary uses the SHORT prompt_summary.
        assert!(
            summary.contains("short summary for the system prompt"),
            "wrong summary; got: {summary}"
        );
        // The full description must NOT leak into the conversational block —
        // that's the original tightness goal of this test.
        assert!(
            !summary.contains("full long description"),
            "leaked description into conversational summary: {summary}"
        );
        // …but the structured <tools> block IS expected to carry it (Qwen
        // selects tools based on the long description, so this is correct).
        assert!(
            structured.contains("full long description"),
            "structured tools block missing description: {structured}"
        );
    }

    #[test]
    fn switched_on_skills_add_nothing_to_the_system_prompt() {
        // Skills run only through `/name`, so the model is never told which
        // exist. The prefix stays the one an install without skills sends.
        let tmp = tempfile::tempdir().expect("tmp");
        let db = Database::new(tmp.path().to_path_buf()).expect("db");
        let registry = ToolRegistry::with_tools(vec![Arc::new(load_skill::LoadSkillTool)]);
        db.set_preference(crate::services::skills::SKILLS_ENABLED_PREF, "false")
            .expect("pref");
        let before = registry.render_system_prompt_section(&db);

        db.set_preference(crate::services::skills::SKILLS_ENABLED_PREF, "true")
            .expect("pref");
        crate::services::skills::set_bundled_skill_enabled(&db, "inbox-triage", true).expect("bundled");
        let dir = tmp
            .path()
            .join(crate::services::skills::SKILLS_DIR)
            .join("vendor-reply");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            dir.join(crate::services::skills::SKILL_FILE),
            "---\nname: vendor-reply\ndescription: Reply to vendor quotes.\n---\nBe brief.",
        )
        .expect("write");

        assert_eq!(registry.render_system_prompt_section(&db), before);
    }

    #[test]
    fn a_skill_with_reference_files_adds_the_tool_but_no_description() {
        let tmp = tempfile::tempdir().expect("tmp");
        let db = Database::new(tmp.path().to_path_buf()).expect("db");
        db.set_preference(crate::services::skills::SKILLS_ENABLED_PREF, "true")
            .expect("pref");
        let dir = tmp
            .path()
            .join(crate::services::skills::SKILLS_DIR)
            .join("vendor-reply");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            dir.join(crate::services::skills::SKILL_FILE),
            "---\nname: vendor-reply\ndescription: Reply to vendor quotes.\n---\nBe brief.",
        )
        .expect("write");
        std::fs::write(dir.join("tone.md"), "Formal.").expect("write");

        let registry = ToolRegistry::with_tools(vec![Arc::new(load_skill::LoadSkillTool)]);
        let section = registry.render_system_prompt_section(&db);
        assert!(section.contains("  - load_skill("), "{section}");
        assert!(!section.contains("Reply to vendor quotes."), "{section}");
        assert!(!section.contains("Be brief."), "{section}");
    }

    #[test]
    fn render_system_prompt_section_omits_gated_tools() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("lenses_enabled", "false").expect("pref");
        let registry = ToolRegistry::with_tools(vec![
            Arc::new(FakeToolWithSummary),
            make_tool("hidden", only_when_lenses),
        ]);
        let section = registry.render_system_prompt_section(&db);
        assert!(section.contains("fake_summary"));
        assert!(!section.contains("hidden"), "gated tool leaked: {section}");
    }

    #[test]
    fn render_system_prompt_section_includes_qwen_tools_block() {
        // Qwen 3 was trained to consume a `<tools>…</tools>` JSON block in the
        // system message; without it (lost when llama-cpp-2 0.1.147 dropped the
        // OAI compat layer that used to inject this via the Jinja template) the
        // model emits inconsistent tool-call shapes turn-to-turn. Asserts both:
        //   1. The wrapper tags are present.
        //   2. The JSON shape inside matches the OAI function-tool format
        //      (`{"type":"function","function":{"name":…,…}}`), since that is
        //      the format the model's training pinned.
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![Arc::new(FakeToolWithSummary)]);
        let section = registry.render_system_prompt_section(&db);
        assert!(section.contains("<tools>\n"), "missing opening tag: {section}");
        assert!(section.contains("\n</tools>"), "missing closing tag: {section}");
        // The inner JSON must keep the `{type, function:{name, description, parameters}}`
        // OAI shape — that's what Qwen 3 expects as the tool-call training schema.
        assert!(
            section.contains(r#""type":"function""#),
            "missing function-tool wrapper: {section}"
        );
        assert!(
            section.contains(r#""name":"fake_summary""#),
            "missing tool name in JSON block: {section}"
        );
    }

    #[test]
    fn render_system_prompt_section_omits_tools_block_when_registry_empty() {
        // No tools enabled → no <tools> wrapper (avoids an empty block that
        // would just confuse the model).
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![]);
        let section = registry.render_system_prompt_section(&db);
        assert!(
            !section.contains("<tools>"),
            "empty registry leaked tools tag: {section}"
        );
        assert!(!section.contains("</tools>"));
    }

    #[test]
    fn tool_arg_signature_handles_no_properties() {
        let schema = serde_json::json!({"type": "object", "properties": {}, "required": []});
        assert_eq!(tool_arg_signature(&schema), "");
    }

    #[test]
    fn tool_arg_signature_marks_optional_args() {
        let schema = serde_json::json!({
            "type": "object",
            "properties": {"a": {}, "b": {}, "c": {}},
            "required": ["a"],
        });
        let sig = tool_arg_signature(&schema);
        assert!(sig.contains("a"));
        assert!(!sig.contains("a?"));
        assert!(sig.contains("b?"));
        assert!(sig.contains("c?"));
    }

    #[test]
    fn tool_effect_serialises_with_kind_tag() {
        // The frontend's chat-tool-effect listener switches on `kind`, so the
        // tagged JSON shape is load-bearing. Lock it in — including the field
        // names the React side reads off the payload (camelCase).
        let effect = ToolEffect::OpenComposer {
            draft_id: "abc-123".into(),
            account_id: "acc".into(),
            email_id: Some("eml-7".into()),
            to_addresses: vec!["a@x.com".into()],
            subject: "Hi".into(),
            body: "body".into(),
        };
        let v = serde_json::to_value(&effect).expect("serialize");
        assert_eq!(v["kind"], "openComposer");
        assert_eq!(v["draftId"], "abc-123");
        assert_eq!(v["accountId"], "acc");
        // Replies carry the inbound email id so the frontend can route the
        // draft to the inline reply inside that thread instead of opening
        // a standalone compose tab.
        assert_eq!(v["emailId"], "eml-7");
        assert_eq!(v["toAddresses"][0], "a@x.com");
        assert_eq!(v["subject"], "Hi");
        assert_eq!(v["body"], "body");
    }

    #[test]
    fn tool_effect_omits_email_id_for_new_drafts() {
        // New-mail drafts have no thread to attach to. The field is skipped
        // (not emitted as `null`) so the frontend treats absence as "open a
        // standalone compose tab" without needing a null check.
        let effect = ToolEffect::OpenComposer {
            draft_id: "abc-123".into(),
            account_id: "acc".into(),
            email_id: None,
            to_addresses: vec!["a@x.com".into()],
            subject: "Hi".into(),
            body: "body".into(),
        };
        let v = serde_json::to_value(&effect).expect("serialize");
        assert!(v.get("emailId").is_none(), "emailId must be omitted, got: {v}");
    }

    // ── Tool dispatch (integration) ─────────────────────────────────────
    //
    // These tests exercise `execute_tool` end-to-end against an in-memory
    // SQLite DB. They do NOT call Ollama — each test invokes `execute_tool`
    // with the same JSON arguments an LLM would produce, so we verify:
    //   - the chat tool contract (arg names, required filters, date parsing);
    //   - the DB methods backing each tool;
    //   - the string format returned to the model (which the report also shows).

    // `Database`/`Arc` come from the module-level `use super::*;`.
    use crate::services::chat::turn::execute_tool;
    use rusqlite::params;

    /// Build a test DB with the extra tables the chat tools need beyond what
    /// `Database::new_for_testing()` provides (email_bodies / attachments /
    /// email_attachment_meta). The production schema is the source of truth;
    /// these CREATE statements mirror it closely enough to exercise the tools.
    fn tools_test_db() -> Arc<Database> {
        let db = Database::new_for_testing().expect("test DB");
        db.connection()
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS email_bodies (
                     email_id TEXT PRIMARY KEY,
                     body TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS email_attachment_meta (
                     id TEXT PRIMARY KEY,
                     email_id TEXT NOT NULL,
                     account_id TEXT NOT NULL,
                     provider_attachment_id TEXT NOT NULL DEFAULT '',
                     filename TEXT NOT NULL,
                     mime_type TEXT NOT NULL,
                     file_size INTEGER NOT NULL DEFAULT 0,
                     file_path TEXT
                 );
                 CREATE TABLE IF NOT EXISTS attachments (
                     id TEXT PRIMARY KEY,
                     account_id TEXT NOT NULL,
                     email_id TEXT NOT NULL,
                     rule_id TEXT NOT NULL,
                     gmail_attachment_id TEXT NOT NULL,
                     filename TEXT NOT NULL,
                     mime_type TEXT NOT NULL,
                     file_size INTEGER NOT NULL,
                     file_path TEXT NOT NULL,
                     tags_json TEXT NOT NULL DEFAULT '[]',
                     sender_email TEXT NOT NULL,
                     subject TEXT NOT NULL,
                     email_timestamp INTEGER NOT NULL,
                     created_at INTEGER NOT NULL
                 );",
            )
            .expect("extra tables");
        Arc::new(db)
    }

    /// Insert a full email row (and its FTS + body side-tables) for tool tests.
    #[allow(clippy::too_many_arguments)]
    fn seed_email(
        db: &Database,
        id: &str,
        account: &str,
        thread_id: &str,
        sender: &str,
        sender_email: &str,
        subject: &str,
        body: &str,
        timestamp: i64,
    ) {
        let sender_domain = sender_email
            .rsplit_once('@')
            .map(|(_, d)| d.to_lowercase())
            .unwrap_or_default();
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
                 VALUES (?1, 'gmail', ?1, 'Test', 0)",
            params![account],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails
             (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
              recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,'[]','[]','snip',?8,0,'primary',0)",
            params![
                id,
                account,
                thread_id,
                subject,
                sender,
                sender_email,
                sender_domain,
                timestamp,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails_fts(email_id, subject, sender, body) VALUES (?1,?2,?3,?4)",
            params![id, subject, sender, body],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO email_bodies(email_id, body) VALUES (?1,?2)",
            params![id, body],
        )
        .unwrap();
    }

    /// Variant of `seed_email` that lets a test pick the email's category,
    /// used to exercise the Primary/Updates/Other grouping in search results.
    #[allow(clippy::too_many_arguments)]
    fn seed_email_with_category(
        db: &Database,
        id: &str,
        account: &str,
        thread_id: &str,
        sender: &str,
        sender_email: &str,
        subject: &str,
        body: &str,
        timestamp: i64,
        category: &str,
    ) {
        let sender_domain = sender_email
            .rsplit_once('@')
            .map(|(_, d)| d.to_lowercase())
            .unwrap_or_default();
        let conn = db.connection();
        conn.execute(
            "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
                 VALUES (?1, 'gmail', ?1, 'Test', 0)",
            params![account],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails
             (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
              recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,'[]','[]','snip',?8,0,?9,0)",
            params![
                id,
                account,
                thread_id,
                subject,
                sender,
                sender_email,
                sender_domain,
                timestamp,
                category,
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO emails_fts(email_id, subject, sender, body) VALUES (?1,?2,?3,?4)",
            params![id, subject, sender, body],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO email_bodies(email_id, body) VALUES (?1,?2)",
            params![id, body],
        )
        .unwrap();
    }

    fn arg(json: serde_json::Value) -> serde_json::Value {
        json
    }

    // ── search_contacts ─────────────────────────────────────────────────

    /// "who am I still owing a reply to?" listed every thread as "from
    /// Ulises" with invented `email://` ids: the tool printed thread ids and
    /// summaries only, so there was no sender to name and no email to link.
    #[test]
    fn list_open_threads_names_the_latest_inbound_sender_and_email() {
        let db = tools_test_db();
        seed_email(
            &db,
            "in-1",
            "acc",
            "t1",
            "Nadia Brunner",
            "nadia@example.org",
            "Second account?",
            "q",
            100,
        );
        seed_email(
            &db,
            "in-2",
            "acc",
            "t1",
            "Nadia Brunner",
            "nadia@example.org",
            "Re: Second account?",
            "q",
            300,
        );
        seed_email(&db, "out-1", "acc", "t1", "Me", "acc", "Re: Second account?", "a", 200);
        db.upsert_thread_state(&crate::models::ThreadState {
            account_id: "acc".into(),
            thread_id: "t1".into(),
            awaiting: "user".into(),
            last_inbound_at: Some(300),
            last_outbound_at: Some(200),
            last_touched_at: 300,
            summary: Some("How do I add a second account?".into()),
            commitment: None,
            deadline_at: None,
            participants: vec!["nadia@example.org".into()],
            updated_at: 300,
        })
        .expect("thread state");

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "list_open_threads",
            &arg(serde_json::json!({"awaiting": "user"})),
        );
        assert!(out.contains("from=\"Nadia Brunner <nadia@example.org>\""), "{out}");
        assert!(
            out.contains("email_id=in-2"),
            "latest inbound, not the user's own reply: {out}"
        );
    }

    #[test]
    fn search_contacts_resolves_name_plus_domain() {
        let db = tools_test_db();
        seed_email(
            &db,
            "e1",
            "acc",
            "t1",
            "Alice Smith",
            "alice.smith@emailops.com",
            "hola",
            "body",
            100,
        );
        seed_email(
            &db,
            "e2",
            "acc",
            "t2",
            "Alice Jones",
            "alice@other.com",
            "hi",
            "body",
            200,
        );
        seed_email(&db, "e3", "acc", "t3", "Ana", "ana@emailops.com", "hi", "body", 300);

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_contacts",
            &arg(serde_json::json!({ "query": "alice de emailops" })),
        );
        // Must surface alice.smith@emailops.com (name="alice", domain="emailops")
        // and NOT alice@other.com (no emailops) or ana@emailops.com (no alice).
        assert!(out.contains("alice.smith@emailops.com"), "output was: {}", out);
        assert!(!out.contains("alice@other.com"), "output was: {}", out);
        assert!(!out.contains("ana@emailops.com"), "output was: {}", out);
    }

    #[test]
    fn search_contacts_ignores_stop_words_and_punctuation() {
        let db = tools_test_db();
        seed_email(
            &db,
            "e1",
            "acc",
            "t1",
            "Maria Dolores",
            "mdolores@acme.com",
            "s",
            "b",
            1,
        );
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_contacts",
            &arg(serde_json::json!({ "query": "de la maria, dolores!" })),
        );
        assert!(out.contains("mdolores@acme.com"), "output was: {}", out);
    }

    #[test]
    fn search_contacts_empty_query_errors() {
        let db = tools_test_db();
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_contacts",
            &arg(serde_json::json!({ "query": "  " })),
        );
        assert!(out.starts_with("Error:"), "expected error, got: {}", out);
    }

    #[test]
    fn search_contacts_no_match_returns_explanatory_string() {
        let db = tools_test_db();
        seed_email(&db, "e1", "acc", "t1", "Alice", "alice@example.com", "s", "b", 1);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_contacts",
            &arg(serde_json::json!({ "query": "nonexistent_person_xyz" })),
        );
        assert!(out.contains("No contacts matched"), "output was: {}", out);
    }

    // ── search_emails ───────────────────────────────────────────────────

    #[test]
    fn search_emails_requires_at_least_one_filter() {
        let db = tools_test_db();
        let out = execute_tool(&db, "acc", &[], "search_emails", &arg(serde_json::json!({})));
        assert!(out.starts_with("Error:"), "expected error, got: {}", out);
    }

    #[test]
    fn search_emails_by_from_filter_finds_sender() {
        let db = tools_test_db();
        seed_email(
            &db,
            "e1",
            "acc",
            "t1",
            "Alice Smith",
            "alice.smith@emailops.com",
            "contrato",
            "cuerpo del email",
            100,
        );
        seed_email(
            &db,
            "e2",
            "acc",
            "t2",
            "Other Person",
            "other@other.com",
            "spam",
            "body",
            200,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "alice.smith@emailops.com", "limit": 5 })),
        );
        assert!(out.contains("id=e1"), "output was: {}", out);
        assert!(!out.contains("id=e2"), "output was: {}", out);
    }

    /// A search row is one representative per thread, so a six-message
    /// exchange shows up as a single row. The row must carry the thread's
    /// size and the output must say how to read the rest; otherwise the
    /// model summarises the whole exchange from that one message.
    #[test]
    fn search_emails_row_reports_thread_size_and_hints_get_thread() {
        let db = tools_test_db();
        seed_email(&db, "m1", "acc", "t1", "Me", "me@example.com", "Launch", "first", 100);
        seed_email(
            &db,
            "m2",
            "acc",
            "t1",
            "Ana Ruiz",
            "ana@example.com",
            "Re: Launch",
            "reply",
            200,
        );
        seed_email(
            &db,
            "m3",
            "acc",
            "t1",
            "Me",
            "me@example.com",
            "Re: Launch",
            "follow-up",
            300,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "ana@example.com" })),
        );
        assert!(out.contains("id=m2"), "output was: {}", out);
        assert!(out.contains("messages=3"), "output was: {}", out);
        assert!(out.contains("get_thread(thread_id)"), "output was: {}", out);
    }

    #[test]
    fn search_emails_single_message_thread_has_no_thread_size_or_hint() {
        let db = tools_test_db();
        seed_email(
            &db,
            "s1",
            "acc",
            "t1",
            "Ana Ruiz",
            "ana@example.com",
            "Hello",
            "hi",
            100,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "ana@example.com" })),
        );
        assert!(out.contains("id=s1"), "output was: {}", out);
        assert!(!out.contains("messages="), "output was: {}", out);
        assert!(!out.contains("get_thread"), "output was: {}", out);
    }

    /// The count must match what `get_thread` returns, or the model expects
    /// messages the follow-up call never delivers.
    #[test]
    fn search_emails_thread_size_skips_deleted_messages() {
        let db = tools_test_db();
        seed_email(&db, "m1", "acc", "t1", "Me", "me@example.com", "Launch", "first", 100);
        seed_email(
            &db,
            "m2",
            "acc",
            "t1",
            "Ana Ruiz",
            "ana@example.com",
            "Re: Launch",
            "reply",
            200,
        );
        seed_email(
            &db,
            "m3",
            "acc",
            "t1",
            "Me",
            "me@example.com",
            "Re: Launch",
            "follow-up",
            300,
        );
        db.connection()
            .execute("UPDATE emails SET is_deleted = 1 WHERE id = 'm1'", [])
            .unwrap();

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "ana@example.com" })),
        );
        assert!(out.contains("messages=2"), "output was: {}", out);
    }

    #[test]
    fn search_emails_with_bodies_row_reports_thread_size() {
        let db = tools_test_db();
        seed_email(&db, "m1", "acc", "t1", "Me", "me@example.com", "Launch", "first", 100);
        seed_email(
            &db,
            "m2",
            "acc",
            "t1",
            "Ana Ruiz",
            "ana@example.com",
            "Re: Launch",
            "reply",
            200,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "ana@example.com", "with_bodies": true })),
        );
        assert!(out.contains("body:"), "output was: {}", out);
        assert!(out.contains("messages=2"), "output was: {}", out);
    }

    /// Regression: `search_emails(from=alice)` used to return the latest email
    /// in any thread containing a alice message — which for a reply chain is the
    /// user's own reply TO alice, not alice's email. The tool must return the
    /// email actually FROM alice (the matching email) even when the reply is
    /// newer in the same thread.
    #[test]
    fn search_emails_from_filter_returns_matching_email_not_reply() {
        let db = tools_test_db();
        // Same thread: alice wrote first (t=100), user replied later (t=200).
        seed_email(
            &db,
            "alice_msg",
            "acc",
            "thread-1",
            "Alice Smith",
            "alice.smith@emailops.com",
            "contrato firma",
            "hola, aqui el contrato",
            100,
        );
        seed_email(
            &db,
            "user_reply",
            "acc",
            "thread-1",
            "Me",
            "me@mine.com",
            "Re: contrato firma",
            "gracias, lo reviso",
            200,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "alice.smith@emailops.com", "limit": 5 })),
        );
        assert!(
            out.contains("id=alice_msg"),
            "expected alice's email to be returned; output was: {}",
            out
        );
        assert!(
            !out.contains("id=user_reply"),
            "must NOT return the user's reply (not from alice); output was: {}",
            out
        );
    }

    /// Same regression but exercised through the general (no-from_match) path
    /// using a `query` search. Guarantees the fix also covers the `query`-only
    /// code path, not just the sender-indexed fast path.
    #[test]
    fn search_emails_query_returns_matching_email_not_reply() {
        let db = tools_test_db();
        seed_email(
            &db,
            "match_msg",
            "acc",
            "thread-q",
            "Alice",
            "alice@emailops.com",
            "quarterly_keyword_marker",
            "body with keyword unique_body_token_xyz",
            100,
        );
        seed_email(
            &db,
            "later_reply",
            "acc",
            "thread-q",
            "Me",
            "me@mine.com",
            "Re: unrelated",
            "reply text without the marker",
            200,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "query": "unique_body_token_xyz", "limit": 5 })),
        );
        assert!(
            out.contains("id=match_msg"),
            "expected the matching email; output was: {}",
            out
        );
        assert!(
            !out.contains("id=later_reply"),
            "must NOT return the later non-matching reply; output was: {}",
            out
        );
    }

    /// Regression: an explicit `from:` lookup must return that sender's NEWEST
    /// email regardless of Gmail category. A chat turn scopes retrieval to
    /// `categories=["primary"]` by default — that scope is meant for broad RAG
    /// queries, not for an explicit sender lookup. A newsletter sender whose
    /// newest mail lands in `updates` was wrongly hidden, so `from:X limit:1`
    /// returned an older `primary` email instead of the genuinely latest one.
    #[test]
    fn search_emails_from_filter_ignores_category_scope() {
        let db = tools_test_db();
        // Older email from the sender, category=primary.
        seed_email_with_category(
            &db,
            "old_primary",
            "acc",
            "t-old",
            "Team Hackers",
            "teamhackers@substack.com",
            "Older issue",
            "body",
            100,
            "primary",
        );
        // Newer email from the same sender, category=updates (the real latest).
        seed_email_with_category(
            &db,
            "new_updates",
            "acc",
            "t-new",
            "Team Hackers",
            "teamhackers@substack.com",
            "Latest issue",
            "body",
            200,
            "updates",
        );

        // Simulate the chat turn default, which scopes retrieval to primary only.
        let categories = vec!["primary".to_string()];
        let out = execute_tool(
            &db,
            "acc",
            &categories,
            "search_emails",
            &arg(serde_json::json!({ "from": "teamhackers@substack.com", "limit": 1 })),
        );
        assert!(
            out.contains("id=new_updates"),
            "explicit from: must return the newest email regardless of category; out:\n{}",
            out
        );
        assert!(
            !out.contains("id=old_primary"),
            "must not fall back to the older primary email; out:\n{}",
            out
        );
    }

    #[test]
    fn mail_received_by_the_user_keeps_the_category_scope() {
        // "qué correos recibí hoy" plans to = the user's own address. That is
        // almost the whole inbox, not a named recipient: a Primary-only chat
        // must not list Updates.
        let db = tools_test_db();
        let me = "me@example.com";
        seed_email_with_category(&db, "p1", me, "t-p", "Ana", "ana@x.com", "Hola", "b", 100, "primary");
        seed_email_with_category(&db, "u1", me, "t-u", "Jobs", "jobs@x.com", "Alert", "b", 200, "updates");
        db.connection()
            .execute("UPDATE emails SET recipients_json = '[\"me@example.com\"]'", [])
            .unwrap();

        let categories = vec!["primary".to_string()];
        let out = execute_tool(
            &db,
            me,
            &categories,
            "search_emails",
            &arg(serde_json::json!({ "to": me, "limit": 10 })),
        );
        assert!(out.contains("id=p1"), "out:\n{out}");
        assert!(
            !out.contains("id=u1"),
            "Updates leaked past a Primary scope; out:\n{out}"
        );
    }

    fn tag_email(db: &Database, email_id: &str, tag_type: &str, tag_value: &str) {
        db.connection()
            .execute(
                "INSERT INTO email_tags (email_id, tag_type, tag_value, confidence, created_at) VALUES (?1, ?2, ?3, 1.0, 0)",
                params![email_id, tag_type, tag_value],
            )
            .unwrap();
    }

    fn mark_spam(db: &Database, email_id: &str, account: &str) {
        db.connection()
            .execute(
                "INSERT INTO email_junk
                 (email_id, account_id, spam_score, phish_score, gray_score, band, primary_kind,
                  reasons_json, method, model_version, scored_at, user_override)
                 VALUES (?1, ?2, 0.9, 0.0, 0.0, 'junk', 'spam', '[]', 'deterministic', 1, 0, NULL)",
                params![email_id, account],
            )
            .unwrap();
    }

    /// "el correo más antiguo que tengo sin leer": read state is a filter of
    /// its own, pushed into SQL so `order=oldest limit=1` returns the oldest
    /// UNREAD email (a post-filter would drop the oldest read one and return
    /// nothing). Works alone (date-only path) and with a sender (text path),
    /// and every unread row says so.
    #[test]
    fn search_emails_unread_filter_returns_the_oldest_unread() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(&db, "e1", "acc", "t1", "Ana", "ana@example.com", "Uno", "a", t + 100);
        seed_email(&db, "e2", "acc", "t2", "Ana", "ana@example.com", "Dos", "b", t + 200);
        seed_email(&db, "e3", "acc", "t3", "Ana", "ana@example.com", "Tres", "c", t + 300);
        db.connection()
            .execute("UPDATE emails SET is_read = 1 WHERE id = 'e1'", [])
            .unwrap();

        for args in [
            serde_json::json!({ "unread": true, "order": "oldest", "limit": 1 }),
            serde_json::json!({ "from": "ana@example.com", "unread": true, "order": "oldest", "limit": 1 }),
        ] {
            let out = execute_tool(&db, "acc", &[], "search_emails", &arg(args.clone()));
            assert!(out.contains("id=e2"), "oldest unread for {args}: {out}");
            assert!(!out.contains("id=e1"), "a read email must not match {args}: {out}");
            assert!(out.contains(" unread"), "unread rows are marked: {out}");
        }
        // Without the filter the oldest overall (read) email wins, unmarked.
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "ana@example.com", "order": "oldest", "limit": 1 })),
        );
        assert!(out.contains("id=e1") && !out.contains(" unread"), "{out}");
    }

    /// Models sometimes quote scalars (`"unread":"true"`, `"limit":"1"`).
    /// Dispatch reads them as the type the tool's schema declares, so the
    /// filter applies instead of being silently dropped.
    #[test]
    fn dispatch_reads_quoted_scalars_as_their_schema_type() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(&db, "e1", "acc", "t1", "Ana", "ana@example.com", "Uno", "a", t + 100);
        seed_email(&db, "e2", "acc", "t2", "Ana", "ana@example.com", "Dos", "b", t + 200);
        seed_email(&db, "e3", "acc", "t3", "Ana", "ana@example.com", "Tres", "c", t + 300);
        db.connection()
            .execute("UPDATE emails SET is_read = 1 WHERE id = 'e1'", [])
            .unwrap();

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "unread": "true", "order": "oldest", "limit": "1" })),
        );
        assert!(out.contains("id=e2"), "{out}");
        assert!(!out.contains("id=e1") && !out.contains("id=e3"), "{out}");
    }

    /// Qwen 3.6 35B nested its arguments under the schema's own wrapper key:
    /// `search_emails({"parameters":{"unread":true,…}})`. The tool saw no
    /// filter and rejected the call three rounds in a row.
    #[test]
    fn dispatch_unwraps_arguments_nested_under_an_undeclared_key() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(&db, "e1", "acc", "t1", "Ana", "ana@example.com", "Uno", "a", t + 100);
        seed_email(&db, "e2", "acc", "t2", "Ana", "ana@example.com", "Dos", "b", t + 200);
        db.connection()
            .execute("UPDATE emails SET is_read = 1 WHERE id = 'e1'", [])
            .unwrap();

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "parameters": { "unread": true, "order": "oldest", "limit": 1 } })),
        );
        assert!(out.contains("id=e2") && !out.contains("id=e1"), "{out}");
    }

    /// Qwen 3.6 35B wrapped its arguments in a one-element array:
    /// `search_emails([{"from":"Rafael",…}])`. The tool saw no filter and
    /// rejected the call, and the turn asked the user to clarify instead.
    #[test]
    fn dispatch_unwraps_arguments_wrapped_in_a_one_element_array() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(&db, "e1", "acc", "t1", "Ana", "ana@example.com", "Uno", "a", t + 100);
        seed_email(&db, "e2", "acc", "t2", "Bea", "bea@example.com", "Dos", "b", t + 200);

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!([{ "from": "ana@example.com", "limit": 5 }])),
        );
        assert!(out.contains("id=e1") && !out.contains("id=e2"), "{out}");
    }

    #[test]
    fn unwrap_nested_args_leaves_arrays_that_are_not_one_declared_object() {
        let schema = serde_json::json!({ "type": "object", "properties": {
            "from": { "type": "string" },
            "limit": { "type": "integer" },
        }});
        for untouched in [
            serde_json::json!([{ "from": "a" }, { "from": "b" }]),
            serde_json::json!([{ "sender": "a" }]),
            serde_json::json!([]),
            serde_json::json!(["a"]),
        ] {
            let mut args = untouched.clone();
            unwrap_nested_args(&mut args, &schema);
            assert_eq!(args, untouched);
        }
    }

    #[test]
    fn unwrap_nested_args_lifts_only_a_lone_undeclared_wrapper_of_declared_keys() {
        let schema = serde_json::json!({ "type": "object", "properties": {
            "unread": { "type": "boolean" },
            "limit": { "type": "integer" },
            "filter": { "type": "object" },
        }});
        let mut wrapped = serde_json::json!({ "input": { "unread": true, "limit": 1 } });
        unwrap_nested_args(&mut wrapped, &schema);
        assert_eq!(wrapped, serde_json::json!({ "unread": true, "limit": 1 }));

        for keep in [
            // The wrapper is a real parameter of the tool.
            serde_json::json!({ "filter": { "unread": true } }),
            // An inner key the tool does not declare: not a wrapped call.
            serde_json::json!({ "input": { "unread": true, "bogus": 1 } }),
            // The wrapper sits beside other arguments.
            serde_json::json!({ "input": { "unread": true }, "limit": 1 }),
            // Nothing wrapped.
            serde_json::json!({ "unread": true }),
        ] {
            let mut args = keep.clone();
            unwrap_nested_args(&mut args, &schema);
            assert_eq!(args, keep);
        }
    }

    #[test]
    fn coerce_args_to_schema_converts_only_declared_scalar_strings() {
        let schema = serde_json::json!({ "type": "object", "properties": {
            "unread": { "type": "boolean" },
            "limit": { "type": "integer" },
            "from": { "type": "string" },
        }});
        let mut args = serde_json::json!({
            "unread": "True", "limit": " 5 ", "from": "7", "extra": "true",
        });
        coerce_args_to_schema(&mut args, &schema);
        assert_eq!(
            args,
            serde_json::json!({ "unread": true, "limit": 5, "from": "7", "extra": "true" })
        );

        // A string that is not a valid value for the declared type stays as
        // it was, so the tool's own validation still reports it.
        let mut bad = serde_json::json!({ "unread": "yes", "limit": "many" });
        coerce_args_to_schema(&mut bad, &schema);
        assert_eq!(bad, serde_json::json!({ "unread": "yes", "limit": "many" }));
    }

    /// "últimos correos de prospects": the literal word matches nothing, but
    /// the classifier already knows a prospect (intent introduction /
    /// question / request). The tool exposes that as a filter.
    #[test]
    fn an_intent_filter_does_not_match_a_company_tag_with_the_same_name() {
        // The clause compared `tag_value` alone, so `intent=billing` also
        // matched the company tag "billing" — a vendor's whole mailbox came
        // back as if the classifier had called it billing mail.
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(
            &db,
            "tagged",
            "acc",
            "t1",
            "Ana",
            "ana@example.com",
            "Factura",
            "hola",
            t + 100,
        );
        seed_email(
            &db,
            "company",
            "acc",
            "t2",
            "Billing Inc",
            "hi@billing.com",
            "Hola",
            "hola",
            t + 200,
        );
        tag_email(&db, "tagged", "intent", "billing");
        tag_email(&db, "company", "company", "billing");

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "intent": "billing" })),
        );

        // The company still shows up — the tag is a preference, not a gate —
        // but behind the classified one, and the note says only one carries it.
        assert!(
            out.starts_with("(1 emails carry the tags asked for"),
            "the company must not count as billing intent; out:\n{out}"
        );
        let tagged = out.find("id=tagged").expect("classified email listed");
        let company = out.find("id=company").expect("company email listed behind it");
        assert!(tagged < company, "the classified email leads; out:\n{out}");
    }

    #[test]
    fn search_emails_filters_by_classification_intent_and_topic() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(
            &db,
            "lead",
            "acc",
            "t1",
            "Ana",
            "ana@example.com",
            "Posible colaboración",
            "hola",
            t + 100,
        );
        seed_email(
            &db,
            "promo",
            "acc",
            "t2",
            "Shop",
            "shop@example.com",
            "50% off",
            "sale",
            t + 200,
        );
        seed_email(
            &db,
            "q",
            "acc",
            "t3",
            "Bob",
            "bob@example.com",
            "Cost?",
            "how much",
            t + 300,
        );
        tag_email(&db, "lead", "intent", "introduction");
        tag_email(&db, "lead", "topic", "sales");
        tag_email(&db, "promo", "intent", "promotion");
        tag_email(&db, "q", "intent", "question");
        tag_email(&db, "q", "topic", "sales");

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "intent": "introduction" })),
        );
        // Tagged first, the rest behind: an email carries ONE intent, so
        // "introduction" is a preference over the others, not a wall.
        assert!(out.starts_with("(1 emails carry the tags asked for"), "{out}");
        let lead = out.find("id=lead").expect("the tagged lead is listed");
        for other in ["id=promo", "id=q"] {
            let pos = out.find(other).expect("the rest follow the tagged block");
            assert!(lead < pos, "the tagged email leads; {out}");
        }

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "intent": "question", "topic": "sales" })),
        );
        // Both tags asked for: `q` carries them, so it leads.
        assert!(out.contains("id=q"), "{out}");
        let q = out.find("id=q").expect("the doubly tagged email is listed");
        let lead = out.find("id=lead").expect("the others follow");
        assert!(q < lead, "both filters hold on q, so it comes first: {out}");

        // Priority is its own tag, independent of intent: an email can be an
        // urgent promotion, and asking for both puts it first.
        tag_email(&db, "promo", "priority", "urgent");
        tag_email(&db, "q", "priority", "urgent");
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "priority": "urgent", "intent": "promotion" })),
        );
        assert!(out.starts_with("(1 emails carry the tags asked for"), "{out}");
        let promo = out.find("id=promo").expect("the urgent promotion is listed");
        let q = out.find("id=q").expect("the rest follow");
        assert!(promo < q, "both tags hold on promo, so it leads: {out}");

        let schema = super::search_emails::SearchEmailsTool.parameters_schema();
        assert_eq!(
            schema["properties"]["priority"]["enum"],
            serde_json::json!(["urgent", "normal", "low"])
        );
        for key in ["intent", "topic", "priority", "with_bodies"] {
            assert!(schema["properties"].get(key).is_some(), "schema must offer {key}");
        }
    }

    /// Mail the junk detector called spam or phishing never surfaces in a
    /// chat search (an SEO cold email flagged spam was listed as a prospect).
    #[test]
    fn chat_search_excludes_spam_flagged_mail() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(
            &db,
            "ok",
            "acc",
            "t1",
            "Ana",
            "ana@example.com",
            "Hello",
            "hola",
            t + 100,
        );
        seed_email(
            &db,
            "bad",
            "acc",
            "t2",
            "Seo",
            "seo@example.com",
            "Grow your traffic",
            "seo",
            t + 200,
        );
        mark_spam(&db, "bad", "acc");

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "since": "2026-04-17", "until": "2026-04-18" })),
        );
        assert!(out.contains("id=ok") && !out.contains("id=bad"), "{out}");
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "query": "traffic" })),
        );
        assert!(!out.contains("id=bad"), "keyword path too: {out}");

        // The app's own search box still reaches it: only chat drops junk.
        let app = db
            .search_emails("acc", "traffic", None, None, None, None, None, None, None, 10)
            .expect("search");
        assert!(app.iter().any(|e| e.id == "bad"));
    }

    /// A reply row shows what the reply adds, not the earlier message it
    /// repeats — even pasted with no "On … wrote:" marker to cut at.
    #[test]
    fn search_emails_with_bodies_shows_a_replys_new_content_only() {
        use crate::services::thread_reader::fixtures::{REPLY_NEW, REQUEST};
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(
            &db,
            "q1",
            "acc",
            "t9",
            "Ana",
            "ana@example.com",
            "Portal budget",
            REQUEST,
            t,
        );
        seed_email(
            &db,
            "q2",
            "acc",
            "t9",
            "Ana",
            "ana@example.com",
            "Re: Portal budget",
            &format!("{REPLY_NEW}\n\n{REQUEST}"),
            t + 100,
        );
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "ana@example.com", "with_bodies": true })),
        );
        assert!(out.contains(REPLY_NEW), "{out}");
        assert!(!out.contains(REQUEST), "the repeated request is not re-read: {out}");
    }

    /// "Emails with Ana": what Ana sent AND what the user sent to her — to
    /// an address that does not carry her name, found through the addresses
    /// her own mail comes from.
    #[test]
    fn search_emails_with_a_person_finds_mail_either_way() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(
            &db,
            "w1",
            "acc",
            "tw1",
            "Ana Ruiz",
            "ar@client.example",
            "Quote request",
            "Can you quote?",
            t,
        );
        seed_email(
            &db,
            "w2",
            "acc",
            "tw2",
            "Me",
            "me@mine.example",
            "My proposal",
            "Here is my quote.",
            t + 100,
        );
        db.connection()
            .execute(
                "UPDATE emails SET recipients_json = '[\"ar@client.example\"]' WHERE id = 'w2'",
                [],
            )
            .unwrap();
        seed_email(
            &db,
            "w3",
            "acc",
            "tw3",
            "Bob",
            "bob@x.example",
            "Other",
            "Unrelated.",
            t + 200,
        );
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "with": "Ana" })),
        );
        assert!(out.contains("w1"), "Ana's own mail: {out}");
        assert!(out.contains("w2"), "mail to her address: {out}");
        assert!(!out.contains("w3"), "{out}");
    }

    /// `with_bodies` lets the model pull cleaned bodies in the same call
    /// instead of one get_email_body round per row.
    #[test]
    fn search_emails_with_bodies_inlines_the_body() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(
            &db,
            "m1",
            "acc",
            "t1",
            "Ana",
            "ana@example.com",
            "Hello",
            "the full body text here",
            t + 100,
        );
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "ana@example.com", "with_bodies": true })),
        );
        assert!(
            out.contains("body:") && out.contains("the full body text here"),
            "{out}"
        );
    }

    /// "¿cuántos correos de X hay?" was answered "25" on a sender with 156
    /// messages: results are capped at `limit` and nothing told the model the
    /// page was only a slice. A full page now carries the total.
    #[test]
    fn search_emails_reports_the_total_when_the_page_is_full() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        for i in 0..30 {
            seed_email(
                &db,
                &format!("m{i}"),
                "acc",
                &format!("t{i}"),
                "Newsletter",
                "news@example.com",
                &format!("Issue {i}"),
                "body",
                t + i as i64,
            );
        }
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "news@example.com", "limit": 25 })),
        );
        assert!(
            out.starts_with("(showing 1-25 of 30 matching threads"),
            "full page must lead with the range and the total; out:\n{out}"
        );
    }

    #[tokio::test]
    async fn next_page_continues_the_previous_search_without_repeating_rows() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        for i in 0..30 {
            seed_email(
                &db,
                &format!("m{i}"),
                "acc",
                &format!("t{i}"),
                "Newsletter",
                "news@example.com",
                &format!("Issue {i}"),
                "body",
                t + i as i64,
            );
        }
        let categories: Vec<String> = Vec::new();
        let page = PageState::default();
        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &categories,
            page: Some(&page),
        };

        let first = search_emails::SearchEmailsTool
            .execute(&ctx, serde_json::json!({ "from": "news@example.com", "limit": 25 }))
            .await
            .expect("first page");
        let second = next_page::NextPageTool
            .execute(&ctx, serde_json::json!({}))
            .await
            .expect("second page");

        assert!(
            second
                .text
                .starts_with("(showing 26-30 of 30 matching threads — this is the last page)"),
            "second page must continue the first and say it is the last; out:\n{}",
            second.text
        );
        assert_eq!(second.email_refs.len(), 5, "30 matches, 25 already shown");
        assert!(
            second.email_refs.iter().all(|id| !first.email_refs.contains(id)),
            "a continuation must not repeat rows from the page before it"
        );

        let exhausted = next_page::NextPageTool
            .execute(&ctx, serde_json::json!({}))
            .await
            .expect("third call");
        assert!(
            exhausted.text.starts_with("No further results"),
            "nothing left to continue; out:\n{}",
            exhausted.text
        );
    }

    #[test]
    fn search_emails_reports_matches_the_intent_filter_cannot_see() {
        // A partially classified mailbox: the tag filter returns 2 rows, but 4
        // more emails from the same sender were never classified. Answering
        // from the 2 alone reads as complete and is not.
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        for i in 0..6 {
            seed_email(
                &db,
                &format!("p{i}"),
                "acc",
                &format!("t{i}"),
                "Lead",
                "lead@example.com",
                &format!("Project inquiry {i}"),
                "body",
                t + i as i64,
            );
        }
        tag_email(&db, "p0", "intent", "introduction");
        tag_email(&db, "p1", "intent", "introduction");

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "lead@example.com", "intent": "introduction" })),
        );

        assert!(
            out.starts_with("(2 emails carry the tags asked for; the 4 rows after them"),
            "the note must separate the tagged rows from the widened ones; out:\n{out}"
        );
        let tagged_first = out.find("id=p1").expect("tagged rows listed");
        let widened = out.find("id=p5").expect("the rest listed behind them");
        assert!(tagged_first < widened, "tagged rows lead; out:\n{out}");
    }

    #[test]
    fn a_tag_nobody_carries_still_answers_with_the_other_matches() {
        // The reported failure: "¿qué correos de BorgBase tengo sin leer?" was
        // planned with intent=notification while those invoices are tagged
        // billing, and the answer became "there are none".
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        for i in 0..3 {
            seed_email(
                &db,
                &format!("inv{i}"),
                "acc",
                &format!("t{i}"),
                "BorgBase",
                "billing@borgbase.com",
                &format!("Invoice {i}"),
                "body",
                t + i as i64,
            );
            tag_email(&db, &format!("inv{i}"), "intent", "billing");
        }

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "billing@borgbase.com", "intent": "notification" })),
        );

        assert!(
            out.starts_with("(no email carries the tags asked for; the 3 rows below"),
            "the wrong tag must not swallow the answer; out:\n{out}"
        );
        assert!(out.contains("id=inv0") && out.contains("id=inv2"), "out:\n{out}");
    }

    #[test]
    fn a_priority_nobody_carries_lists_no_other_mail() {
        // The reported failure: "high-priority mail this week" found no urgent
        // email in the window, got the week's normal and low mail instead, and
        // the model presented those as high priority. Every classified email
        // has exactly one priority, so `normal` is an answer, not a near miss.
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-10-06").unwrap();
        for (i, level) in ["normal", "low", "low"].iter().enumerate() {
            seed_email(
                &db,
                &format!("w{i}"),
                "acc",
                &format!("t{i}"),
                "Vendor",
                "news@vendor.example",
                &format!("Weekly note {i}"),
                "body",
                t + i as i64,
            );
            tag_email(&db, &format!("w{i}"), "priority", level);
        }

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "priority": "urgent", "since": "2026-10-05", "until": "2026-10-11" })),
        );

        for id in ["w0", "w1", "w2"] {
            assert!(!out.contains(&format!("id={id}")), "{id} is not urgent; out:\n{out}");
        }
        assert!(!out.contains("shown instead"), "out:\n{out}");
    }

    #[test]
    fn priority_is_a_gate_while_intent_still_ranks() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-10-06").unwrap();
        for (i, id) in ["promo", "q", "calm"].iter().enumerate() {
            seed_email(
                &db,
                id,
                "acc",
                &format!("t{i}"),
                "Shop",
                "shop@vendor.example",
                &format!("Offer {i}"),
                "body",
                t + i as i64,
            );
        }
        tag_email(&db, "promo", "intent", "promotion");
        tag_email(&db, "promo", "priority", "urgent");
        tag_email(&db, "q", "intent", "question");
        tag_email(&db, "q", "priority", "urgent");
        tag_email(&db, "calm", "intent", "promotion");
        tag_email(&db, "calm", "priority", "low");

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "shop@vendor.example", "priority": "urgent", "intent": "promotion" })),
        );

        let promo = out.find("id=promo").expect("the urgent promotion is listed");
        let q = out
            .find("id=q")
            .expect("an urgent email of another intent still follows");
        assert!(promo < q, "out:\n{out}");
        assert!(
            !out.contains("id=calm"),
            "a low-priority promotion is not urgent; out:\n{out}"
        );
    }

    #[test]
    fn search_emails_says_nothing_about_coverage_when_everything_is_classified() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        for i in 0..3 {
            seed_email(
                &db,
                &format!("p{i}"),
                "acc",
                &format!("t{i}"),
                "Lead",
                "lead@example.com",
                &format!("Project inquiry {i}"),
                "body",
                t + i as i64,
            );
            tag_email(&db, &format!("p{i}"), "intent", "introduction");
        }

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "lead@example.com", "intent": "introduction" })),
        );

        assert!(!out.contains("never classified"), "out:\n{out}");
    }

    #[test]
    fn search_emails_without_a_tag_filter_says_nothing_about_coverage() {
        // No intent/topic filter → nothing is structurally hidden, so the note
        // would be noise on every ordinary search.
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        for i in 0..3 {
            seed_email(
                &db,
                &format!("p{i}"),
                "acc",
                &format!("t{i}"),
                "Lead",
                "lead@example.com",
                &format!("Project inquiry {i}"),
                "body",
                t + i as i64,
            );
        }

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "lead@example.com" })),
        );

        assert!(!out.contains("never classified"), "out:\n{out}");
    }

    #[tokio::test]
    async fn a_semantic_search_closes_the_page_an_earlier_search_left_open() {
        // "the next ones" after a semantic search must not continue the older
        // keyword search it replaced.
        let db = tools_test_db();
        let categories: Vec<String> = Vec::new();
        let page = PageState::seeded(Some(SearchPage {
            args: serde_json::json!({"from": "old@example.com"}),
            next_offset: 25,
            total: 54,
        }));
        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &categories,
            page: Some(&page),
        };

        search_emails::SearchEmailsTool
            .execute(&ctx, serde_json::json!({"query": "supplier quote", "mode": "semantic"}))
            .await
            .expect("tool ran");

        assert!(page.pending().is_none(), "{:?}", page.snapshot());
    }

    #[tokio::test]
    async fn next_page_without_a_previous_search_says_so() {
        let db = tools_test_db();
        let categories: Vec<String> = Vec::new();
        let page = PageState::default();
        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &categories,
            page: Some(&page),
        };

        let out = next_page::NextPageTool
            .execute(&ctx, serde_json::json!({}))
            .await
            .expect("tool ran");

        assert!(out.text.starts_with("No further results"), "{}", out.text);
    }

    #[test]
    fn search_emails_omits_the_total_when_everything_fits() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        for i in 0..3 {
            seed_email(
                &db,
                &format!("m{i}"),
                "acc",
                &format!("t{i}"),
                "N",
                "news@example.com",
                "Issue",
                "b",
                t + i as i64,
            );
        }
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "news@example.com", "limit": 25 })),
        );
        assert!(
            !out.contains("showing"),
            "no total note when the page is not full; out:\n{out}"
        );
    }

    /// `received_only` used to drop sent rows AFTER the SQL limit: a page
    /// crowded by the user's own replies came back short (or empty) and the
    /// total probe counted the sent mail, so the "showing N of M" note lied.
    #[test]
    fn search_emails_received_only_fills_the_page_and_counts_received_mail() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        for i in 0..3 {
            seed_email(
                &db,
                &format!("in{i}"),
                "acc",
                &format!("ti{i}"),
                "Alice",
                "alice@example.com",
                "Hello",
                "hi",
                t + i as i64,
            );
        }
        // Newer than every received email, so they fill a newest-first page.
        for i in 0..3 {
            seed_email(
                &db,
                &format!("out{i}"),
                "acc",
                &format!("to{i}"),
                "Me",
                "me@example.com",
                "Re: Hello",
                "reply",
                t + 100 + i as i64,
            );
            db.connection()
                .execute("UPDATE emails SET is_sent = 1 WHERE id = ?1", [format!("out{i}")])
                .unwrap();
        }
        let args =
            serde_json::json!({ "since": "2026-04-17", "until": "2026-04-18", "limit": 2, "received_only": true });
        let out = execute_tool(&db, "acc", &[], "search_emails", &arg(args));
        assert!(
            out.contains("id=in2") && out.contains("id=in1"),
            "a full page of received mail; out:\n{out}"
        );
        assert!(!out.contains("id=out"), "no sent mail; out:\n{out}");
        assert!(
            out.contains("of 3 matching"),
            "the total counts received mail only; out:\n{out}"
        );
    }

    /// The "emails I received today" shortcut listed a reply the user had
    /// just SENT among the received mail, and the model summarised it as if
    /// it had arrived. The shortcut asks for received mail only.
    #[test]
    fn search_emails_received_only_drops_sent_mail() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        seed_email(
            &db,
            "in1",
            "acc",
            "t1",
            "Alice",
            "alice@example.com",
            "Hello",
            "hi",
            t + 100,
        );
        seed_email(
            &db,
            "out1",
            "acc",
            "t2",
            "Me",
            "me@example.com",
            "Re: Hello",
            "reply",
            t + 200,
        );
        db.connection()
            .execute("UPDATE emails SET is_sent = 1 WHERE id = 'out1'", [])
            .unwrap();
        let args =
            serde_json::json!({ "since": "2026-04-17", "until": "2026-04-18", "limit": 25, "received_only": true });
        let out = execute_tool(&db, "acc", &[], "search_emails", &arg(args));
        assert!(out.contains("id=in1"), "received mail kept; out:\n{out}");
        assert!(!out.contains("id=out1"), "sent mail dropped; out:\n{out}");

        let args = serde_json::json!({ "since": "2026-04-17", "until": "2026-04-18", "limit": 25 });
        let out = execute_tool(&db, "acc", &[], "search_emails", &arg(args));
        assert!(
            out.contains("id=out1"),
            "without the flag sent mail is still listed; out:\n{out}"
        );
    }

    /// `search_emails` output must be grouped by Gmail category in the order
    /// Primary → Updates → Other, with the `category=` field emitted on every
    /// row so the LLM can reference it when summarising.
    #[test]
    fn search_emails_groups_results_by_category_priority() {
        let db = tools_test_db();
        let t = parse_iso_date_secs("2026-04-17").unwrap();

        // Seed one email per category on the same day, all matching the sender.
        seed_email_with_category(
            &db,
            "prom1",
            "acc",
            "tp",
            "Sale",
            "x@x.com",
            "50% off",
            "spam",
            t + 100,
            "promotions",
        );
        seed_email_with_category(
            &db,
            "upd1",
            "acc",
            "tu",
            "Shipping",
            "x@x.com",
            "Your order",
            "tracking",
            t + 200,
            "updates",
        );
        seed_email_with_category(
            &db,
            "prim1",
            "acc",
            "tpr",
            "Real Person",
            "x@x.com",
            "Hey",
            "hello",
            t + 300,
            "primary",
        );
        seed_email_with_category(
            &db,
            "soc1",
            "acc",
            "ts",
            "LinkedIn",
            "x@x.com",
            "Connection",
            "request",
            t + 400,
            "social",
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({
                "from": "x@x.com",
                "since": "2026-04-17",
                "until": "2026-04-18",
                "limit": 25,
            })),
        );

        // Each section header is present when it has entries.
        let p_pos = out.find("## Primary").expect("missing Primary header");
        let u_pos = out.find("## Updates").expect("missing Updates header");
        let o_pos = out.find("## Other").expect("missing Other header");

        // Order: Primary → Updates → Other.
        assert!(p_pos < u_pos, "Primary must come before Updates; out:\n{}", out);
        assert!(u_pos < o_pos, "Updates must come before Other; out:\n{}", out);

        // Primary / Updates rows omit the redundant `category=` field — the
        // section header already conveys it and the field was pure token noise.
        assert!(
            !out.contains("category=primary"),
            "category= is redundant under `## Primary`; out:\n{}",
            out
        );
        assert!(
            !out.contains("category=updates"),
            "category= is redundant under `## Updates`; out:\n{}",
            out
        );
        // "Other" rows keep `category=` because the bucket lumps
        // social/promotions/forums together — without it the LLM can't tell
        // them apart.
        assert!(
            out.contains("category=social") || out.contains("category=promotions"),
            "'Other' rows must still expose their real category; out:\n{}",
            out
        );

        // Rows land under the correct header. A promotions/social row must
        // appear after the Other header, not inside Primary.
        let prim_section = &out[p_pos..u_pos];
        let other_section = &out[o_pos..];
        assert!(
            prim_section.contains("id=prim1"),
            "primary row must appear under Primary; primary section was:\n{}",
            prim_section
        );
        assert!(
            !prim_section.contains("id=prom1") && !prim_section.contains("id=soc1"),
            "Other-category rows must not appear under Primary; got:\n{}",
            prim_section
        );
        assert!(
            other_section.contains("id=prom1") && other_section.contains("id=soc1"),
            "promotions + social must appear under Other; got:\n{}",
            other_section
        );
    }

    /// Empty sections should not be emitted — no "## Other\n" with zero rows.
    #[test]
    fn search_emails_skips_empty_category_sections() {
        let db = tools_test_db();
        seed_email(&db, "only_primary", "acc", "t1", "A", "a@x.com", "subj", "body", 100);

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "a@x.com", "limit": 5 })),
        );
        assert!(out.contains("## Primary"), "out:\n{}", out);
        assert!(!out.contains("## Updates"), "empty Updates section leaked:\n{}", out);
        assert!(!out.contains("## Other"), "empty Other section leaked:\n{}", out);
    }

    #[test]
    fn search_emails_date_bounds_filter_by_timestamp() {
        let db = tools_test_db();
        // Derive timestamps from the parser itself so this test remains honest
        // regardless of leap-year / calendar arithmetic.
        let t_16 = parse_iso_date_secs("2026-04-16").unwrap(); // 00:00 UTC on 16th
        let t_17 = parse_iso_date_secs("2026-04-17").unwrap();
        let t_18 = parse_iso_date_secs("2026-04-18").unwrap();
        seed_email(
            &db,
            "before_day",
            "acc",
            "t1",
            "A",
            "a@x.com",
            "yesterday",
            "body",
            t_16 + 43200,
        );
        seed_email(
            &db,
            "on_day",
            "acc",
            "t2",
            "A",
            "a@x.com",
            "today",
            "body",
            t_17 + 43200,
        );
        seed_email(
            &db,
            "after_day",
            "acc",
            "t3",
            "A",
            "a@x.com",
            "tomorrow",
            "body",
            t_18 + 43200,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({
                "from": "a@x.com",
                "since": "2026-04-17",
                // `until` includes its own day: one day is since == until.
                "until": "2026-04-17",
                "limit": 10,
            })),
        );
        assert!(out.contains("id=on_day"), "output was: {}", out);
        assert!(!out.contains("id=before_day"), "output was: {}", out);
        assert!(!out.contains("id=after_day"), "output was: {}", out);
    }

    /// Exposing `to` lets the model answer "enviada a emailops" style queries
    /// instead of dropping the recipient constraint and returning random
    /// invoices.
    #[test]
    fn search_emails_by_to_filter_matches_recipient() {
        let db = tools_test_db();
        // Seed two invoices: one sent to Emailops, one to someone else.
        // Insert directly so we can populate recipients_json.
        let t = parse_iso_date_secs("2026-04-17").unwrap();
        db.connection()
            .execute(
                "INSERT OR IGNORE INTO accounts (id, provider, email, name, created_at)
                 VALUES ('acc', 'gmail', 'acc', 'Test', 0)",
                [],
            )
            .unwrap();
        db.connection()
            .execute(
                "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
                 VALUES ('to_emailops','acc','t1','factura emailops','Me','me@mine.com','mine.com',
                         '[\"billing@emailops.com\"]','[]','snip',?1,0,'primary',0)",
                params![t + 100],
            )
            .unwrap();
        db.connection()
            .execute(
                "INSERT INTO emails
                 (id, account_id, thread_id, subject, sender, sender_email, sender_domain,
                  recipients_json, cc_json, snippet, timestamp, is_read, category, created_at)
                 VALUES ('to_other','acc','t2','factura other','Me','me@mine.com','mine.com',
                         '[\"billing@other.com\"]','[]','snip',?1,0,'primary',0)",
                params![t + 200],
            )
            .unwrap();
        // emails_fts rows so the FTS virtual table stays consistent — not
        // strictly needed for this test but avoids surprising test drift.
        db.connection()
            .execute(
                "INSERT INTO emails_fts(email_id, subject, sender, body) VALUES
                 ('to_emailops','factura emailops','Me','b'),
                 ('to_other','factura other','Me','b')",
                [],
            )
            .unwrap();

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "to": "emailops.com", "limit": 5 })),
        );
        assert!(out.contains("id=to_emailops"), "expected emailops row; out:\n{}", out);
        assert!(!out.contains("id=to_other"), "other recipient leaked; out:\n{}", out);
    }

    /// Pragmatic retry: when the model over-constrains with a date window
    /// that produces zero hits, the tool should retry without since/until
    /// and annotate the fallback. This mirrors the real failure we saw on
    /// "la última factura de emailops" → the model added since=today and
    /// the tool returned empty, causing the model to give up.
    #[test]
    fn search_emails_zero_result_retries_without_date_window() {
        let db = tools_test_db();
        // Seed an older invoice that will NOT match since=today but matches
        // the rest of the filter.
        let today = parse_iso_date_secs("2026-04-17").unwrap();
        let old = today - 30 * 86_400; // 30 days earlier
        seed_email(
            &db,
            "old_invoice",
            "acc",
            "t1",
            "Emailops",
            "billing@emailops.com",
            "factura 2026",
            "body",
            old + 3600,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({
                "from": "billing@emailops.com",
                "since": "2026-04-17",
                "limit": 5,
            })),
        );
        // Retry must kick in AND surface the older invoice.
        assert!(
            out.contains("no matches in the requested date window"),
            "expected fallback annotation; out:\n{}",
            out
        );
        assert!(
            out.contains("id=old_invoice"),
            "older invoice must appear via retry; out:\n{}",
            out
        );
    }

    /// Regression: when the user/model asks for "emails from today" with
    /// `{"since":"2026-04-22"}` and the mailbox only has yesterday's mail,
    /// the tool must NOT silently widen the window and return yesterday's
    /// emails as if they matched — that's indistinguishable from a genuine
    /// hit and misleads the chat model into answering "here are today's
    /// emails" when there are none. The correct behavior is to respect the
    /// explicit date window and return empty.
    ///
    /// The fallback-retry is only legitimate when there is a non-date
    /// anchor (from/to/subject/query) that makes "widen the window"
    /// semantically meaningful.
    #[test]
    fn search_emails_bare_since_does_not_fall_back_to_older_emails() {
        let db = tools_test_db();
        // Seed two emails from yesterday — they must NOT appear when the
        // caller asks for `since=today`.
        let today = parse_iso_date_secs("2026-04-22").unwrap();
        let yesterday = today - 86_400;
        seed_email(
            &db,
            "yesterday_1",
            "acc",
            "t1",
            "Alberto",
            "alberto@example.com",
            "Coordinación temas IA",
            "body",
            yesterday + 3600,
        );
        seed_email(
            &db,
            "yesterday_2",
            "acc",
            "t2",
            "Alice",
            "alice@example.com",
            "Weekly Alice - User",
            "body",
            yesterday + 7200,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({
                "since": "2026-04-22",
                "limit": 20,
            })),
        );

        assert!(
            !out.contains("no matches in the requested date window"),
            "must not surface the 'widen window' annotation when only a date was given; out:\n{}",
            out
        );
        assert!(
            !out.contains("id=yesterday_1") && !out.contains("id=yesterday_2"),
            "yesterday's emails leaked into a 'since=today' query; out:\n{}",
            out
        );
        assert!(
            out.contains("No matching emails found"),
            "expected explicit 'no match' response; out:\n{}",
            out
        );
    }

    /// Regression: search_emails(since=today) was returning ONE email per thread
    /// instead of all individual emails. A thread with 3 messages from today
    /// produced 1 result — the user saw N emails in their inbox but only 1 in
    /// the chat answer.
    ///
    /// Fix: when there are no text filters (no query/from/to/subject/tag), skip
    /// thread deduplication and return every matching email up to the limit.
    #[test]
    fn search_emails_since_returns_all_emails_not_just_latest_per_thread() {
        let db = tools_test_db();
        let today = parse_iso_date_secs("2026-04-22").unwrap();

        // One thread with 3 emails from today (a real multi-reply thread)
        seed_email(
            &db,
            "reply_1",
            "acc",
            "thread_apple",
            "Alice",
            "alice@apple.com",
            "Hola",
            "body",
            today + 1000,
        );
        seed_email(
            &db,
            "reply_2",
            "acc",
            "thread_apple",
            "Bob",
            "bob@apple.com",
            "Re: Hola",
            "body",
            today + 2000,
        );
        seed_email(
            &db,
            "reply_3",
            "acc",
            "thread_apple",
            "Carol",
            "carol@apple.com",
            "Re: Hola",
            "body",
            today + 3000,
        );

        // A separate single-message thread from today
        seed_email(
            &db,
            "standalone",
            "acc",
            "thread_crack",
            "Dave",
            "dave@crack.com",
            "Invoice",
            "body",
            today + 500,
        );

        // An email from yesterday — must NOT appear
        seed_email(
            &db,
            "old",
            "acc",
            "thread_old",
            "Eve",
            "eve@old.com",
            "Old",
            "body",
            today - 3600,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "since": "2026-04-22", "limit": 20 })),
        );

        // All 4 emails from today must be returned (thread dedup must NOT apply)
        assert!(out.contains("id=reply_1"), "reply_1 missing; out:\n{}", out);
        assert!(out.contains("id=reply_2"), "reply_2 missing; out:\n{}", out);
        assert!(out.contains("id=reply_3"), "reply_3 missing; out:\n{}", out);
        assert!(out.contains("id=standalone"), "standalone missing; out:\n{}", out);
        // Yesterday's email must not appear
        assert!(!out.contains("id=old"), "yesterday email leaked; out:\n{}", out);
    }

    /// When the retry ALSO returns nothing, the tool must say so explicitly
    /// rather than leaving the model to guess whether there is data at all.
    #[test]
    fn search_emails_zero_result_retry_still_empty_reports_both_attempts() {
        let db = tools_test_db();
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({
                "from": "nobody@example.com",
                "since": "2026-04-17",
                "limit": 5,
            })),
        );
        assert!(
            out.contains("also tried without the date window"),
            "expected explicit 'tried without window' wording; out:\n{}",
            out
        );
    }

    /// Without a date window we must NOT retry — preserves the old
    /// "No matching emails found." contract and avoids an extra query on
    /// every legitimate empty result.
    #[test]
    fn search_emails_zero_result_no_retry_when_no_date_window() {
        let db = tools_test_db();
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "nobody@example.com", "limit": 5 })),
        );
        assert_eq!(out, "No matching emails found.");
    }

    /// The summary shortcuts preseed `include_bodies:true` so the model can
    /// summarise emails in one pass instead of chaining a `get_email_body`
    /// call per result (which a weak local model often emits as raw markup).
    /// With the flag set, the tool output must inline each email's body
    /// (excerpt) — not just the snippet.
    #[test]
    fn search_emails_with_include_bodies_emits_body() {
        let db = tools_test_db();
        // Distinctive body token that is NOT in the snippet ("snip").
        let body = format!("INTRO line.\n{}\nSIGNOFF.", "RESUMEN_BODY_TOKEN ".repeat(30));
        seed_email(&db, "e1", "acc", "t1", "Alice", "a@x.com", "subj", &body, 100);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "a@x.com", "include_bodies": true, "limit": 5 })),
        );
        assert!(
            out.contains("RESUMEN_BODY_TOKEN"),
            "body must be inlined when include_bodies=true; out:\n{}",
            out
        );
    }

    /// Regression: preseeding bodies used the full-body cap (8000 chars) per
    /// row, so one long newsletter ate the whole context and the model
    /// summarised only that email (ignoring the table-across-all-emails
    /// request). Bodies are now fair-shared from a tight budget — a very long
    /// email is excerpted, never inlined whole.
    #[test]
    fn search_emails_with_include_bodies_caps_a_long_email() {
        let db = tools_test_db();
        // 8500-char body with a sentinel near the very end. Under the old
        // 8000-cap it would be inlined nearly whole and the sentinel would show.
        let long_body = format!("HEAD_TOKEN {} TAIL_SENTINEL", "x ".repeat(4200));
        seed_email(&db, "e1", "acc", "t1", "Alice", "a@x.com", "subj", &long_body, 100);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "a@x.com", "include_bodies": true, "limit": 5 })),
        );
        assert!(
            out.contains("HEAD_TOKEN"),
            "excerpt should keep the start; out:\n{}",
            out
        );
        assert!(
            !out.contains("TAIL_SENTINEL"),
            "long body must be capped, not inlined whole; out len {}",
            out.chars().count()
        );
    }

    /// Default search (no include_bodies) keeps the lean snippet-only output —
    /// the body must NOT leak in, so normal searches stay token-cheap.
    #[test]
    fn search_emails_without_include_bodies_omits_body() {
        let db = tools_test_db();
        let body = "UNIQUE_BODY_TOKEN should not appear in default search output";
        seed_email(&db, "e1", "acc", "t1", "Alice", "a@x.com", "subj", body, 100);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "a@x.com", "limit": 5 })),
        );
        assert!(
            !out.contains("UNIQUE_BODY_TOKEN"),
            "body must NOT be included without include_bodies; out:\n{}",
            out
        );
    }

    /// `include_bodies` is an internal, heuristic-only arg — it must never be
    /// advertised to the LLM in the tool's JSON schema.
    #[test]
    fn search_emails_schema_hides_include_bodies() {
        let schema = search_emails::SearchEmailsTool.parameters_schema();
        let props = schema["properties"].as_object().expect("properties object");
        assert!(
            !props.contains_key("include_bodies"),
            "include_bodies must stay out of the LLM-facing schema; got: {:?}",
            props.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn search_emails_invalid_date_returns_error() {
        let db = tools_test_db();
        seed_email(&db, "e1", "acc", "t1", "A", "a@x.com", "s", "b", 1);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "search_emails",
            &arg(serde_json::json!({ "from": "a@x.com", "since": "not-a-date" })),
        );
        assert!(out.starts_with("Error: invalid 'since' date"), "output was: {}", out);
    }

    // ── get_email_body ──────────────────────────────────────────────────

    #[test]
    fn get_email_body_returns_text() {
        let db = tools_test_db();
        seed_email(
            &db,
            "e1",
            "acc",
            "t1",
            "A",
            "a@x.com",
            "subj",
            "<p>hola <b>mundo</b></p>",
            1,
        );
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_email_body",
            &arg(serde_json::json!({ "email_id": "e1" })),
        );
        assert!(out.contains("hola"));
        assert!(out.contains("mundo"));
        assert!(!out.contains("<b>"), "HTML should be stripped; got: {}", out);
    }

    /// Regression: `get_email_body` used to clip the body at a hard 3000-char
    /// cap (truncate_chars), which sliced long emails mid-sentence. It now
    /// reuses `thread_clean::clean_email_body` with the single-email ceiling
    /// (`MAX_CHARS_PER_EMAIL` = 16000), matching the "chat about this email"
    /// path — so a 5000-char body comes back whole.
    #[test]
    fn get_email_body_returns_full_body_not_clipped_at_old_3000_cap() {
        let db = tools_test_db();
        // 5000 chars of unbroken plain text — beyond the old 3000 cap but under
        // the ceiling, so the cleaner returns it intact (no "…" marker).
        let long_body = "x".repeat(5000);
        seed_email(&db, "e1", "acc", "t1", "A", "a@x.com", "subj", &long_body, 1);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_email_body",
            &arg(serde_json::json!({ "email_id": "e1" })),
        );
        assert!(
            out.chars().count() > 3000,
            "body must not be clipped at the old 3000 cap; got {} chars",
            out.chars().count()
        );
        assert!(
            !out.ends_with('…'),
            "5000-char body is under the ceiling — should not be truncated; out len {}",
            out.chars().count()
        );
    }

    /// Regression: a long newsletter (e.g. a 100 KB Substack issue that cleans
    /// to ~10 K chars of plain text) was clipped at the old 8000-char ceiling,
    /// so the model only saw the first half of the email. The ceiling is now
    /// 16000, so a 10 000-char body comes back whole.
    #[test]
    fn get_email_body_returns_long_newsletter_whole_past_old_8000_ceiling() {
        let db = tools_test_db();
        // 10 000 chars of unbroken plain text — past the old 8000 ceiling but
        // under the new 16000 one, so it must survive intact (no "…" marker).
        let long_body = "y".repeat(10_000);
        seed_email(&db, "e1", "acc", "t1", "A", "a@x.com", "subj", &long_body, 1);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_email_body",
            &arg(serde_json::json!({ "email_id": "e1" })),
        );
        assert!(
            out.chars().count() >= 10_000,
            "10 000-char body must not be clipped at the old 8000 ceiling; got {} chars",
            out.chars().count()
        );
        assert!(
            !out.ends_with('…'),
            "10 000-char body is under the 16000 ceiling — should not be truncated; out len {}",
            out.chars().count()
        );
    }

    #[test]
    fn get_email_body_missing_id_returns_error() {
        let db = tools_test_db();
        let out = execute_tool(&db, "acc", &[], "get_email_body", &arg(serde_json::json!({})));
        assert!(out.starts_with("Error:"), "output was: {}", out);
    }

    #[test]
    fn get_email_body_unknown_email_returns_empty_notice() {
        let db = tools_test_db();
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_email_body",
            &arg(serde_json::json!({ "email_id": "does-not-exist" })),
        );
        assert!(
            out.contains("empty") || out.contains("not yet downloaded"),
            "output was: {}",
            out
        );
    }

    #[test]
    fn get_email_body_answers_for_another_accounts_email_as_for_an_unknown_id() {
        let db = tools_test_db();
        seed_email(
            &db,
            "foreign",
            "other",
            "t9",
            "Z",
            "z@example.com",
            "subj",
            "body of the other account",
            1,
        );
        let call = |id: &str| {
            execute_tool(
                &db,
                "acc",
                &[],
                "get_email_body",
                &arg(serde_json::json!({ "email_id": id })),
            )
        };
        assert_eq!(call("foreign"), call("does-not-exist"));
    }

    // ── get_thread ──────────────────────────────────────────────────────

    #[test]
    fn get_thread_returns_emails_in_chronological_order() {
        let db = tools_test_db();
        seed_email(&db, "a", "acc", "thread-1", "A", "a@x.com", "first msg", "body A", 100);
        seed_email(&db, "b", "acc", "thread-1", "B", "b@x.com", "reply", "body B", 200);
        seed_email(
            &db,
            "c",
            "acc",
            "other-thread",
            "C",
            "c@x.com",
            "unrelated",
            "body C",
            150,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_thread",
            &arg(serde_json::json!({ "thread_id": "thread-1" })),
        );
        let a_pos = out.find("first msg").expect("thread missing first msg");
        let b_pos = out.find("reply").expect("thread missing reply");
        assert!(a_pos < b_pos, "earlier email should appear first; got: {}", out);
        assert!(!out.contains("unrelated"), "other thread leaked: {}", out);
    }

    /// A model that only holds an email's id passes it as the thread id; the
    /// email's own thread is what it meant, from the first message on.
    #[test]
    fn get_thread_given_an_email_id_reads_that_emails_thread() {
        let db = tools_test_db();
        seed_email(
            &db,
            "acc::1",
            "acc",
            "thread-1",
            "A",
            "a@x.com",
            "first msg",
            "body A",
            100,
        );
        seed_email(&db, "acc::2", "acc", "thread-1", "B", "b@x.com", "reply", "body B", 200);
        seed_email(
            &db, "other::9", "other", "thread-9", "Z", "z@x.com", "foreign", "body Z", 50,
        );

        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_thread",
            &arg(serde_json::json!({ "thread_id": "acc::2" })),
        );
        assert!(out.contains("first msg") && out.contains("reply"), "{out}");

        // Another account's email is not a door into its thread.
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_thread",
            &arg(serde_json::json!({ "thread_id": "other::9" })),
        );
        assert!(!out.contains("foreign"), "{out}");
    }

    /// Regression: `get_thread` used to clip each email at a hard 1500-char
    /// cap. It now reuses `thread_clean::clean_email_body` with the
    /// thread-aware budget (`chars_per_email(n)`), so a short thread keeps each
    /// message nearly whole instead of slicing it mid-sentence.
    #[test]
    fn get_thread_returns_full_bodies_not_clipped_at_old_1500_cap() {
        let db = tools_test_db();
        // A 2-email thread → chars_per_email(2) = 6000, so each 4000-char body
        // survives whole (well beyond the old 1500 cap).
        let body_a = "a".repeat(4000);
        let body_b = "b".repeat(4000);
        seed_email(&db, "ta", "acc", "thread-1", "A", "a@x.com", "first", &body_a, 100);
        seed_email(&db, "tb", "acc", "thread-1", "B", "b@x.com", "reply", &body_b, 200);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_thread",
            &arg(serde_json::json!({ "thread_id": "thread-1" })),
        );
        assert!(
            out.contains(&body_a),
            "first email body clipped below 4000 chars; out len {}",
            out.len()
        );
        assert!(
            out.contains(&body_b),
            "second email body clipped below 4000 chars; out len {}",
            out.len()
        );
    }

    #[test]
    fn get_thread_missing_id_returns_error() {
        let db = tools_test_db();
        let out = execute_tool(&db, "acc", &[], "get_thread", &arg(serde_json::json!({})));
        assert!(out.starts_with("Error:"), "output was: {}", out);
    }

    // ── get_attachments ─────────────────────────────────────────────────

    #[test]
    fn get_attachments_no_files_returns_notice() {
        let db = tools_test_db();
        seed_email(&db, "e1", "acc", "t1", "A", "a@x.com", "s", "b", 1);
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_attachments",
            &arg(serde_json::json!({ "email_id": "e1" })),
        );
        assert!(out.contains("No attachments"), "output was: {}", out);
    }

    #[test]
    fn get_attachments_renders_meta_links() {
        let db = tools_test_db();
        seed_email(&db, "e1", "acc", "t1", "A", "a@x.com", "s", "b", 1);
        db.connection()
            .execute(
                "INSERT INTO email_attachment_meta (id, email_id, account_id, provider_attachment_id, filename, mime_type, file_size, file_path)
                 VALUES ('att-1', 'e1', 'acc', 'pid', 'invoice.pdf', 'application/pdf', 12345, NULL)",
                [],
            )
            .unwrap();
        let out = execute_tool(
            &db,
            "acc",
            &[],
            "get_attachments",
            &arg(serde_json::json!({ "email_id": "e1" })),
        );
        assert!(out.contains("invoice.pdf"), "output was: {}", out);
        assert!(out.contains("attachment://meta/att-1"), "output was: {}", out);
        assert!(out.contains("application/pdf"), "output was: {}", out);

        // Also assert that the tool populates `attachment_refs` for the turn allowlist.
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let tool = get_attachments::GetAttachmentsTool;
        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &[],
            page: None,
        };
        let raw = rt
            .block_on(tool.execute(&ctx, arg(serde_json::json!({ "email_id": "e1" }))))
            .unwrap();
        assert_eq!(raw.attachment_refs, vec!["meta/att-1".to_string()]);
    }

    #[test]
    fn get_attachments_populates_attach_namespace_refs_for_rule_matched_files() {
        let db = tools_test_db();
        seed_email(&db, "e1", "acc", "t1", "A", "a@x.com", "s", "b", 1);
        let rule = crate::models::AttachmentRule {
            id: "rule-1".into(),
            account_id: "acc".into(),
            name: "Invoices".into(),
            sender_email_pattern: Some("a@x.com".into()),
            subject_pattern: None,
            filename_pattern: None,
            tags: vec!["invoice".into()],
            enabled: true,
            created_at: 1,
            updated_at: 1,
            keep_latest_per_thread: false,
        };
        db.insert_attachment_rule(&rule).unwrap();
        db.insert_attachment(&crate::models::Attachment {
            id: "dl-1".into(),
            account_id: "acc".into(),
            email_id: "e1".into(),
            rule_id: "rule-1".into(),
            rule_name: None,
            gmail_attachment_id: String::new(),
            filename: "receipt.pdf".into(),
            mime_type: "application/pdf".into(),
            file_size: 42,
            file_path: "attachments/acc/receipt.pdf".into(),
            tags: vec!["invoice".into()],
            sender_email: "a@x.com".into(),
            subject: "s".into(),
            email_timestamp: 1,
            created_at: 1,
        })
        .unwrap();

        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let tool = get_attachments::GetAttachmentsTool;
        let ctx = ToolCtx {
            db: &db,
            account_id: "acc",
            categories: &[],
            page: None,
        };
        let raw = rt
            .block_on(tool.execute(&ctx, arg(serde_json::json!({ "email_id": "e1" }))))
            .unwrap();
        assert!(
            raw.text.contains("attachment://attach/dl-1"),
            "output was: {}",
            raw.text
        );
        assert_eq!(raw.attachment_refs, vec!["attach/dl-1".to_string()]);
    }

    #[test]
    fn get_attachments_answers_for_another_accounts_email_as_for_an_unknown_id() {
        let db = tools_test_db();
        seed_email(&db, "foreign", "other", "t9", "Z", "z@example.com", "s", "b", 1);
        db.connection()
            .execute(
                "INSERT INTO email_attachment_meta (id, email_id, account_id, provider_attachment_id, filename, mime_type, file_size, file_path)
                 VALUES ('att-9', 'foreign', 'other', 'pid', 'contract.pdf', 'application/pdf', 12345, NULL)",
                [],
            )
            .unwrap();
        let call = |id: &str| {
            execute_tool(
                &db,
                "acc",
                &[],
                "get_attachments",
                &arg(serde_json::json!({ "email_id": id })),
            )
        };
        assert_eq!(call("foreign"), call("does-not-exist"));
    }

    // ── Unknown tool ────────────────────────────────────────────────────

    #[test]
    fn unknown_tool_returns_unknown_marker() {
        let db = tools_test_db();
        let out = execute_tool(&db, "acc", &[], "definitely_not_a_tool", &arg(serde_json::json!({})));
        assert!(out.starts_with("Unknown tool:"), "output was: {}", out);
    }

    // Regression: a `<tool_call>` block the model emitted with no `name` field
    // reaches dispatch with an empty name. "Unknown tool: " (blank) tells the
    // model nothing; it needs to be told the `name` field itself was missing,
    // with the shape to re-emit.
    #[test]
    fn nameless_tool_call_returns_missing_name_correction() {
        let db = tools_test_db();
        let out = execute_tool(&db, "acc", &[], "", &arg(serde_json::json!({ "from": "alice" })));
        assert!(
            out.contains("\"name\""),
            "the correction must name the missing field, output was: {}",
            out
        );
        assert!(
            !out.starts_with("Unknown tool:"),
            "a blank name is a malformed call, not an unknown tool: {}",
            out
        );
    }

    #[test]
    fn registry_omits_memory_tools_when_memory_disabled() {
        use crate::services::chat::tools::default_registry;
        let db = tools_test_db();
        // memory_enabled defaults to false; the registry should hide every memory tool.
        let registry = default_registry();
        let names: Vec<&str> = registry
            .definitions(db.as_ref())
            .iter()
            .map(|d| d["function"]["name"].as_str().unwrap_or(""))
            .map(|s| {
                // Borrow extension: leak the &str so it lives as long as the test
                // (the JSON Values are owned by the Vec we just dropped).
                Box::leak(s.to_string().into_boxed_str()) as &str
            })
            .collect();
        for forbidden in ["memory_search", "recall_entity", "remember"] {
            assert!(
                !names.contains(&forbidden),
                "{} should be omitted when memory_enabled is false; got names={:?}",
                forbidden,
                names,
            );
        }
    }
    // ── Compact catalogue (small context windows) ───────────────────────────

    struct VerboseTool;

    #[async_trait]
    impl Tool for VerboseTool {
        fn name(&self) -> &'static str {
            "verbose"
        }
        fn description(&self) -> &'static str {
            "A long description. It explains the tool over several sentences that a small window cannot afford."
        }
        fn prompt_summary(&self) -> &'static str {
            "does the thing"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({
                "type": "object",
                "properties": {
                    "since": { "type": "string", "description": "Only mail on or after this date. ISO-8601, e.g. '2026-04-17'." },
                    "mode": { "type": "string", "enum": ["a", "b"], "description": "How it matches (e.g. by word or by meaning). 'a' is the default." },
                    "plain": { "type": "integer" }
                },
                "required": ["since"],
            })
        }
        async fn execute(&self, _ctx: &ToolCtx<'_>, _args: serde_json::Value) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput::text("ran"))
        }
    }

    #[test]
    fn first_sentence_stops_at_the_first_full_stop_that_ends_one() {
        for (text, want) in [
            ("One. Two. Three.", "One."),
            ("No stop at all", "No stop at all"),
            ("Ends here.", "Ends here."),
            (
                "Matches a prefix (e.g. 'alice') or a name. More.",
                "Matches a prefix (e.g. 'alice') or a name.",
            ),
            ("The id, i.e. the value shown. More.", "The id, i.e. the value shown."),
            ("Version 1.5 applies. More.", "Version 1.5 applies."),
            ("", ""),
        ] {
            assert_eq!(first_sentence(text), want, "{text:?}");
        }
    }

    #[test]
    fn compact_definitions_carry_the_summary_and_first_sentences() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![Arc::new(VerboseTool)]);
        let defs = registry.definitions_with(&db, CatalogDetail::Compact);
        let function = &defs[0]["function"];
        assert_eq!(function["name"], "verbose");
        assert_eq!(function["description"], "does the thing");
        let props = &function["parameters"]["properties"];
        assert_eq!(props["since"]["description"], "Only mail on or after this date.");
        assert_eq!(
            props["mode"]["description"],
            "How it matches (e.g. by word or by meaning)."
        );
        // Everything that is not a description is untouched.
        assert_eq!(props["mode"]["enum"], serde_json::json!(["a", "b"]));
        assert_eq!(props["plain"], serde_json::json!({ "type": "integer" }));
        assert_eq!(function["parameters"]["required"], serde_json::json!(["since"]));
    }

    #[test]
    fn full_definitions_are_what_they_always_were() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![Arc::new(VerboseTool)]);
        assert_eq!(
            registry.definitions_with(&db, CatalogDetail::Full),
            registry.definitions(&db)
        );
        assert!(registry.definitions(&db)[0]["function"]["description"]
            .as_str()
            .is_some_and(|d| d.starts_with("A long description.")));
        assert_eq!(
            registry.render_system_prompt_section_with(&db, CatalogDetail::Full, false),
            registry.render_system_prompt_section(&db)
        );
        let api_full = registry.render_system_prompt_section_with(&db, CatalogDetail::Full, true);
        assert!(
            api_full.starts_with("Tools:\n  - verbose(mode?, plain?, since): does the thing\n"),
            "{api_full}"
        );
        assert!(
            !api_full.contains("<tools>"),
            "HTTP providers receive schemas via API and must not duplicate <tools> JSON in Full mode: {api_full}"
        );
    }

    #[test]
    fn a_compact_section_states_each_tool_once_as_its_schema() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![Arc::new(VerboseTool)]);
        let section = registry.render_system_prompt_section_with(&db, CatalogDetail::Compact, false);
        assert!(!section.contains("Tools:\n"), "no summary list: {section}");
        assert!(section.contains("<tools>\n") && section.contains("</tools>"));
        assert!(section.contains("\"description\":\"does the thing\""));
        assert!(!section.contains("several sentences"));
    }

    #[test]
    fn a_compact_section_for_an_api_that_is_sent_the_schemas_lists_summaries_only() {
        let db = Database::new_for_testing().expect("test db");
        let registry = ToolRegistry::with_tools(vec![Arc::new(VerboseTool)]);
        let section = registry.render_system_prompt_section_with(&db, CatalogDetail::Compact, true);
        assert!(
            section.starts_with("Tools:\n  - verbose(mode?, plain?, since): does the thing\n"),
            "{section}"
        );
        assert!(!section.contains("<tools>"));
    }

    #[test]
    fn the_compact_catalogue_of_the_shipped_tools_is_at_most_half_the_full_one() {
        let db = Database::new_for_testing().expect("test db");
        let registry = default_registry();
        let full = registry.render_system_prompt_section(&db).len();
        let compact = registry
            .render_system_prompt_section_with(&db, CatalogDetail::Compact, false)
            .len();
        assert!(compact * 2 <= full, "compact {compact} chars, full {full}");
    }
}
