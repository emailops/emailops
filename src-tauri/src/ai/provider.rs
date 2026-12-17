use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::models::error::Result;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProviderType {
    Ollama,
    OpenRouter,
    LlamaCpp,
    /// A user-configured OpenAI-compatible server (LM Studio, vLLM,
    /// llama-server, LiteLLM, a local proxy…), driven by the OpenRouter client
    /// without OpenRouter's routing object and headers.
    #[serde(rename = "openai_compatible")]
    OpenAiCompatible,
}

impl std::fmt::Display for ProviderType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProviderType::Ollama => write!(f, "ollama"),
            ProviderType::OpenRouter => write!(f, "openrouter"),
            ProviderType::LlamaCpp => write!(f, "llamacpp"),
            ProviderType::OpenAiCompatible => write!(f, "openai_compatible"),
        }
    }
}

// ── Shared message types ─────────────────────────────────────────────────────

/// Most tool calls one round may run, on every provider: the chat turn runs
/// only the first this many (`services::chat::turn`), and the embedded runtime
/// also stops generating once a streamed round carries this many Qwen-syntax
/// calls. The model can ask for more in the next round, once it has read
/// these results.
///
/// A round has no other bound than the generation budget: greedy decoding can
/// tip into listing one distinct search after another and never emit the
/// end-of-turn token (observed on Qwen 3.6 35B: 106 `search_emails` calls in
/// one round). Every call was executed and the results overflowed the context
/// window, which dropped the system prompt and the question from the front.
/// 8 is the largest batch seen in a round of a passing verified run.
pub const MAX_TOOL_CALLS_PER_ROUND: usize = 8;

/// Close the objects a `<tool_call>` body left open: Qwen 3.6 35B can end the
/// block one brace short. Only for a block the model closed itself: one the
/// stream cut off may be half written. `None` when nothing is open, or when a
/// string is.
pub(crate) fn close_open_objects(body: &str) -> Option<String> {
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for c in body.chars() {
        match (in_string, c) {
            (true, _) if escaped => escaped = false,
            (true, '\\') => escaped = true,
            (true, '"') | (false, '"') => in_string = !in_string,
            (false, '{') => depth += 1,
            (false, '}') => depth = depth.checked_sub(1)?,
            _ => {}
        }
    }
    (depth > 0 && !in_string).then(|| format!("{body}{}", "}".repeat(depth)))
}

/// A single message in an AI conversation, provider-neutral.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiMessage {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<AiToolCall>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiToolCall {
    pub function: AiToolCallFunction,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiToolCallFunction {
    pub name: String,
    pub arguments: serde_json::Value,
}

/// Result from a streaming chat completion.
#[derive(Debug, Clone, Default)]
pub struct ChatStreamResult {
    pub content: String,
    pub eval_count: Option<u32>,
    pub prompt_eval_count: Option<u32>,
    /// Prompt prefill wall-clock time. Only reported by the embedded
    /// llama.cpp backend; HTTP providers leave it `None`.
    pub prefill_ms: Option<i64>,
    /// Prompt tokens served from a reused KV-cache prefix (0 until prefix
    /// caching lands; `None` when the backend can't know).
    pub cached_prompt_tokens: Option<u32>,
    /// Which `PrefixPlan` the actor took for this call (embedded llama.cpp
    /// only). `"Extend" | "RestartFromAnchor" | "ColdPrefill"`. HTTP providers
    /// leave it `None`.
    pub prefix_plan: Option<&'static str>,
    /// Token length of the system anchor BEFORE this call ran. Lets the trace
    /// detect "anchor was wiped mid-call" (`sys_cached_before > 0` and
    /// `prefix_plan == ColdPrefill`). Embedded llama.cpp only.
    pub sys_cached_before: Option<u32>,
    /// Token length of the system anchor AFTER this call ran. Embedded
    /// llama.cpp only.
    pub sys_cached_after: Option<u32>,
    /// Token length of the invariant system prefix in this call's prompt.
    /// Embedded llama.cpp only.
    pub system_prefix_tokens: Option<u32>,
    /// Token boundary up to which seq 0 holds the stable prompt prefix.
    /// Embedded llama.cpp only.
    pub stable_tokens: Option<u32>,
    /// Tokens dropped from the FRONT of the prompt to fit `n_ctx`. Non-zero
    /// when the prompt exceeded the prompt budget — that's the real cause of
    /// cold prefills on long chats (the leading bytes change every turn),
    /// distinct from "anchor / plan failure". Embedded llama.cpp only.
    pub dropped_front_tokens: Option<u32>,
    /// What the provider charged for this call, when it says (OpenRouter).
    /// `None` from the local backends, and from a reply cancelled before its
    /// usage arrived.
    pub cost_usd: Option<f64>,
    /// The model stopped because it reached its token limit, not because it
    /// had finished: the text ends mid-way. `false` when a backend does not
    /// say, and for a reply its caller stopped.
    pub truncated: bool,
}

/// Result from a streaming chat completion that may also carry tool calls.
///
/// `message` is the fully-accumulated assistant turn: `content` holds the prose
/// that was streamed to the user (empty when the turn resolved to a tool call),
/// and `tool_calls` holds any structured calls the caller must resolve. Token
/// counts mirror [`ChatStreamResult`].
#[derive(Debug, Clone)]
pub struct ToolStreamResult {
    pub message: AiMessage,
    pub eval_count: Option<u32>,
    pub prompt_eval_count: Option<u32>,
    /// See [`ChatStreamResult::prefill_ms`].
    pub prefill_ms: Option<i64>,
    /// See [`ChatStreamResult::cached_prompt_tokens`].
    pub cached_prompt_tokens: Option<u32>,
    /// See [`ChatStreamResult::prefix_plan`].
    pub prefix_plan: Option<&'static str>,
    /// See [`ChatStreamResult::sys_cached_before`].
    pub sys_cached_before: Option<u32>,
    /// See [`ChatStreamResult::sys_cached_after`].
    pub sys_cached_after: Option<u32>,
    /// See [`ChatStreamResult::system_prefix_tokens`].
    pub system_prefix_tokens: Option<u32>,
    /// See [`ChatStreamResult::stable_tokens`].
    pub stable_tokens: Option<u32>,
    /// See [`ChatStreamResult::dropped_front_tokens`].
    pub dropped_front_tokens: Option<u32>,
    /// See [`ChatStreamResult::cost_usd`].
    pub cost_usd: Option<f64>,
    /// See [`ChatStreamResult::truncated`].
    pub truncated: bool,
}

/// Capability flags for a backend. Higher-level code can use these to
/// gracefully degrade when a backend doesn't support a feature.
#[derive(Debug, Clone)]
pub struct BackendCapabilities {
    /// Supports structured tool-calling (function calling).
    pub tools: bool,
    /// Supports token streaming.
    pub streaming: bool,
    /// Supports embedding generation.
    pub embeddings: bool,
}

impl Default for BackendCapabilities {
    fn default() -> Self {
        Self {
            tools: true,
            streaming: true,
            embeddings: true,
        }
    }
}

// ── Completion types ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct CompletionOptions {
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub think: Option<bool>,
    /// The reply must take this JSON shape. Enforced where the provider can
    /// (a grammar on llama.cpp, `format` on Ollama, `response_format` on
    /// OpenRouter); `None` leaves the reply free text.
    pub json_shape: Option<crate::ai::json_shape::JsonShape>,
}

#[derive(Debug, Clone, Default)]
pub struct CompletionResult {
    pub text: String,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cost_usd: f64,
    pub model: String,
    /// Milliseconds spent processing the prompt before the first sampled
    /// token. `None` from providers that don't report it (Ollama,
    /// OpenRouter) — the same convention `ToolStreamResult` uses.
    pub prefill_ms: Option<i64>,
    /// Prompt tokens served from the KV cache rather than re-processed.
    pub cached_prompt_tokens: Option<u32>,
    /// What the one-shot prefix slot did: `"Reuse"` (the head was already
    /// decoded), `"Reseed"` (it changed and had to be re-decoded) or
    /// `"Bypass"` (the slot was not usable). `None` from providers without
    /// one. A run that reports mostly `Reseed` is paying for the slot without
    /// getting anything back.
    pub aux_plan: Option<&'static str>,
    /// The model stopped because it reached `max_tokens`, not because it had
    /// finished: the text ends mid-way. From the provider's own stop reason
    /// (llama.cpp's generation loop, Ollama's `done_reason`, OpenRouter's
    /// `finish_reason`); `false` when a provider does not say.
    pub truncated: bool,
}

#[derive(Debug, Clone, Default)]
pub struct EmbeddingResult {
    pub embedding: Vec<f32>,
    pub tokens: u32,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub pricing: ModelPricing,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricing {
    pub prompt: f64,
    pub completion: f64,
    pub request: f64,
}

// ── Trait ────────────────────────────────────────────────────────────────────

#[async_trait]
pub trait AIProvider: Send + Sync {
    fn provider_type(&self) -> ProviderType;
    /// The backend that computes this provider's embeddings: the same one,
    /// except for a [`SplitProvider`].
    fn embedding_provider_type(&self) -> ProviderType {
        self.provider_type()
    }
    fn model_name(&self) -> &str;
    fn embedding_model_name(&self) -> &str;

    async fn is_available(&self) -> bool;
    /// Whether `embed` can run. The same as [`is_available`](Self::is_available)
    /// for a server backend; the embedded runtime embeds with its own model
    /// file, separate from the chat model.
    async fn is_embedding_available(&self) -> bool {
        self.is_available().await
    }
    /// Whether an embedding model is set up at all — no I/O. False only for a
    /// backend whose embedding model must be chosen and validated first
    /// (OpenRouter) and has not been; callers then skip the vector path
    /// instead of calling [`embed`](Self::embed) to collect its error.
    fn embedding_configured(&self) -> bool {
        true
    }
    async fn list_models(&self) -> Result<Vec<ModelInfo>>;
    /// List models suitable for embedding generation.
    async fn list_embedding_models(&self) -> Result<Vec<ModelInfo>>;

    /// Non-streaming single-turn completion (prompt → text).
    async fn complete(&self, prompt: &str, options: CompletionOptions) -> Result<CompletionResult>;

    /// One-shot completion whose leading `prefix` is the same on every call
    /// (a classifier template, the planner's instructions) and whose `suffix`
    /// is the per-call part.
    ///
    /// The default concatenates and calls [`complete`](Self::complete), which
    /// is exactly what every provider did before this existed. Backends with a
    /// persistent KV cache override it to keep the prefix decoded between
    /// calls instead of re-processing it.
    async fn complete_with_prefix(
        &self,
        prefix: &str,
        suffix: &str,
        options: CompletionOptions,
    ) -> Result<CompletionResult> {
        self.complete(&format!("{prefix}{suffix}"), options).await
    }

    /// The context window, in tokens, the loaded chat model actually runs
    /// with. `None` when unknown (the model is not loaded yet, or the backend
    /// does not say). Callers that size prompts to the window (research mode)
    /// fall back to the configured value.
    fn context_window(&self) -> Option<u32> {
        None
    }

    /// [`Self::context_window`] for backends that must ask for it: a remote
    /// provider looks its model up in the catalogue here. Defaults to the
    /// value the backend already knows.
    async fn resolve_context_window(&self) -> Option<u32> {
        self.context_window()
    }

    /// Generate a single embedding vector.
    async fn embed(&self, text: &str) -> Result<EmbeddingResult>;
    /// Generate embeddings for a batch of texts (may parallelize internally).
    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<EmbeddingResult>>;

    /// How many texts one embeddings request carries. Above 1, the email
    /// index hands texts to [`Self::embed_batch`] in groups of about this
    /// size; at 1 (the default) it calls [`Self::embed`] once per text.
    fn embedding_batch_size(&self) -> usize {
        1
    }

    /// Non-streaming multi-turn chat with tool definitions. Returns the
    /// assistant message (which may contain tool_calls the caller should resolve).
    async fn chat_with_tools(&self, messages: &[AiMessage], tools: &[serde_json::Value]) -> Result<AiMessage>;

    /// [`chat_with_tools`](Self::chat_with_tools) together with what the call
    /// used and cost, for callers that account for spend. The default reports
    /// no usage, which is right for the local backends; a paid backend
    /// overrides it.
    async fn chat_with_tools_metered(
        &self,
        messages: &[AiMessage],
        tools: &[serde_json::Value],
    ) -> Result<ToolStreamResult> {
        Ok(ToolStreamResult {
            message: self.chat_with_tools(messages, tools).await?,
            eval_count: None,
            prompt_eval_count: None,
            prefill_ms: None,
            cached_prompt_tokens: None,
            prefix_plan: None,
            sys_cached_before: None,
            sys_cached_after: None,
            system_prefix_tokens: None,
            stable_tokens: None,
            dropped_front_tokens: None,
            cost_usd: None,
            truncated: false,
        })
    }

    /// Streaming chat. `on_token` is called for each text chunk (owned String);
    /// returning `false` cancels the stream. Returns the full accumulated content.
    async fn chat_stream(
        &self,
        messages: Vec<AiMessage>,
        on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ChatStreamResult>;

    /// Streaming multi-turn chat WITH tool definitions. Streams assistant
    /// *prose* via `on_token` (returning `false` cancels) while still returning
    /// any structured `tool_calls` in the final `ToolStreamResult.message`.
    ///
    /// This unifies `chat_with_tools` (tools, no streaming) and `chat_stream`
    /// (streaming, no tools): the tool round can now stream synthesized prose to
    /// the user without losing the ability to dispatch tool calls.
    ///
    /// Tool-call *syntax* never reaches `on_token`, but prose the model writes
    /// before its tool calls may: providers that expose tool_calls
    /// structurally (Ollama, OpenRouter) stream content live and only learn at
    /// the end that the turn carried calls, and llama.cpp's `StreamGate` holds
    /// back the leading tokens until it can tell prose from a tool call, but
    /// forwards prose that comes before a call starting mid-reply. A caller
    /// that shows the stream must drop what it showed when the returned
    /// message carries tool calls (the chat turn clears the bubble). The
    /// returned message's `content` is empty whenever it carries tool calls.
    ///
    /// The default impl falls back to the blocking `chat_with_tools` and emits
    /// the resulting prose as a single chunk, and only for a turn without tool
    /// calls — correct, just not incremental.
    async fn chat_stream_with_tools(
        &self,
        messages: Vec<AiMessage>,
        tools: Vec<serde_json::Value>,
        mut on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ToolStreamResult> {
        let msg = self.chat_with_tools(&messages, &tools).await?;
        let has_tool_calls = msg.tool_calls.as_ref().is_some_and(|tc| !tc.is_empty());
        if !has_tool_calls && !msg.content.is_empty() {
            let _ = on_token(msg.content.clone());
        }
        Ok(ToolStreamResult {
            message: msg,
            eval_count: None,
            prompt_eval_count: None,
            prefill_ms: None,
            cached_prompt_tokens: None,
            prefix_plan: None,
            sys_cached_before: None,
            sys_cached_after: None,
            system_prefix_tokens: None,
            stable_tokens: None,
            dropped_front_tokens: None,
            cost_usd: None,
            truncated: false,
        })
    }

    /// Capability flags. Used to decide whether to use tool-calling vs RAG-only,
    /// streaming vs buffered, etc.
    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities::default()
    }

    /// Best-effort pre-warm: fire a tiny request so the model's weights are
    /// resident and any lazy allocations happen before the user's first turn.
    ///
    /// Backends that incur a heavy model-load cost (local llama.cpp, fresh
    /// Ollama processes) override this to actually run a minimal inference.
    /// Remote backends (OpenRouter) may leave the default no-op impl since
    /// they have nothing to warm up. Errors are intentionally swallowed —
    /// warmup failing must never block app startup.
    async fn warmup(&self) -> Result<()> {
        Ok(())
    }

    /// Best-effort: pre-decode the invariant chat prompt prefix (system
    /// message + empty-sources tail) into the backend's prompt cache so the
    /// first real chat turn skips most of its prefill. `messages` must be
    /// built by the same code path as a real turn (`chat::build_prompt`) so
    /// the cached bytes match byte-for-byte. Default is a no-op — only
    /// backends with a persistent KV/prompt cache (embedded llama.cpp)
    /// override it. Errors must never block the caller; they are logged and
    /// swallowed at the call site.
    async fn prewarm_chat_prefix(&self, _messages: Vec<AiMessage>) -> Result<()> {
        Ok(())
    }
}

// ── Split provider: chat from one backend, embeddings from another ─────────

/// Chat from one provider and embeddings from another. Used for an
/// OpenAI-compatible server, which usually serves chat only: its turns go to
/// the server, while the email index is built by the in-app embedding model
/// or by OpenRouter, whichever the user picked.
///
/// Every method is forwarded to `chat` except the embedding ones, which go to
/// `embeddings`. Forwarding is explicit for each trait method — including the
/// ones with default bodies — so a backend's own streaming, metering, context
/// window and warm-up are never silently replaced by the trait's fallbacks.
pub struct SplitProvider {
    chat: std::sync::Arc<dyn AIProvider>,
    embeddings: std::sync::Arc<dyn AIProvider>,
}

impl SplitProvider {
    pub fn new(chat: std::sync::Arc<dyn AIProvider>, embeddings: std::sync::Arc<dyn AIProvider>) -> Self {
        Self { chat, embeddings }
    }
}

#[async_trait]
impl AIProvider for SplitProvider {
    fn provider_type(&self) -> ProviderType {
        self.chat.provider_type()
    }

    fn embedding_provider_type(&self) -> ProviderType {
        self.embeddings.embedding_provider_type()
    }

    fn model_name(&self) -> &str {
        self.chat.model_name()
    }

    fn embedding_model_name(&self) -> &str {
        self.embeddings.embedding_model_name()
    }

    async fn is_available(&self) -> bool {
        self.chat.is_available().await
    }

    async fn is_embedding_available(&self) -> bool {
        self.embeddings.is_embedding_available().await
    }

    fn embedding_configured(&self) -> bool {
        self.embeddings.embedding_configured()
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        self.chat.list_models().await
    }

    async fn list_embedding_models(&self) -> Result<Vec<ModelInfo>> {
        self.embeddings.list_embedding_models().await
    }

    async fn complete(&self, prompt: &str, options: CompletionOptions) -> Result<CompletionResult> {
        self.chat.complete(prompt, options).await
    }

    async fn complete_with_prefix(
        &self,
        prefix: &str,
        suffix: &str,
        options: CompletionOptions,
    ) -> Result<CompletionResult> {
        self.chat.complete_with_prefix(prefix, suffix, options).await
    }

    fn context_window(&self) -> Option<u32> {
        self.chat.context_window()
    }

    async fn resolve_context_window(&self) -> Option<u32> {
        self.chat.resolve_context_window().await
    }

    async fn embed(&self, text: &str) -> Result<EmbeddingResult> {
        self.embeddings.embed(text).await
    }

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<EmbeddingResult>> {
        self.embeddings.embed_batch(texts).await
    }

    fn embedding_batch_size(&self) -> usize {
        self.embeddings.embedding_batch_size()
    }

    async fn chat_with_tools(&self, messages: &[AiMessage], tools: &[serde_json::Value]) -> Result<AiMessage> {
        self.chat.chat_with_tools(messages, tools).await
    }

    async fn chat_with_tools_metered(
        &self,
        messages: &[AiMessage],
        tools: &[serde_json::Value],
    ) -> Result<ToolStreamResult> {
        self.chat.chat_with_tools_metered(messages, tools).await
    }

    async fn chat_stream(
        &self,
        messages: Vec<AiMessage>,
        on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ChatStreamResult> {
        self.chat.chat_stream(messages, on_token).await
    }

    async fn chat_stream_with_tools(
        &self,
        messages: Vec<AiMessage>,
        tools: Vec<serde_json::Value>,
        on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ToolStreamResult> {
        self.chat.chat_stream_with_tools(messages, tools, on_token).await
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            embeddings: self.embeddings.capabilities().embeddings,
            ..self.chat.capabilities()
        }
    }

    /// Warms the chat backend only: the embedding model loads with the first
    /// indexing batch, as it does for the in-app runtime on its own.
    async fn warmup(&self) -> Result<()> {
        self.chat.warmup().await
    }

    async fn prewarm_chat_prefix(&self, messages: Vec<AiMessage>) -> Result<()> {
        self.chat.prewarm_chat_prefix(messages).await
    }
}

// ── Fake AI provider for tests ───────────────────────────────────────────────
//
// Lives in the production crate (not `#[cfg(test)]`) so integration tests and
// eval harnesses can use it without enabling cargo test mode. Tests that
// exercise AI-driven services should depend on `FakeAiProvider` instead of
// stubbing reqwest / Ollama HTTP.

use std::sync::{PoisonError, RwLock};

/// What [`FakeAiProvider::on_embed`] runs: it receives the number of `embed`
/// calls made so far.
type EmbedHook = Box<dyn Fn(usize) + Send + Sync>;

/// Deterministic in-memory `AIProvider` for tests. By default returns a fixed
/// canned response for every completion call; tests can pre-load specific
/// responses via [`push_completion`] / [`push_chat_response`].
///
/// Embeddings are derived from a SHA-256 of the input so they are stable
/// across runs but distinguish inputs.
pub struct FakeAiProvider {
    model: String,
    embedding_model: String,
    /// Length of the vectors `embed` returns. 8 by default (enough to rank
    /// similarity in tests); set to 768 with [`with_embedding_dim`] when a
    /// test writes vectors into a `vec0` table, whose dimension is fixed.
    embedding_dim: usize,
    /// What each `embed` call reports as charged (0 by default).
    embedding_cost_usd: f64,
    /// What `embedding_configured` answers (true by default).
    embedding_configured: bool,
    /// What `provider_type` answers (Ollama by default).
    provider_type: ProviderType,
    available: RwLock<bool>,
    /// FIFO of canned completion responses. When empty, falls back to
    /// `default_completion`.
    completions: RwLock<std::collections::VecDeque<CompletionResult>>,
    /// When set, `complete` returns this as an `AiError` instead of a canned
    /// reply, so callers' provider-failure branches are reachable in tests.
    completion_failure: RwLock<Option<String>>,
    /// Prefix/suffix pairs seen by `complete_with_prefix`, for assertions.
    prefix_completion_calls: RwLock<Vec<(String, String)>>,
    default_completion: RwLock<CompletionResult>,
    /// FIFO of canned chat responses. When empty, falls back to an empty
    /// assistant message.
    chats: RwLock<std::collections::VecDeque<AiMessage>>,
    /// Calls recorded for later assertion.
    completion_calls: RwLock<Vec<String>>,
    completion_shapes: RwLock<Vec<Option<crate::ai::json_shape::JsonShape>>>,
    chat_calls: RwLock<Vec<Vec<AiMessage>>>,
    /// When set, chat calls never return, like a model that has hung.
    chats_hang: RwLock<bool>,
    /// Which chat calls (1-based) report their reply as stopped at the token
    /// limit.
    truncated_chat_calls: RwLock<std::collections::HashSet<usize>>,
    embed_calls: RwLock<Vec<String>>,
    /// Called at the end of each `embed` with the number of calls so far.
    embed_hook: RwLock<Option<EmbedHook>>,
    /// What `embedding_batch_size` answers (1 by default).
    embedding_batch_size: usize,
    /// How many texts each `embed_batch` call carried, in call order.
    embed_batch_sizes: RwLock<Vec<usize>>,
    prewarm_calls: RwLock<Vec<Vec<AiMessage>>>,
    /// `chat_stream_with_tools` streams a reply's content even when it carries
    /// tool calls, as Ollama and OpenRouter do.
    streams_prose_before_tool_calls: bool,
    /// Optional `eval_count` returned by `chat_stream_with_tools` and
    /// `chat_stream` so token-aggregation tests can assert on persisted counts.
    chat_eval_count: Option<u32>,
}

impl FakeAiProvider {
    pub fn new() -> Self {
        Self {
            model: "fake-model".to_string(),
            embedding_model: "fake-embed-model".to_string(),
            embedding_dim: 8,
            embedding_cost_usd: 0.0,
            embedding_configured: true,
            provider_type: ProviderType::Ollama,
            available: RwLock::new(true),
            completions: RwLock::new(std::collections::VecDeque::new()),
            completion_failure: RwLock::new(None),
            prefix_completion_calls: RwLock::new(Vec::new()),
            default_completion: RwLock::new(CompletionResult {
                text: String::new(),
                prompt_tokens: 0,
                completion_tokens: 0,
                cost_usd: 0.0,
                model: "fake-model".to_string(),
                prefill_ms: None,
                cached_prompt_tokens: None,
                aux_plan: None,
                truncated: false,
            }),
            chats: RwLock::new(std::collections::VecDeque::new()),
            completion_calls: RwLock::new(Vec::new()),
            completion_shapes: RwLock::new(Vec::new()),
            chat_calls: RwLock::new(Vec::new()),
            chats_hang: RwLock::new(false),
            truncated_chat_calls: RwLock::new(std::collections::HashSet::new()),
            embed_calls: RwLock::new(Vec::new()),
            embed_hook: RwLock::new(None),
            embedding_batch_size: 1,
            embed_batch_sizes: RwLock::new(Vec::new()),
            prewarm_calls: RwLock::new(Vec::new()),
            streams_prose_before_tool_calls: false,
            chat_eval_count: None,
        }
    }

    /// Report `tokens` as `eval_count` on every streamed chat / tool round.
    pub fn with_chat_eval_count(mut self, tokens: u32) -> Self {
        self.chat_eval_count = Some(tokens);
        self
    }

    /// Stream a queued reply's content through `on_token` even when the reply
    /// carries tool calls, like the backends that report tool calls
    /// structurally after the prose.
    pub fn streaming_prose_before_tool_calls(mut self) -> Self {
        self.streams_prose_before_tool_calls = true;
        self
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    pub fn set_available(&self, available: bool) {
        *self.available.write().unwrap_or_else(PoisonError::into_inner) = available;
    }

    /// The (prefix, suffix) pairs passed to `complete_with_prefix`, in order.
    pub fn prefix_completion_calls(&self) -> Vec<(String, String)> {
        self.prefix_completion_calls
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Make every `complete` call fail with this message until cleared.
    pub fn fail_completions(&self, message: Option<&str>) {
        *self.completion_failure.write().unwrap_or_else(PoisonError::into_inner) = message.map(str::to_string);
    }

    /// Queue a canned completion. Returned in FIFO order from `complete`.
    pub fn push_completion(&self, text: impl Into<String>) {
        self.completions
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(CompletionResult {
                text: text.into(),
                prompt_tokens: 0,
                completion_tokens: 0,
                cost_usd: 0.0,
                model: self.model.clone(),
                prefill_ms: None,
                cached_prompt_tokens: None,
                aux_plan: None,
                truncated: false,
            });
    }

    /// Queue a canned completion with every field chosen by the test (e.g. a
    /// reported cost).
    pub fn push_completion_result(&self, result: CompletionResult) {
        self.completions
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(result);
    }

    /// Run `hook` at the end of every `embed` call, with the number of calls
    /// made so far — for tests that act while a run is in flight.
    pub fn on_embed(&self, hook: impl Fn(usize) + Send + Sync + 'static) {
        *self.embed_hook.write().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(hook));
    }

    /// Report `kind` as the backend type, for paths that depend on it (the
    /// budget meters only OpenRouter).
    pub fn with_provider_type(mut self, kind: ProviderType) -> Self {
        self.provider_type = kind;
        self
    }

    /// Report `cost_usd` as charged on every `embed` call.
    pub fn with_embedding_cost(mut self, cost_usd: f64) -> Self {
        self.embedding_cost_usd = cost_usd;
        self
    }

    /// Queue a canned completion that stopped at its output limit
    /// (`truncated`), as a provider reports a reply cut off mid-way.
    pub fn push_truncated_completion(&self, text: impl Into<String>) {
        self.completions
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(CompletionResult {
                text: text.into(),
                model: self.model.clone(),
                truncated: true,
                ..Default::default()
            });
    }

    /// Queue a canned chat response. Returned in FIFO order from
    /// `chat_with_tools`.
    pub fn push_chat_response(&self, content: impl Into<String>) {
        self.chats
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(AiMessage {
                role: "assistant".to_string(),
                content: content.into(),
                tool_calls: None,
            });
    }

    /// Make every later chat call hang, sending no token and no reply.
    pub fn hang_chats(&self) {
        *self.chats_hang.write().unwrap_or_else(PoisonError::into_inner) = true;
    }

    /// [`Self::push_chat_message`] for a reply the backend reports as stopped
    /// at its token limit.
    pub fn push_truncated_chat_message(&self, msg: AiMessage) {
        let queued = self.chats.read().unwrap_or_else(PoisonError::into_inner).len();
        let made = self.chat_calls.read().unwrap_or_else(PoisonError::into_inner).len();
        self.truncated_chat_calls
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(made + queued + 1);
        self.push_chat_message(msg);
    }

    /// Whether the chat call made last is one queued as truncated.
    fn last_chat_truncated(&self) -> bool {
        let made = self.chat_calls.read().unwrap_or_else(PoisonError::into_inner).len();
        self.truncated_chat_calls
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&made)
    }

    /// Queue a fully-formed canned chat response (e.g. one carrying
    /// `tool_calls`). Returned in FIFO order from `chat_with_tools` /
    /// `chat_stream_with_tools`.
    pub fn push_chat_message(&self, msg: AiMessage) {
        self.chats
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(msg);
    }

    /// The JSON shape each `complete` call asked for (`None` for free text),
    /// in call order.
    pub fn completion_shapes(&self) -> Vec<Option<crate::ai::json_shape::JsonShape>> {
        self.completion_shapes
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every prompt passed to `complete`, in call order.
    pub fn completion_calls(&self) -> Vec<String> {
        self.completion_calls
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every message list passed to `chat_with_tools`, in call order.
    pub fn chat_calls(&self) -> Vec<Vec<AiMessage>> {
        self.chat_calls.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Every text passed to `embed` (single or batch), in call order.
    pub fn embed_calls(&self) -> Vec<String> {
        self.embed_calls.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Every message list passed to `prewarm_chat_prefix`, in call order.
    pub fn prewarm_calls(&self) -> Vec<Vec<AiMessage>> {
        self.prewarm_calls
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Behave like a backend with no embedding model set up.
    pub fn without_embedding_model(mut self) -> Self {
        self.embedding_configured = false;
        self
    }

    /// Return `dim`-dimensional vectors from `embed` / `embed_batch`.
    pub fn with_embedding_dim(mut self, dim: usize) -> Self {
        self.embedding_dim = dim.max(1);
        self
    }

    /// Behave like a backend that sends `size` texts per embeddings request.
    pub fn with_embedding_batch_size(mut self, size: usize) -> Self {
        self.embedding_batch_size = size;
        self
    }

    /// How many texts each `embed_batch` call carried, in call order.
    pub fn embed_batch_sizes(&self) -> Vec<usize> {
        self.embed_batch_sizes
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Deterministic embedding of `self.embedding_dim` floats derived from
    /// SHA-256 digests of `text` (one digest per 8 floats, chained with a
    /// counter). Same input → same vector; distinct inputs almost always
    /// produce distinct vectors, which is enough for tests that need to
    /// assert similarity ranking.
    fn deterministic_embedding(&self, text: &str) -> Vec<f32> {
        use sha2::{Digest, Sha256};
        let mut out = Vec::with_capacity(self.embedding_dim);
        let mut counter: u32 = 0;
        while out.len() < self.embedding_dim {
            let mut hasher = Sha256::new();
            hasher.update(text.as_bytes());
            hasher.update(counter.to_le_bytes());
            let digest = hasher.finalize();
            for chunk in digest.chunks(4).take(8) {
                if out.len() == self.embedding_dim {
                    break;
                }
                // SHA-256 output is exactly 32 bytes → all 8 chunks are exactly
                // 4 bytes. `try_into()` is infallible by construction.
                #[allow(clippy::unwrap_used)]
                let bits = u32::from_le_bytes(chunk.try_into().unwrap());
                // Map u32 → [-1.0, 1.0).
                let f = (bits as f32 / u32::MAX as f32) * 2.0 - 1.0;
                out.push(f);
            }
            counter += 1;
        }
        out
    }
}

impl Default for FakeAiProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl AIProvider for FakeAiProvider {
    fn provider_type(&self) -> ProviderType {
        self.provider_type
    }

    async fn prewarm_chat_prefix(&self, messages: Vec<AiMessage>) -> Result<()> {
        self.prewarm_calls
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(messages);
        Ok(())
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    fn embedding_model_name(&self) -> &str {
        &self.embedding_model
    }

    fn embedding_configured(&self) -> bool {
        self.embedding_configured
    }

    async fn is_available(&self) -> bool {
        *self.available.read().unwrap_or_else(PoisonError::into_inner)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        Ok(vec![ModelInfo {
            id: self.model.clone(),
            name: self.model.clone(),
            pricing: ModelPricing {
                prompt: 0.0,
                completion: 0.0,
                request: 0.0,
            },
        }])
    }

    async fn list_embedding_models(&self) -> Result<Vec<ModelInfo>> {
        Ok(vec![ModelInfo {
            id: self.embedding_model.clone(),
            name: self.embedding_model.clone(),
            pricing: ModelPricing {
                prompt: 0.0,
                completion: 0.0,
                request: 0.0,
            },
        }])
    }

    async fn complete(&self, prompt: &str, options: CompletionOptions) -> Result<CompletionResult> {
        self.completion_calls
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(prompt.to_string());
        self.completion_shapes
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(options.json_shape);
        if let Some(message) = self
            .completion_failure
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Err(crate::models::error::AppError::AiError(message));
        }
        let popped = self
            .completions
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front();
        Ok(popped.unwrap_or_else(|| {
            self.default_completion
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }))
    }

    async fn complete_with_prefix(
        &self,
        prefix: &str,
        suffix: &str,
        options: CompletionOptions,
    ) -> Result<CompletionResult> {
        self.prefix_completion_calls
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push((prefix.to_string(), suffix.to_string()));
        self.complete(&format!("{prefix}{suffix}"), options).await
    }

    async fn embed(&self, text: &str) -> Result<EmbeddingResult> {
        let calls = {
            let mut calls = self.embed_calls.write().unwrap_or_else(PoisonError::into_inner);
            calls.push(text.to_string());
            calls.len()
        };
        if let Some(hook) = self.embed_hook.read().unwrap_or_else(PoisonError::into_inner).as_ref() {
            hook(calls);
        }
        Ok(EmbeddingResult {
            embedding: self.deterministic_embedding(text),
            tokens: 0,
            cost_usd: self.embedding_cost_usd,
        })
    }

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<EmbeddingResult>> {
        self.embed_batch_sizes
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(texts.len());
        let mut out = Vec::with_capacity(texts.len());
        for t in texts {
            out.push(self.embed(t).await?);
        }
        Ok(out)
    }

    fn embedding_batch_size(&self) -> usize {
        self.embedding_batch_size
    }

    async fn chat_with_tools(&self, messages: &[AiMessage], _tools: &[serde_json::Value]) -> Result<AiMessage> {
        self.chat_calls
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(messages.to_vec());
        let hangs = *self.chats_hang.read().unwrap_or_else(PoisonError::into_inner);
        if hangs {
            std::future::pending::<()>().await;
        }
        Ok(self
            .chats
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .unwrap_or_else(|| AiMessage {
                role: "assistant".to_string(),
                content: String::new(),
                tool_calls: None,
            }))
    }

    async fn chat_stream(
        &self,
        messages: Vec<AiMessage>,
        mut on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ChatStreamResult> {
        // Reuse chat_with_tools to grab the next canned response, then emit it
        // as a single token chunk so callers using streaming see the same text
        // as callers using non-streaming.
        let resp = self.chat_with_tools(&messages, &[]).await?;
        let _ = on_token(resp.content.clone());
        Ok(ChatStreamResult {
            content: resp.content,
            eval_count: self.chat_eval_count,
            prompt_eval_count: None,
            prefill_ms: None,
            cached_prompt_tokens: None,
            prefix_plan: None,
            sys_cached_before: None,
            sys_cached_after: None,
            system_prefix_tokens: None,
            stable_tokens: None,
            dropped_front_tokens: None,
            cost_usd: None,
            truncated: self.last_chat_truncated(),
        })
    }

    async fn chat_stream_with_tools(
        &self,
        messages: Vec<AiMessage>,
        tools: Vec<serde_json::Value>,
        mut on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ToolStreamResult> {
        let message = self.chat_with_tools(&messages, &tools).await?;
        let has_tool_calls = message.tool_calls.as_ref().is_some_and(|tc| !tc.is_empty());
        if (!has_tool_calls || self.streams_prose_before_tool_calls) && !message.content.is_empty() {
            let _ = on_token(message.content.clone());
        }
        Ok(ToolStreamResult {
            message,
            eval_count: self.chat_eval_count,
            prompt_eval_count: None,
            prefill_ms: None,
            cached_prompt_tokens: None,
            prefix_plan: None,
            sys_cached_before: None,
            sys_cached_after: None,
            system_prefix_tokens: None,
            stable_tokens: None,
            dropped_front_tokens: None,
            cost_usd: None,
            truncated: self.last_chat_truncated(),
        })
    }
}

// Implement Clone manually so tests can hand the same backing store to multiple
// services without re-pushing canned responses. Wrap state in `Arc` for sharing.
impl Clone for FakeAiProvider {
    fn clone(&self) -> Self {
        // Tests that need shared state should instead wrap in `Arc<FakeAiProvider>`
        // and clone the Arc. A trait impl can't return Self by reference so this
        // makes a fresh, empty fake — caller error if they expected shared state.
        Self::new().with_model(self.model.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── SplitProvider ────────────────────────────────────────────────────

    fn split() -> (
        std::sync::Arc<FakeAiProvider>,
        std::sync::Arc<FakeAiProvider>,
        SplitProvider,
    ) {
        let chat = std::sync::Arc::new(FakeAiProvider::new().with_model("server-chat"));
        let embeddings = std::sync::Arc::new(FakeAiProvider::new().with_model("local"));
        let provider = SplitProvider::new(chat.clone(), embeddings.clone());
        (chat, embeddings, provider)
    }

    #[tokio::test]
    async fn split_provider_chats_with_one_backend_and_embeds_with_the_other() {
        let (chat, embeddings, provider) = split();
        chat.push_completion("from the server");
        let reply = provider.complete("hi", CompletionOptions::default()).await.unwrap();
        assert_eq!(reply.text, "from the server");
        assert_eq!(chat.completion_calls(), vec!["hi"]);
        assert!(
            embeddings.completion_calls().is_empty(),
            "no chat reaches the embedding backend"
        );

        provider.embed("mail text").await.unwrap();
        provider.embed_batch(&["a".into(), "b".into()]).await.unwrap();
        assert_eq!(embeddings.embed_calls(), vec!["mail text", "a", "b"]);
        assert!(chat.embed_calls().is_empty(), "no mail is embedded by the chat server");
    }

    #[tokio::test]
    async fn split_provider_names_each_side_and_streams_from_the_chat_backend() {
        let (chat, _embeddings, provider) = split();
        assert_eq!(provider.model_name(), "server-chat");
        assert_eq!(provider.embedding_model_name(), "fake-embed-model");
        chat.push_chat_response("streamed");
        let result = provider.chat_stream(vec![], Box::new(|_| true)).await.unwrap();
        assert_eq!(result.content, "streamed");
        assert_eq!(chat.chat_calls().len(), 1);
    }

    #[test]
    fn split_provider_sends_as_many_chunks_per_request_as_its_embedding_backend() {
        let chat = std::sync::Arc::new(FakeAiProvider::new().with_embedding_batch_size(8));
        let embeddings = std::sync::Arc::new(FakeAiProvider::new().with_embedding_batch_size(3));
        assert_eq!(SplitProvider::new(chat, embeddings).embedding_batch_size(), 3);
        assert_eq!(
            FakeAiProvider::new().embedding_batch_size(),
            1,
            "one chunk per request unless a backend says otherwise"
        );
    }

    #[tokio::test]
    async fn split_provider_reports_the_embedding_backend_setup() {
        let chat = std::sync::Arc::new(FakeAiProvider::new());
        let unset = std::sync::Arc::new(FakeAiProvider::new().without_embedding_model());
        let provider = SplitProvider::new(chat.clone(), unset);
        assert!(
            !provider.embedding_configured(),
            "follows the embedding backend, not the chat one"
        );
        chat.set_available(false);
        assert!(!provider.is_available().await, "availability is the chat server's");
    }

    #[tokio::test]
    async fn complete_returns_canned_then_default() {
        let p = FakeAiProvider::new();
        p.push_completion("first");
        p.push_completion("second");
        let r1 = p.complete("prompt-1", CompletionOptions::default()).await.unwrap();
        let r2 = p.complete("prompt-2", CompletionOptions::default()).await.unwrap();
        let r3 = p.complete("prompt-3", CompletionOptions::default()).await.unwrap();
        assert_eq!(r1.text, "first");
        assert_eq!(r2.text, "second");
        assert_eq!(r3.text, ""); // default
        assert_eq!(p.completion_calls(), vec!["prompt-1", "prompt-2", "prompt-3"]);
    }

    #[tokio::test]
    async fn embed_is_deterministic() {
        let p = FakeAiProvider::new();
        let a = p.embed("hello").await.unwrap();
        let b = p.embed("hello").await.unwrap();
        let c = p.embed("world").await.unwrap();
        assert_eq!(a.embedding, b.embedding);
        assert_ne!(a.embedding, c.embedding);
        assert_eq!(a.embedding.len(), 8);
    }

    #[tokio::test]
    async fn chat_stream_with_tools_default_streams_prose() {
        use std::sync::{Arc, Mutex};
        let p = FakeAiProvider::new();
        p.push_chat_response("hello world");
        let tokens = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = tokens.clone();
        let msg = AiMessage {
            role: "user".to_string(),
            content: "hi".to_string(),
            tool_calls: None,
        };
        let result = p
            .chat_stream_with_tools(
                vec![msg],
                vec![],
                Box::new(move |t| {
                    sink.lock().unwrap_or_else(PoisonError::into_inner).push(t);
                    true
                }),
            )
            .await
            .unwrap();
        assert_eq!(result.message.content, "hello world");
        assert!(result.message.tool_calls.is_none());
        assert_eq!(
            *tokens.lock().unwrap_or_else(PoisonError::into_inner),
            vec!["hello world".to_string()]
        );
    }

    #[tokio::test]
    async fn chat_stream_with_tools_default_suppresses_prose_on_tool_call() {
        use std::sync::{Arc, Mutex};
        let p = FakeAiProvider::new();
        p.push_chat_message(AiMessage {
            role: "assistant".to_string(),
            content: "internal planning that must not leak".to_string(),
            tool_calls: Some(vec![AiToolCall {
                function: AiToolCallFunction {
                    name: "search_emails".to_string(),
                    arguments: serde_json::json!({"query": "invoices"}),
                },
            }]),
        });
        let tokens = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = tokens.clone();
        let msg = AiMessage {
            role: "user".to_string(),
            content: "find invoices".to_string(),
            tool_calls: None,
        };
        let result = p
            .chat_stream_with_tools(
                vec![msg],
                vec![],
                Box::new(move |t| {
                    sink.lock().unwrap_or_else(PoisonError::into_inner).push(t);
                    true
                }),
            )
            .await
            .unwrap();
        assert!(
            tokens.lock().unwrap_or_else(PoisonError::into_inner).is_empty(),
            "tool-call turns must not stream prose"
        );
        let calls = result.message.tool_calls.expect("tool_calls preserved");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].function.name, "search_emails");
    }

    #[tokio::test]
    async fn chat_records_calls() {
        let p = FakeAiProvider::new();
        p.push_chat_response("hi back");
        let msg = AiMessage {
            role: "user".to_string(),
            content: "hi".to_string(),
            tool_calls: None,
        };
        let resp = p.chat_with_tools(std::slice::from_ref(&msg), &[]).await.unwrap();
        assert_eq!(resp.content, "hi back");
        let calls = p.chat_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][0].content, "hi");
    }
}
