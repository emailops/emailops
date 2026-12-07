use std::sync::Arc;

/// Default idle window before a loaded local model is evicted from RAM.
/// Overridable via the `chat.keep_alive_seconds` preference.
const DEFAULT_KEEP_ALIVE_SECS: u32 = 30 * 60;

use crate::ai::ollama::OllamaClient;
use crate::ai::openrouter::{validated_embedding, EmbeddingDimensions, OpenRouterClient};
use crate::ai::provider::{
    AIProvider, AiMessage, ChatStreamResult, CompletionOptions, CompletionResult, EmbeddingResult, ModelInfo,
    ProviderType, ToolStreamResult,
};
use crate::db::Database;
use crate::models::error::{AppError, Result};
use crate::models::{AiConfig, AiLogEvent, AiUsageSummary};
use crate::services::ai_server::{self, EmbeddingSource, ServerSettingsInput, ServerSettingsPlan};

/// Shown when the configured provider is the embedded runtime but this build
/// was compiled without it (`--no-default-features`, e.g. the Intel-mac bundle
/// or a CI packaging artifact).
#[cfg(not(feature = "llamacpp"))]
const EMBEDDED_AI_UNAVAILABLE: &str = "This build of EmailOps does not include the embedded AI runtime. \
     Choose Ollama or OpenRouter in Settings → AI, or install a build with embedded AI.";

/// Shown when the runtime *is* compiled in but the machine cannot execute it —
/// the universal bundle's x86_64 slice running on an Intel Mac.
#[cfg(feature = "llamacpp")]
const EMBEDDED_AI_UNSUPPORTED_HOST: &str = "The embedded AI runtime requires an Apple Silicon Mac (M1 or newer). \
     Choose OpenRouter in Settings → AI to use the AI features on this Mac.";

/// Refuse the embedded runtime on hosts that cannot run it, before any model is
/// loaded. Without this the failure surfaces several seconds later as an opaque
/// `Decode Error -3: unknown` from the first prefill, on every single turn.
#[cfg(feature = "llamacpp")]
fn ensure_embedded_runtime_supported() -> Result<()> {
    if crate::ai::gpu_plan::embedded_runtime_supported(std::env::consts::OS, std::env::consts::ARCH) {
        return Ok(());
    }
    Err(AppError::AiError(EMBEDDED_AI_UNSUPPORTED_HOST.to_string()))
}

const KEYRING_SERVICE: &str = "emailops";
const OPENROUTER_KEY_ID: &str = "openrouter_api_key";
pub(crate) const OPENROUTER_DEV_KEY_PREF: &str = "openrouter_api_key_dev";
const OPENROUTER_ZDR_PREF: &str = "openrouter_zdr";
/// The OpenRouter embedding model that passed the dimension probe, and how it
/// is asked for vectors (`requested` / `native`). `ai_embedding_model` is
/// shared by every provider, so OpenRouter embeds only while it equals this.
const OPENROUTER_EMBED_VALIDATED_PREF: &str = "openrouter_embedding_validated_model";
const OPENROUTER_EMBED_DIMENSIONS_PREF: &str = "openrouter_embedding_dimensions";

/// Every provider a config can be saved for.
const PROVIDERS: [&str; 4] = ["llamacpp", "ollama", "openrouter", ai_server::PROVIDER_ID];
/// The in-app embedding model a fresh install is configured with.
const DEFAULT_LLAMACPP_EMBEDDING_MODEL: &str = "nomic-embed-text-v1.5-q4_k_m";

/// Preference holding the chat model last saved for `provider`.
fn remembered_model_pref(provider: &str) -> String {
    format!("ai_model:{provider}")
}

/// Preference holding the embedding model last saved for `provider`.
fn remembered_embedding_pref(provider: &str) -> String {
    format!("ai_embedding_model:{provider}")
}

/// The models a provider was last saved with; `None` when nothing is known.
/// An empty embedding model is OpenRouter's "none" (keyword-only search).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderModels {
    pub model: Option<String>,
    pub embedding_model: Option<String>,
}

/// Whether `provider` can compute Embeddings with `model`. OpenRouter takes a
/// `vendor/model` id or none; the in-app runtime a catalogue embedding model.
/// Ollama has no list to check against and namespaced ids of its own, so it
/// refuses only what is known to be another provider's: a catalogue GGUF id
/// or `openrouter_model`, the embedding model remembered for OpenRouter.
///
/// `provider` is the embedding backend (see [`embedding_backend`]). An
/// OpenAI-compatible server lists ids of its own, any of which it may serve,
/// or none (keyword-only search); only a catalogue GGUF id is certainly wrong.
fn embedding_model_usable(provider: &str, model: &str, openrouter_model: Option<&str>) -> bool {
    use crate::ai::model_catalog;
    match provider {
        "openrouter" => model.is_empty() || crate::ai::openrouter::is_openrouter_model_id(model),
        "llamacpp" => model_catalog::embedding_models().any(|m| m.id == model),
        ai_server::PROVIDER_ID => model.is_empty() || model_catalog::find(model).is_none(),
        _ => !model.is_empty() && model_catalog::find(model).is_none() && openrouter_model != Some(model),
    }
}

fn default_embedding_model(provider: &str) -> &'static str {
    match provider {
        "openrouter" | ai_server::PROVIDER_ID => "",
        "llamacpp" => DEFAULT_LLAMACPP_EMBEDDING_MODEL,
        _ => crate::services::embeddings::DEFAULT_EMBEDDING_MODEL,
    }
}

/// The provider whose embedding models `provider` uses: itself, except for the
/// OpenAI-compatible server, which embeds with itself, the in-app model or
/// OpenRouter as its stored embedding source says.
fn embedding_backend(provider: &str, source: EmbeddingSource) -> &str {
    match (provider, source) {
        (ai_server::PROVIDER_ID, EmbeddingSource::InApp) => "llamacpp",
        (ai_server::PROVIDER_ID, EmbeddingSource::OpenRouter) => "openrouter",
        _ => provider,
    }
}

/// Whether the in-app embedding model can run here: compiled in, and a host
/// the embedded runtime executes on.
fn in_app_embeddings_supported() -> bool {
    cfg!(feature = "llamacpp")
        && crate::ai::gpu_plan::embedded_runtime_supported(std::env::consts::OS, std::env::consts::ARCH)
}

/// Shown when the OpenAI-compatible server is set to index mail with the in-app
/// model on a build or machine where it cannot run.
#[cfg(not(feature = "llamacpp"))]
const IN_APP_EMBEDDINGS_UNAVAILABLE: &str = "This build of EmailOps does not include the in-app embedding model. \
     Choose the server or OpenRouter for the email index in Settings → AI.";

/// What Settings sends when the AI config is saved.
#[derive(Debug, Clone, Default)]
pub struct AiSettingsInput {
    pub provider: String,
    pub model: String,
    pub embedding_model: Option<String>,
    /// A new OpenRouter key; `None` or empty keeps the stored one.
    pub api_key: Option<String>,
    pub monthly_budget_usd: f64,
    pub thinking_enabled: Option<bool>,
    pub zero_data_retention: Option<bool>,
    /// Required when `provider` is the OpenAI-compatible server.
    pub server: Option<ServerSettingsInput>,
}

/// An AI config every field of which has been checked (and whose server
/// embedding model has passed its probe). Only [`AiService::prepare_ai_settings`]
/// makes one, so nothing is written before everything was validated.
#[derive(Debug)]
pub struct PreparedAiSettings {
    input: AiSettingsInput,
    server: Option<ServerSettingsPlan>,
    /// The server embedding model that just passed the probe, as stored in the
    /// validated preference, how to ask it for vectors, and the dimension its
    /// vectors have.
    server_embedding: Option<(String, EmbeddingDimensions)>,
    /// The dimension the just-validated embedding model returns. `Some` when
    /// it differs from the dimension the vector indexes are built at:
    /// [`AiService::apply_ai_settings`] rebuilds them at this size, which
    /// re-embeds the whole index (see [`Database::rebuild_vector_index`]).
    index_rebuild_dim: Option<usize>,
}

/// The value of the validated-model preference for a server embedding model:
/// a probe holds for that model on that server only.
fn server_embedding_key(base_url: &str, model: &str) -> String {
    format!("{base_url} {model}")
}

/// The embedding model a save stores, and what it replaced when it had to.
#[derive(Debug, PartialEq, Eq)]
pub struct EmbeddingModelPlan {
    pub model: String,
    /// The model that was asked for (or stored) but `provider` cannot use.
    pub corrected_from: Option<String>,
}

/// Decide the embedding model to store when `provider` is saved. `requested`
/// is what the caller asked for (`None` keeps `current`, the stored one). The
/// preference is shared by every provider, so either can be another
/// provider's id: that is replaced by the model `remembered` for this
/// provider, else by the provider's default.
pub fn plan_embedding_model(
    provider: &str,
    requested: Option<&str>,
    current: Option<&str>,
    remembered: Option<&str>,
    openrouter_model: Option<&str>,
) -> EmbeddingModelPlan {
    let usable = |model: &&str| embedding_model_usable(provider, model, openrouter_model);
    let candidate = requested.or(current);
    if let Some(model) = candidate.filter(usable) {
        return EmbeddingModelPlan {
            model: model.to_string(),
            corrected_from: None,
        };
    }
    EmbeddingModelPlan {
        model: remembered
            .filter(usable)
            .unwrap_or_else(|| default_embedding_model(provider))
            .to_string(),
        corrected_from: candidate.map(str::to_string),
    }
}

pub struct AiService {
    provider: Arc<dyn AIProvider>,
    db: Arc<Database>,
}

// ── Cached llama.cpp runtime ─────────────────────────────────────────────────
//
// Historically `load_provider` constructed a fresh `LlamaCppRuntime` on every
// call, which meant the GGUF (2–4 GB for chat models) was reloaded from disk
// at the start of every chat turn — a 3–6 s tax on the first token of every
// message. The cache below keys a single `Arc<LlamaCppRuntime>` by the exact
// (chat_path, embed_path) tuple so that as long as the user doesn't swap
// models the runtime — and therefore the loaded weights — is reused.
//
// When the user changes models (chat or embedding) the cached entry is
// replaced and the previous runtime is dropped; its `spawn_eviction_task`
// weak-ref exits cleanly on the next poll.
#[cfg(feature = "llamacpp")]
struct CachedLlamaCppRuntime {
    chat_path: Option<std::path::PathBuf>,
    embed_path: Option<std::path::PathBuf>,
    runtime: Arc<crate::ai::llama_cpp::runtime::LlamaCppRuntime>,
}

#[cfg(feature = "llamacpp")]
static LLAMACPP_RUNTIME_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<CachedLlamaCppRuntime>>> =
    std::sync::OnceLock::new();

/// Release the embedded AI runtime before the process exits.
///
/// ggml asserts at `exit()` that every Metal buffer has been released, and
/// aborts the process otherwise — so quitting with a model still loaded turns
/// a clean quit into `SIGABRT`. Call this from every process that can load the
/// embedded provider (the Tauri app on `RunEvent::Exit`, and `emailops-cli`
/// before returning from `main`).
///
/// Safe to call when no model was ever loaded, when the `llamacpp` feature is
/// off (it compiles to a no-op), and more than once.
pub fn shutdown_local_ai() {
    #[cfg(feature = "llamacpp")]
    {
        // Bounded: an in-flight generation keeps decoding until it finishes,
        // and we would rather fall through to the caller's backstop than hang
        // the user's quit behind a long completion.
        const SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

        let Some(cache) = LLAMACPP_RUNTIME_CACHE.get() else {
            return; // never initialised — nothing was ever loaded
        };
        let runtime = {
            let mut guard = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // Take the entry so a late `get_or_create` cannot hand the
            // half-torn-down runtime to a new caller during shutdown.
            guard.take().map(|cached| cached.runtime)
        };
        if let Some(runtime) = runtime {
            if !runtime.shutdown(SHUTDOWN_TIMEOUT) {
                crate::services::logger::log(
                    "debug",
                    "ai",
                    "llamacpp: inference thread still busy at shutdown; exiting without waiting".to_string(),
                );
            }
        }
    }
}

/// Release the embedded AI runtime, then leave the process without running C++
/// static destructors.
///
/// The single exit path for every binary that can load the embedded provider —
/// the desktop app, `emailops-cli`, and the `examples/*` tools. Skipping the
/// destructors is the backstop: [`shutdown_local_ai`] removes the usual cause,
/// but the bundled embedding runtime and any future vendored at-exit hook can
/// abort the same way, and a crash on exit is never worth the destructors we
/// skip. Safe here — SQLite is in WAL mode and nothing of ours registers an
/// `atexit` handler.
///
/// macOS-only in effect: the abort comes from ggml's Metal residency-set
/// assert, which has no equivalent in the Vulkan/CPU builds, so other platforms
/// exit normally.
pub fn shutdown_and_exit(code: i32) -> ! {
    shutdown_local_ai();

    #[cfg(target_os = "macos")]
    {
        // SAFETY: `_exit` terminates the process; nothing runs after it.
        unsafe { libc::_exit(code) }
    }
    #[cfg(not(target_os = "macos"))]
    std::process::exit(code)
}

/// Whether a cached `LlamaCppRuntime` keyed by `(cached_chat, cached_embed)`
/// satisfies a request for `(requested_chat, requested_embed)`.
///
/// An embed-only request (`requested_chat == None`) reuses any cached runtime
/// with the same `embed_path`, keeping the loaded chat model (weights + KV
/// cache) warm instead of evicting it whenever semantic search, background
/// indexing, or memory recall computes an embedding while a different chat
/// model is active (e.g. CLI `--model` / per-turn override).
#[cfg(any(test, feature = "llamacpp"))]
fn llamacpp_runtime_matches(
    cached_chat: Option<&std::path::Path>,
    cached_embed: Option<&std::path::Path>,
    requested_chat: Option<&std::path::Path>,
    requested_embed: Option<&std::path::Path>,
) -> bool {
    cached_embed == requested_embed && (requested_chat.is_none() || cached_chat == requested_chat)
}

#[cfg(feature = "llamacpp")]
fn get_or_create_llamacpp_runtime(
    chat_path: Option<std::path::PathBuf>,
    embed_path: Option<std::path::PathBuf>,
    keep_alive_secs: u32,
    n_ctx_override: u32,
) -> Arc<crate::ai::llama_cpp::runtime::LlamaCppRuntime> {
    use crate::ai::llama_cpp::runtime::LlamaCppRuntime;

    let cache = LLAMACPP_RUNTIME_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    let replaced = {
        let mut guard = cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        // Reuse when the cached runtime satisfies the request. Push live
        // preferences onto the reused runtime — `set_n_ctx_override` respawns
        // the actor if the window changed.
        if let Some(existing) = guard.as_ref() {
            if llamacpp_runtime_matches(
                existing.chat_path.as_deref(),
                existing.embed_path.as_deref(),
                chat_path.as_deref(),
                embed_path.as_deref(),
            ) {
                existing.runtime.set_keep_alive_secs(keep_alive_secs);
                existing.runtime.set_n_ctx_override(n_ctx_override);
                return Arc::clone(&existing.runtime);
            }
        }

        let runtime = LlamaCppRuntime::new(chat_path.clone(), embed_path.clone());
        runtime.set_keep_alive_secs(keep_alive_secs);
        runtime.set_n_ctx_override(n_ctx_override);
        let old = guard.replace(CachedLlamaCppRuntime {
            chat_path,
            embed_path,
            runtime: Arc::clone(&runtime),
        });
        (old, runtime)
    };

    // Release the previous runtime's loaded weights and Metal context BEFORE
    // returning the new (still-unloaded) runtime so two multi-GB chat models
    // cannot stay resident in unified RAM simultaneously and trigger Metal OOM.
    if let Some(old) = replaced.0 {
        const SWAP_SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
        let _ = old.runtime.shutdown(SWAP_SHUTDOWN_TIMEOUT);
    }

    replaced.1
}

/// `keep_alive_secs` value meaning "never evict" (Settings writes `-1`).
pub const KEEP_ALIVE_FOREVER: u32 = u32::MAX;

/// Idle seconds a `0` keep-alive still waits before freeing the model: long
/// enough to span the gaps between one turn's tool rounds, so the model is
/// freed after the answer rather than reloaded in the middle of it.
const KEEP_ALIVE_ZERO_GRACE_SECS: i64 = 5;

/// Read the `chat.keep_alive_seconds` preference (default 30 min).
pub fn load_keep_alive_secs(db: &Database) -> u32 {
    keep_alive_from_pref(db.get_preference("chat.keep_alive_seconds").ok().flatten().as_deref())
}

/// The keep-alive a preference value asks for, as Settings writes it:
/// negative → [`KEEP_ALIVE_FOREVER`], `0` → free the model after use, other
/// values in seconds with a one-minute floor (so a mistyped handful of
/// seconds does not throw away the prompt cache every turn). Missing or
/// unparseable → the 30-minute default.
pub fn keep_alive_from_pref(raw: Option<&str>) -> u32 {
    match raw.and_then(|s| s.trim().parse::<i64>().ok()) {
        None => DEFAULT_KEEP_ALIVE_SECS,
        Some(n) if n < 0 => KEEP_ALIVE_FOREVER,
        Some(0) => 0,
        Some(n) => u32::try_from(n).unwrap_or(KEEP_ALIVE_FOREVER - 1).max(60),
    }
}

/// Whether a model idle for `idle_secs` should be dropped under `keep_alive`.
pub fn should_evict(keep_alive: u32, idle_secs: i64) -> bool {
    match keep_alive {
        KEEP_ALIVE_FOREVER => false,
        0 => idle_secs >= KEEP_ALIVE_ZERO_GRACE_SECS,
        secs => idle_secs >= i64::from(secs),
    }
}

/// A context window pinned for this process; `0` when none is.
static RUN_N_CTX: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Pin the embedded model's context window for this process, over the stored
/// `chat.n_ctx` preference — which is left untouched, so an eval can run at
/// the 8k tier without changing what the app is set to. `0` removes the pin.
/// Returns the pin it replaced.
#[cfg(any(test, feature = "eval"))]
pub fn pin_run_n_ctx(n_ctx: u32) -> u32 {
    RUN_N_CTX.swap(n_ctx, std::sync::atomic::Ordering::Relaxed)
}

/// Read the `chat.n_ctx` preference: the user's configured context window for
/// the embedded llama.cpp chat model. `0` (or unset / unparseable) means
/// "auto" — let the runtime pick the model's trained context capped at the
/// default. The hard `[floor, model-trained]` clamp lives in
/// `planner::effective_n_ctx`, so this reader only sanitises garbage to `0`.
///
/// A window pinned for this process (see [`pin_run_n_ctx`]) wins over the
/// preference.
pub fn load_n_ctx_override(db: &Database) -> u32 {
    let pinned = RUN_N_CTX.load(std::sync::atomic::Ordering::Relaxed);
    if pinned > 0 {
        return pinned;
    }
    db.get_preference("chat.n_ctx")
        .ok()
        .flatten()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0)
}

/// Format `keep_alive_secs` for Ollama's `keep_alive` field. Ollama accepts
/// "30m", "1h", "-1" (forever), "0" (unload immediately).
fn format_ollama_keep_alive(secs: u32) -> String {
    if secs == KEEP_ALIVE_FOREVER {
        "-1".to_string()
    } else if secs == 0 {
        "0".to_string()
    } else if secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{}s", secs)
    }
}

impl AiService {
    fn env_openrouter_api_key() -> Option<String> {
        std::env::var("OPENROUTER_API_KEY")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    fn use_dev_ai_keys() -> bool {
        cfg!(debug_assertions)
    }

    pub fn has_openrouter_api_key(db: &Database) -> Result<bool> {
        if Self::env_openrouter_api_key().is_some() {
            return Ok(true);
        }
        if Self::use_dev_ai_keys() {
            return Ok(db.get_preference(OPENROUTER_DEV_KEY_PREF)?.is_some());
        }
        Ok(db.get_preference("openrouter_api_key_id")?.is_some())
    }

    pub fn load_openrouter_api_key(db: &Database) -> Result<String> {
        if let Some(key) = Self::env_openrouter_api_key() {
            return Ok(key);
        }
        Self::load_openrouter_api_key_from(db, Self::use_dev_ai_keys())
    }

    pub(crate) fn load_openrouter_api_key_from(db: &Database, dev: bool) -> Result<String> {
        if dev {
            return db
                .get_preference(OPENROUTER_DEV_KEY_PREF)?
                .ok_or_else(|| AppError::AiError("OpenRouter API key not configured".to_string()));
        }

        // Treat `openrouter_api_key_id` strictly as a presence marker and
        // always look up the constant `OPENROUTER_KEY_ID` in the vault. Reading
        // the vault account name from `user_preferences` would allow a tampered
        // preference to pull another secret (e.g. an OAuth token) out of the
        // shared `"emailops"` vault namespace.
        let _configured = db
            .get_preference("openrouter_api_key_id")?
            .ok_or_else(|| AppError::AiError("OpenRouter API key not configured".to_string()))?;
        super::secrets_vault::get(KEYRING_SERVICE, OPENROUTER_KEY_ID)?
            .ok_or_else(|| AppError::AiError("OpenRouter API key not configured".to_string()))
    }

    pub fn store_openrouter_api_key(db: &Database, key: &str) -> Result<()> {
        if Self::env_openrouter_api_key().is_some() {
            return Ok(());
        }
        if Self::use_dev_ai_keys() {
            db.set_preference(OPENROUTER_DEV_KEY_PREF, key)?;
            db.set_preference("openrouter_api_key_id", OPENROUTER_KEY_ID)?;
            return Ok(());
        }

        super::secrets_vault::set(KEYRING_SERVICE, OPENROUTER_KEY_ID, key)?;
        db.set_preference("openrouter_api_key_id", OPENROUTER_KEY_ID)?;
        Ok(())
    }

    pub fn new(db: Arc<Database>) -> Result<Self> {
        let provider = Self::load_provider(&db)?;
        Ok(Self { provider, db })
    }

    /// Build an `AiService` around an already-constructed provider. Used by
    /// eval harnesses that want to exercise the extraction pipeline with a
    /// specific embedded model without mutating the user's prefs.
    pub fn with_provider(db: Arc<Database>, provider: Arc<dyn AIProvider>) -> Self {
        Self { provider, db }
    }

    pub fn provider(&self) -> &dyn AIProvider {
        self.provider.as_ref()
    }

    pub async fn reload_provider(&mut self) -> Result<()> {
        self.provider = Self::load_provider(&self.db)?;
        Ok(())
    }

    /// Build a provider with a custom provider name and model (e.g., for classification).
    pub fn build_provider(db: &Database, provider_name: &str, model: &str) -> Result<Arc<dyn AIProvider>> {
        let keep_alive_secs = load_keep_alive_secs(db);
        let ollama_keep_alive = format_ollama_keep_alive(keep_alive_secs);
        match provider_name {
            "ollama" => Ok(Arc::new(
                OllamaClient::new_with_models(Some(model), None).with_keep_alive(ollama_keep_alive),
            )),
            "openrouter" => {
                let mut config = Self::get_config(db)?;
                config.model = model.to_string();
                Ok(Arc::new(Self::openrouter_client(db, config)?))
            }
            ai_server::PROVIDER_ID => {
                let mut config = Self::get_config(db)?;
                config.model = model.to_string();
                Self::openai_compatible_provider(db, config)
            }
            #[cfg(feature = "llamacpp")]
            "llamacpp" => {
                use crate::ai::llama_cpp::LlamaCppBackend;
                ensure_embedded_runtime_supported()?;
                // Resolve the embedding model via `get_config` (not a raw pref
                // read) so `build_provider` and `load_provider_with_model`
                // compute identical `(chat_path, embed_path)` cache keys even
                // when `ai_embedding_model` has not been written explicitly.
                let embedding_model = Self::get_config(db)?.embedding_model;
                let (chat_path, embed_path) = llamacpp_model_paths(db, model, &embedding_model);
                // Reuse the cached runtime when (chat_path, embed_path) match
                // an earlier load — avoids reloading the multi-GB GGUF every
                // turn. See CachedLlamaCppRuntime above.
                let runtime =
                    get_or_create_llamacpp_runtime(chat_path, embed_path, keep_alive_secs, load_n_ctx_override(db));
                Ok(Arc::new(LlamaCppBackend::new(
                    runtime,
                    model.to_string(),
                    embedding_model,
                )))
            }
            // Without the `llamacpp` feature there is no arm above to match, so
            // a saved "llamacpp" preference used to fall through to Ollama and
            // report "check that Ollama is running" — blaming a component the
            // user never chose. Fail with what is actually wrong instead.
            #[cfg(not(feature = "llamacpp"))]
            "llamacpp" => Err(AppError::AiError(EMBEDDED_AI_UNAVAILABLE.to_string())),
            _ => Ok(Arc::new(
                OllamaClient::new_with_models(Some(model), None).with_keep_alive(ollama_keep_alive),
            )),
        }
    }

    pub fn load_provider(db: &Database) -> Result<Arc<dyn AIProvider>> {
        Self::load_provider_with_model(db, None)
    }

    /// Load a provider purely for computing embeddings (semantic search,
    /// background email/memory indexing, draft RAG lookup).
    ///
    /// For embedded `llamacpp`, passes `chat_path = None` into the runtime
    /// cache so any already-loaded chat runtime sharing the same embedding
    /// model is reused directly — never evicting a 22 GB chat model just
    /// because the stored `ai_model` pref differs from an active per-turn or
    /// CLI `--model` override.
    pub fn load_embedding_provider(db: &Database) -> Result<Arc<dyn AIProvider>> {
        if !db.is_ai_enabled()? {
            return Err(AppError::AiDisabled);
        }
        let config = Self::get_config(db)?;
        if config.provider == "llamacpp" {
            return Self::in_app_embedder(db, &config.embedding_model);
        }
        Self::load_provider_with_model(db, None)
    }

    /// The OpenRouter client for `config`: the stored key, the data policy,
    /// and embeddings enabled only for a model that passed the probe.
    fn openrouter_client(db: &Database, config: AiConfig) -> Result<OpenRouterClient> {
        let key = Self::load_openrouter_api_key(db)?;
        let dimensions = Self::openrouter_embedding_dimensions(db, &config.embedding_model)?;
        let index_dim = crate::db::embeddings::email_index_dim(db)?;
        Ok(OpenRouterClient::new(key, config.model, config.embedding_model)
            .with_zero_data_retention(config.zero_data_retention)
            .with_embedding_dimensions(dimensions)
            .with_embedding_dim(index_dim))
    }

    /// How `embedding_model` was validated for OpenRouter, or `None` when it
    /// is not the model that passed the probe.
    pub fn openrouter_embedding_dimensions(
        db: &Database,
        embedding_model: &str,
    ) -> Result<Option<EmbeddingDimensions>> {
        let validated = db.get_preference(OPENROUTER_EMBED_VALIDATED_PREF)?;
        let mode = db.get_preference(OPENROUTER_EMBED_DIMENSIONS_PREF)?;
        Ok(validated_embedding(
            embedding_model,
            validated.as_deref(),
            mode.as_deref(),
        ))
    }

    /// The OpenRouter embedding model that passed the probe and may be used
    /// without another one, if any.
    pub fn validated_openrouter_embedding_model(db: &Database) -> Result<Option<String>> {
        let Some(model) = db.get_preference(OPENROUTER_EMBED_VALIDATED_PREF)? else {
            return Ok(None);
        };
        Ok(Self::openrouter_embedding_dimensions(db, &model)?.map(|_| model))
    }

    /// The embedding model recorded for `provider`. Installs from before
    /// models were remembered have one for OpenRouter all the same: the model
    /// that passed the probe.
    fn stored_embedding_model(db: &Database, provider: &str) -> Result<Option<String>> {
        match db.get_preference(&remembered_embedding_pref(provider))? {
            None if provider == "openrouter" => db.get_preference(OPENROUTER_EMBED_VALIDATED_PREF),
            stored => Ok(stored),
        }
    }

    /// The models to offer for each provider when the user switches to it.
    /// The saved provider's are the ones in use (they can change outside
    /// `save_config`); an embedding model it cannot use does not count.
    pub fn remembered_models(db: &Database, config: &AiConfig) -> Result<Vec<(&'static str, ProviderModels)>> {
        let openrouter_model = Self::stored_embedding_model(db, "openrouter")?;
        let source = ai_server::load_server_settings(db)?.embedding_source;
        let usable = |provider: &str, model: &String| {
            embedding_model_usable(embedding_backend(provider, source), model, openrouter_model.as_deref())
        };
        PROVIDERS
            .into_iter()
            .map(|provider| {
                let stored = Self::stored_embedding_model(db, provider)?.filter(|m| usable(provider, m));
                let models = if provider == config.provider {
                    ProviderModels {
                        model: Some(config.model.clone()),
                        embedding_model: Some(config.embedding_model.clone())
                            .filter(|m| usable(provider, m))
                            .or(stored),
                    }
                } else {
                    ProviderModels {
                        model: db.get_preference(&remembered_model_pref(provider))?,
                        embedding_model: stored,
                    }
                };
                Ok((provider, models))
            })
            .collect()
    }

    /// Probe `client`'s embedding model against the email index and, when it
    /// fits, remember it (and how to ask it for vectors) so embedding requests
    /// are allowed for it. The probe is a paid call: what it cost is recorded.
    /// It is not refused for budget — it is one short fixed string, and the
    /// user asked for it from Settings.
    ///
    /// A model whose vectors have another size than the index was built for
    /// is not refused: the index is rebuilt at that size right here, which
    /// re-embeds the whole corpus (see [`Database::rebuild_vector_index`]).
    pub async fn validate_openrouter_embedding_model(
        db: &Database,
        client: &OpenRouterClient,
    ) -> Result<EmbeddingDimensions> {
        let probe = client.probe_embedding().await?;
        if probe.cost_usd > 0.0 {
            Self::record_provider_call(
                db,
                client.provider_type(),
                client.embedding_model_name(),
                "embed",
                probe.tokens,
                0,
                probe.cost_usd,
            )?;
        }
        db.set_preference(OPENROUTER_EMBED_VALIDATED_PREF, client.embedding_model_name())?;
        db.set_preference(OPENROUTER_EMBED_DIMENSIONS_PREF, probe.dimensions.as_pref())?;
        if probe.dim != client.embedding_index_dim() {
            db.rebuild_vector_index(probe.dim)?;
        }
        Ok(probe.dimensions)
    }

    /// Like [`load_provider`](Self::load_provider), but selects `model_override`
    /// (when `Some` and non-empty) instead of the configured `ai_model`
    /// preference. The chat turn passes its per-turn model here so an explicit
    /// CLI `--model` / REPL `/model` actually drives the runtime, rather than
    /// silently falling back to the stored preference. A `None` or blank
    /// override keeps the configured model. The provider (Ollama / OpenRouter /
    /// llama.cpp) is still chosen by the `ai_provider` preference.
    pub fn load_provider_with_model(db: &Database, model_override: Option<&str>) -> Result<Arc<dyn AIProvider>> {
        // The master AI switch is enforced here rather than in each
        // `#[tauri::command]`, because "each command remembers to check" is a
        // rule that was already broken: every AI command had the guard except
        // the three lens commands, which reached for `load_provider` directly.
        // With AI off and OpenRouter configured, running a Lens sent mail
        // content off the machine — exactly what the switch exists to prevent.
        //
        // This is the one seam every AI path funnels through, so the guard
        // cannot be forgotten by a future caller. Callers that legitimately run
        // with AI off already handle the error: `warmup_from_db` logs and
        // skips, which is the behaviour we want anyway (no model loaded into
        // RAM when AI is disabled). Configuring a provider from Settings is
        // unaffected — `test_ai_provider` builds its client directly.
        if !db.is_ai_enabled()? {
            return Err(AppError::AiDisabled);
        }

        let mut config = Self::get_config(db)?;
        if let Some(m) = model_override.map(str::trim).filter(|m| !m.is_empty()) {
            config.model = m.to_string();
        }
        let keep_alive_secs = load_keep_alive_secs(db);
        let ollama_keep_alive = format_ollama_keep_alive(keep_alive_secs);

        match config.provider.as_str() {
            "ollama" => Ok(Arc::new(
                OllamaClient::new_with_models(Some(&config.model), Some(&config.embedding_model))
                    .with_keep_alive(ollama_keep_alive),
            )),
            "openrouter" => Ok(Arc::new(Self::openrouter_client(db, config)?)),
            ai_server::PROVIDER_ID => Self::openai_compatible_provider(db, config),
            #[cfg(feature = "llamacpp")]
            "llamacpp" => {
                use crate::ai::llama_cpp::LlamaCppBackend;
                ensure_embedded_runtime_supported()?;
                let (chat_path, embed_path) = llamacpp_model_paths(db, &config.model, &config.embedding_model);
                let runtime =
                    get_or_create_llamacpp_runtime(chat_path, embed_path, keep_alive_secs, load_n_ctx_override(db));
                Ok(Arc::new(LlamaCppBackend::new(
                    runtime,
                    config.model,
                    config.embedding_model,
                )))
            }
            // Same silent-fallback trap as in `load_provider_with_model`.
            #[cfg(not(feature = "llamacpp"))]
            "llamacpp" => Err(AppError::AiError(EMBEDDED_AI_UNAVAILABLE.to_string())),
            _ => Ok(Arc::new(
                OllamaClient::new_with_models(Some(&config.model), Some(&config.embedding_model))
                    .with_keep_alive(ollama_keep_alive),
            )),
        }
    }

    /// Fire a tiny request to force the local model into RAM. Intended to be
    /// called once at app startup so the first chat turn doesn't pay the full
    /// cold-load cost. Never returns an error — failures are logged but don't
    /// block the caller.
    pub async fn warmup_from_db(db: &Database) {
        fn log(level: &str, message: &str) {
            crate::services::logger::log(level, "ai", message);
        }

        let provider = match Self::load_provider(db) {
            Ok(p) => p,
            Err(e) => {
                log("warn", &format!("AI warmup skipped: provider unavailable ({e})"));
                return;
            }
        };

        let model = provider.model_name().to_string();
        log("info", &format!("Warming up AI model ({})…", model));
        let started = std::time::Instant::now();
        match provider.warmup().await {
            Ok(()) => log(
                "success",
                &format!("AI model warmed up ({}) in {}ms", model, started.elapsed().as_millis()),
            ),
            Err(e) => log("warn", &format!("AI warmup failed ({}): {}", model, e)),
        }

        // Seed the chat prompt-prefix cache so the first real turn skips most
        // of its prefill (no-op for backends without a persistent prompt
        // cache). Best-effort account pick: the first enabled account — the
        // chat panel re-fires the prewarm with the actually-selected account
        // when it opens, which also covers multi-account setups.
        let account_id = db
            .list_accounts()
            .ok()
            .and_then(|accounts| accounts.into_iter().find(|a| a.enabled).map(|a| a.id));
        let Some(account_id) = account_id else {
            return;
        };
        let registry = crate::services::chat::tools::default_registry();
        match crate::services::chat::prewarm_chat(db, &registry, provider.as_ref(), &account_id).await {
            Ok(()) => log(
                "success",
                &format!(
                    "chat prefix prewarmed ({}) in {}ms total",
                    model,
                    started.elapsed().as_millis()
                ),
            ),
            Err(e) => log("warn", &format!("chat prefix prewarm failed ({}): {}", model, e)),
        }
    }

    pub fn get_config(db: &Database) -> Result<AiConfig> {
        // Default to the embedded llama.cpp runtime so fresh installs don't
        // require a separate Ollama process. The recommended chat / embedding
        // model IDs match `ai/model_catalog.rs` so the model manager can
        // resolve them from the curated catalog.
        let provider = db
            .get_preference("ai_provider")?
            .unwrap_or_else(|| "llamacpp".to_string());
        let model = db
            .get_preference("ai_model")?
            .unwrap_or_else(|| "qwen3.5-4b-q4_k_m".to_string());
        let embedding_model = db
            .get_preference("ai_embedding_model")?
            .unwrap_or_else(|| DEFAULT_LLAMACPP_EMBEDDING_MODEL.to_string());
        let api_key_id = db.get_preference("openrouter_api_key_id")?;
        let budget_str = db
            .get_preference("ai_monthly_budget")?
            .unwrap_or_else(|| "0.0".to_string());
        let budget = budget_str.parse::<f64>().unwrap_or_else(|e| {
            crate::services::logger::log(
                "debug",
                "ai",
                format!("malformed ai_monthly_budget pref ({budget_str:?}): {e}; defaulting to 0.0"),
            );
            0.0
        });
        let period_start_str = db.get_preference("ai_period_start")?.unwrap_or_else(|| "0".to_string());
        let period_start = period_start_str.parse::<i64>().unwrap_or_else(|e| {
            crate::services::logger::log(
                "debug",
                "ai",
                format!("malformed ai_period_start pref ({period_start_str:?}): {e}; defaulting to 0"),
            );
            0
        });
        let thinking_enabled = db
            .get_preference("ai_thinking_enabled")?
            .map(|v| v == "true")
            .unwrap_or(false);
        let zero_data_retention = db
            .get_preference(OPENROUTER_ZDR_PREF)?
            .map(|v| v == "true")
            .unwrap_or(false);

        Ok(AiConfig {
            provider,
            model,
            embedding_model,
            api_key_id,
            monthly_budget_usd: budget,
            period_start,
            thinking_enabled,
            zero_data_retention,
        })
    }

    pub fn save_config(
        db: &Database,
        provider: &str,
        model: &str,
        embedding_model: Option<&str>,
        monthly_budget_usd: f64,
        thinking_enabled: Option<bool>,
        zero_data_retention: Option<bool>,
    ) -> Result<()> {
        let current_embedding = db.get_preference("ai_embedding_model")?;
        let source = ai_server::load_server_settings(db)?.embedding_source;
        // Leaving a provider: remember the models it was using, which may
        // have changed outside this function (quick model selector, download
        // auto-select) since they were last saved.
        if let Some(previous) = db.get_preference("ai_provider")?.filter(|p| p != provider) {
            if let Some(previous_model) = db.get_preference("ai_model")? {
                db.set_preference(&remembered_model_pref(&previous), &previous_model)?;
            }
            let openrouter_model = Self::stored_embedding_model(db, "openrouter")?;
            if let Some(previous_embedding) = current_embedding.as_ref().filter(|m| {
                embedding_model_usable(embedding_backend(&previous, source), m, openrouter_model.as_deref())
            }) {
                db.set_preference(&remembered_embedding_pref(&previous), previous_embedding)?;
            }
        }

        let plan = plan_embedding_model(
            embedding_backend(provider, source),
            embedding_model,
            current_embedding.as_deref(),
            Self::stored_embedding_model(db, provider)?.as_deref(),
            Self::stored_embedding_model(db, "openrouter")?.as_deref(),
        );
        if let Some(unusable) = &plan.corrected_from {
            crate::services::logger::log(
                "warn",
                "ai",
                format!(
                    "Embedding model {unusable:?} cannot be used with {provider}; saved {:?} instead",
                    plan.model
                ),
            );
        }

        db.set_preference("ai_provider", provider)?;
        db.set_preference("ai_model", model)?;
        db.set_preference("ai_embedding_model", &plan.model)?;
        db.set_preference(&remembered_model_pref(provider), model)?;
        db.set_preference(&remembered_embedding_pref(provider), &plan.model)?;
        db.set_preference("ai_monthly_budget", &monthly_budget_usd.to_string())?;
        if let Some(thinking) = thinking_enabled {
            db.set_preference("ai_thinking_enabled", if thinking { "true" } else { "false" })?;
        }
        if let Some(zdr) = zero_data_retention {
            db.set_preference(OPENROUTER_ZDR_PREF, if zdr { "true" } else { "false" })?;
        }

        let now = chrono::Utc::now().timestamp();
        db.set_preference("ai_period_start", &now.to_string())?;

        Ok(())
    }

    /// Check everything Settings sent, without writing anything: the provider,
    /// the budget and, for the OpenAI-compatible server, its URL, disclosure,
    /// key change, embedding source and context size. A newly chosen server
    /// embedding model is probed once here and refused when it returns no
    /// vectors the email index can hold.
    pub async fn prepare_ai_settings(db: &Database, input: AiSettingsInput) -> Result<PreparedAiSettings> {
        if !PROVIDERS.contains(&input.provider.as_str()) {
            return Err(AppError::InvalidInput(format!(
                "Unknown AI provider \"{}\"",
                input.provider
            )));
        }
        if !input.monthly_budget_usd.is_finite() || input.monthly_budget_usd < 0.0 {
            return Err(AppError::InvalidInput(
                "The monthly budget must be a positive amount, or 0 for none.".to_string(),
            ));
        }
        if input.provider != ai_server::PROVIDER_ID {
            return Ok(PreparedAiSettings {
                input,
                server: None,
                server_embedding: None,
                index_rebuild_dim: None,
            });
        }

        let server_input = input
            .server
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("The server settings are missing.".to_string()))?;
        if input.model.trim().is_empty() {
            return Err(AppError::InvalidInput(
                "Choose a chat model for the server.".to_string(),
            ));
        }
        let previous = ai_server::load_server_settings(db)?;
        let plan = ai_server::plan_server_settings_with_previous(
            server_input,
            previous.disclosed_host.as_deref(),
            previous.base_url.as_deref(),
            in_app_embeddings_supported(),
        )?;

        let mut server_embedding = None;
        let mut index_rebuild_dim = None;
        let embedding_model = input.embedding_model.as_deref().unwrap_or_default().trim();
        if plan.embedding_source == EmbeddingSource::Server
            && !embedding_model.is_empty()
            && Self::server_embedding_dimensions(db, &plan.base_url, embedding_model)?.is_none()
        {
            let key = match &plan.key {
                ai_server::KeyChange::Set(key) => key.clone(),
                ai_server::KeyChange::Clear => String::new(),
                ai_server::KeyChange::Keep => ai_server::load_api_key(db)?,
            };
            let index_dim = crate::db::embeddings::email_index_dim(db)?;
            let client = OpenRouterClient::openai_compatible(
                &plan.base_url,
                key,
                input.model.clone(),
                embedding_model.to_string(),
            )
            .with_embedding_dim(index_dim);
            let probe = client.probe_embedding().await?;
            server_embedding = Some((server_embedding_key(&plan.base_url, embedding_model), probe.dimensions));
            // The model's vectors have another size than the index was built
            // for: usable, but the index has to be rebuilt at that size —
            // which re-embeds everything — before it is stored.
            index_rebuild_dim = (probe.dim != index_dim).then_some(probe.dim);
        }

        Ok(PreparedAiSettings {
            input,
            server: Some(plan),
            server_embedding,
            index_rebuild_dim,
        })
    }

    /// Write a config [`Self::prepare_ai_settings`] checked. Secrets go first:
    /// a keychain write is the step that can still fail (a refused macOS
    /// prompt), and it fails before any preference has changed.
    pub fn apply_ai_settings(db: &Database, prepared: PreparedAiSettings) -> Result<()> {
        let PreparedAiSettings {
            input,
            server,
            server_embedding,
            index_rebuild_dim,
        } = prepared;
        let openrouter_key = input.api_key.as_deref().map(str::trim).filter(|k| !k.is_empty());
        if let (Some(key), "openrouter") = (openrouter_key, input.provider.as_str()) {
            Self::store_openrouter_api_key(db, key)?;
        }
        if let Some(plan) = &server {
            ai_server::apply_key_change(db, &plan.key, Self::use_dev_ai_keys())?;
            ai_server::store_server_settings(db, plan)?;
        }
        if let Some((validated, dimensions)) = &server_embedding {
            db.set_preference(ai_server::EMBED_VALIDATED_PREF, validated)?;
            db.set_preference(ai_server::EMBED_DIMENSIONS_PREF, dimensions.as_pref())?;
        }
        Self::save_config(
            db,
            &input.provider,
            &input.model,
            input.embedding_model.as_deref(),
            input.monthly_budget_usd,
            input.thinking_enabled,
            input.zero_data_retention,
        )?;
        // Last, and only once the config it belongs to is saved: rebuild the
        // vector indexes at the dimension the new embedding model returns.
        // Every stored vector was made for the old size; the embed loops
        // re-embed the whole corpus with the new model.
        if let Some(dim) = index_rebuild_dim {
            db.rebuild_vector_index(dim)?;
        }
        Ok(())
    }

    /// How the server embedding model `model` at `base_url` was validated, or
    /// `None` when it has not passed the probe there.
    fn server_embedding_dimensions(db: &Database, base_url: &str, model: &str) -> Result<Option<EmbeddingDimensions>> {
        if model.is_empty() {
            return Ok(None);
        }
        let validated = db.get_preference(ai_server::EMBED_VALIDATED_PREF)?;
        let mode = db.get_preference(ai_server::EMBED_DIMENSIONS_PREF)?;
        Ok(validated_embedding(
            &server_embedding_key(base_url, model),
            validated.as_deref(),
            mode.as_deref(),
        ))
    }

    /// The provider for the OpenAI-compatible server: chat on the server, and
    /// the email index on the server, the in-app model or OpenRouter.
    fn openai_compatible_provider(db: &Database, config: AiConfig) -> Result<Arc<dyn AIProvider>> {
        let server = ai_server::load_server_settings(db)?;
        let base_url = server.base_url.as_deref().ok_or_else(|| {
            AppError::AiError("No server URL is set — enter one in Settings → AI → OpenAI-compatible".to_string())
        })?;
        // Checked again here: the preference is only as safe as its last write.
        let base_url = normalize_ai_base_url(base_url)?;
        let key = ai_server::load_api_key(db)?;
        let context_window = (server.context_window > 0).then_some(server.context_window);
        let on_server = server.embedding_source == EmbeddingSource::Server;
        let server_embedding_model = if on_server {
            config.embedding_model.clone()
        } else {
            String::new()
        };
        let dimensions = Self::server_embedding_dimensions(db, &base_url, &server_embedding_model)?;
        let index_dim = crate::db::embeddings::email_index_dim(db)?;
        let chat = OpenRouterClient::openai_compatible(&base_url, key, config.model.clone(), server_embedding_model)
            .with_context_window(context_window)
            .with_embedding_dimensions(dimensions)
            .with_embedding_dim(index_dim)
            .with_embedding_batch_size(server.embedding_batch_size as usize);
        let embeddings: Arc<dyn AIProvider> = match server.embedding_source {
            EmbeddingSource::Server => return Ok(Arc::new(chat)),
            EmbeddingSource::OpenRouter => Arc::new(Self::openrouter_client(db, config)?),
            EmbeddingSource::InApp => Self::in_app_embedder(db, &config.embedding_model)?,
        };
        Ok(Arc::new(crate::ai::provider::SplitProvider::new(
            Arc::new(chat),
            embeddings,
        )))
    }

    /// The backend the email index is sent to with the saved config: the
    /// provider itself, or the OpenAI-compatible server's embedding source.
    pub fn embedding_provider(db: &Database) -> Result<String> {
        let provider = Self::get_config(db)?.provider;
        let source = ai_server::load_server_settings(db)?.embedding_source;
        Ok(embedding_backend(&provider, source).to_string())
    }

    /// A client for a server typed in Settings and maybe not saved yet, for
    /// listing its models or testing it. `api_key` is the key typed with it;
    /// without one the stored key is used, but only for the saved server's
    /// origin (scheme, host and port), so it is never sent to another server.
    pub fn server_client_for(
        db: &Database,
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
    ) -> Result<OpenRouterClient> {
        let base_url = normalize_ai_base_url(base_url)?;
        let key = match api_key.map(str::trim).filter(|k| !k.is_empty()) {
            Some(key) => key.to_string(),
            None => {
                let origin = |url: &str| url::Url::parse(url).ok().map(|u| u.origin());
                let saved = ai_server::load_server_settings(db)?.base_url;
                if saved
                    .as_deref()
                    .and_then(origin)
                    .is_some_and(|o| Some(o) == origin(&base_url))
                {
                    ai_server::load_api_key(db)?
                } else {
                    String::new()
                }
            }
        };
        Ok(OpenRouterClient::openai_compatible(
            &base_url,
            key,
            model.to_string(),
            String::new(),
        ))
    }

    /// The context window chat would use with the server typed in Settings,
    /// and the window the server says it has loaded.
    pub async fn server_context(
        db: &Database,
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
        configured: u32,
    ) -> Result<ai_server::ContextReport> {
        let client = Self::server_client_for(db, base_url, api_key, model)?;
        Ok(ai_server::plan_context_report(
            configured,
            client.served_context_window().await,
        ))
    }

    /// The models a server lists at `GET {base_url}/models`.
    pub async fn list_server_models(db: &Database, base_url: &str, api_key: Option<&str>) -> Result<Vec<ModelInfo>> {
        Self::server_client_for(db, base_url, api_key, "")?.list_models().await
    }

    /// The in-app runtime with only `embedding_model` loaded, for a provider
    /// that chats elsewhere.
    #[cfg(feature = "llamacpp")]
    fn in_app_embedder(db: &Database, embedding_model: &str) -> Result<Arc<dyn AIProvider>> {
        use crate::ai::llama_cpp::LlamaCppBackend;
        ensure_embedded_runtime_supported()?;
        let (_, embed_path) = llamacpp_model_paths(db, "", embedding_model);
        let runtime =
            get_or_create_llamacpp_runtime(None, embed_path, load_keep_alive_secs(db), load_n_ctx_override(db));
        Ok(Arc::new(LlamaCppBackend::new(
            runtime,
            String::new(),
            embedding_model.to_string(),
        )))
    }

    #[cfg(not(feature = "llamacpp"))]
    fn in_app_embedder(_db: &Database, _embedding_model: &str) -> Result<Arc<dyn AIProvider>> {
        Err(AppError::AiError(IN_APP_EMBEDDINGS_UNAVAILABLE.to_string()))
    }

    /// Refuse a new call once the period's spend has reached the budget.
    ///
    /// Checked before the call, on what was actually spent: a provider only
    /// reports a call's cost after it has been charged, so the call that
    /// crosses the budget is recorded and its output kept, and the next one is
    /// refused here.
    ///
    /// Only OpenRouter charges, so only calls bound for it are refused: a
    /// user who reached the budget there and moved to a local or self-hosted
    /// backend must still be able to use it.
    fn ensure_budget_remaining(&self, destination: ProviderType) -> Result<()> {
        Self::ensure_budget(&self.db, destination)
    }

    /// [`Self::ensure_budget_remaining`] without a service.
    fn ensure_budget(db: &Database, destination: ProviderType) -> Result<()> {
        if destination != ProviderType::OpenRouter {
            return Ok(());
        }
        let config = Self::get_config(db)?;
        if config.monthly_budget_usd <= 0.0 {
            return Ok(());
        }

        let spent = Self::get_usage_since(db, config.period_start)?;
        if spent.total_cost_usd >= config.monthly_budget_usd {
            Err(AppError::BudgetExceeded(format!(
                "AI budget exceeded: ${:.4} spent of ${:.2} budget",
                spent.total_cost_usd, config.monthly_budget_usd
            )))
        } else {
            Ok(())
        }
    }

    /// Spend since `period_start`. Takes `&Database` rather than `&self`
    /// because reading a counter must never require an AI provider — see
    /// [`AiService::usage_summary`].
    pub fn get_usage_since(db: &Database, period_start: i64) -> Result<AiUsageSummary> {
        // Resolve the budget *before* opening a connection. `get_config` takes
        // one of its own, and `Database::reader()` falls back to the write
        // connection when no reader pool exists — which is the case for the
        // in-memory test database. Reading the config while holding a
        // connection therefore deadlocks on the same mutex. It never fired
        // because nothing tested this function.
        let budget_usd = Self::get_config(db)?.monthly_budget_usd;
        // A pure SELECT: reads go through the reader pool, never the write
        // connection (see `src-tauri/CLAUDE.md`, "Database Access Patterns").
        let conn = db.reader();
        let mut stmt = conn.prepare(
            "SELECT COALESCE(SUM(cost_usd), 0.0), COALESCE(SUM(prompt_tokens), 0), COALESCE(SUM(completion_tokens), 0), COUNT(*)
             FROM ai_usage WHERE timestamp >= ?1"
        )?;
        let mut row = stmt.query(rusqlite::params![period_start])?;
        if let Some(row) = row.next()? {
            Ok(AiUsageSummary {
                total_cost_usd: row.get(0)?,
                total_prompt_tokens: row.get(1)?,
                total_completion_tokens: row.get(2)?,
                total_calls: row.get(3)?,
                period_start,
                budget_usd,
            })
        } else {
            Ok(AiUsageSummary {
                total_cost_usd: 0.0,
                total_prompt_tokens: 0,
                total_completion_tokens: 0,
                total_calls: 0,
                period_start,
                budget_usd,
            })
        }
    }

    /// Spend in the current accounting period.
    ///
    /// Associated function, not a method: the `get_ai_usage` command used to
    /// build an `AiService` to reach this, which constructs a provider. That
    /// made reading your own spend fail once the master AI switch grew a guard
    /// — precisely when a user who had hit their budget would go looking — and
    /// on a llama.cpp setup it loaded a multi-GB model into RAM to read a
    /// counter.
    pub fn usage_summary(db: &Database) -> Result<AiUsageSummary> {
        let config = Self::get_config(db)?;
        Self::get_usage_since(db, config.period_start)
    }

    /// Start a fresh accounting period. Same reasoning as [`Self::usage_summary`].
    pub fn reset_usage_period(db: &Database) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        db.set_preference("ai_period_start", &now.to_string())?;
        Ok(())
    }

    fn record_usage(&self, result: &CompletionResult, operation: &str) -> Result<()> {
        self.record_call(
            self.provider.provider_type(),
            &result.model,
            operation,
            result.prompt_tokens,
            result.completion_tokens,
            result.cost_usd,
        )
    }

    fn record_call(
        &self,
        charged_by: ProviderType,
        model: &str,
        operation: &str,
        prompt_tokens: u32,
        completion_tokens: u32,
        cost_usd: f64,
    ) -> Result<()> {
        Self::record_provider_call(
            &self.db,
            charged_by,
            model,
            operation,
            prompt_tokens,
            completion_tokens,
            cost_usd,
        )
    }

    /// [`Self::record_call`] without a service. `charged_by` is the backend
    /// the call went to (for a split provider, the embedding one on `embed`).
    fn record_provider_call(
        db: &Database,
        charged_by: ProviderType,
        model: &str,
        operation: &str,
        prompt_tokens: u32,
        completion_tokens: u32,
        cost_usd: f64,
    ) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let conn = db.connection();
        conn.execute(
            "INSERT INTO ai_usage (provider, model, operation, prompt_tokens, completion_tokens, cost_usd, timestamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                charged_by.to_string(),
                model,
                operation,
                prompt_tokens,
                completion_tokens,
                cost_usd,
                now,
            ],
        )?;

        crate::services::events::emit(
            "ai_log",
            &AiLogEvent {
                provider: charged_by.to_string(),
                model: model.to_string(),
                operation: operation.to_string(),
                prompt_tokens,
                completion_tokens,
                cost_usd,
                status: "ok".to_string(),
                timestamp: now,
            },
        );

        Ok(())
    }

    /// Record a chat call the provider charged for. A backend that reports no
    /// cost (the local ones) adds no row.
    fn record_stream_usage(
        db: &Database,
        provider: &dyn AIProvider,
        operation: &str,
        prompt_tokens: Option<u32>,
        completion_tokens: Option<u32>,
        cost_usd: Option<f64>,
    ) -> Result<()> {
        let Some(cost_usd) = cost_usd else {
            return Ok(());
        };
        Self::record_provider_call(
            db,
            provider.provider_type(),
            provider.model_name(),
            operation,
            prompt_tokens.unwrap_or(0),
            completion_tokens.unwrap_or(0),
            cost_usd,
        )
    }

    /// Record a completion the provider charged for. A local backend charges
    /// nothing and adds no row: these calls run once per classified email, and
    /// a row per call would flood the usage table without informing the budget.
    fn record_charged_completion(
        db: &Database,
        provider: &dyn AIProvider,
        result: &CompletionResult,
        operation: &str,
    ) -> Result<()> {
        if result.cost_usd <= 0.0 {
            return Ok(());
        }
        Self::record_provider_call(
            db,
            provider.provider_type(),
            &result.model,
            operation,
            result.prompt_tokens,
            result.completion_tokens,
            result.cost_usd,
        )
    }

    /// Record an embedding the provider charged for. Only charged embeddings
    /// get a usage row: a local provider embeds every chunk of every email for
    /// free, and a row (plus a log event) per chunk would flood the usage table
    /// without informing the budget.
    fn record_charged_embedding(db: &Database, provider: &dyn AIProvider, tokens: u32, cost_usd: f64) -> Result<()> {
        if cost_usd <= 0.0 {
            return Ok(());
        }
        Self::record_provider_call(
            db,
            provider.embedding_provider_type(),
            provider.embedding_model_name(),
            "embed",
            tokens,
            0,
            cost_usd,
        )
    }

    /// [`AIProvider::chat_stream_with_tools`] under the budget, for callers
    /// that hold a provider rather than an `AiService` (the chat turn):
    /// refused before the call once the period's spend has reached the
    /// budget, and recorded after it when the provider reports a cost.
    pub async fn chat_stream_with_tools(
        db: &Database,
        provider: &dyn AIProvider,
        messages: Vec<AiMessage>,
        tools: Vec<serde_json::Value>,
        on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ToolStreamResult> {
        Self::ensure_budget(db, provider.provider_type())?;
        let result = provider.chat_stream_with_tools(messages, tools, on_token).await?;
        Self::record_stream_usage(
            db,
            provider,
            "chat",
            result.prompt_eval_count,
            result.eval_count,
            result.cost_usd,
        )?;
        Ok(result)
    }

    /// [`AIProvider::chat_with_tools`] under the budget, recorded as
    /// `operation`; see [`Self::chat_stream_with_tools`].
    pub async fn chat_with_tools(
        db: &Database,
        provider: &dyn AIProvider,
        messages: &[AiMessage],
        tools: &[serde_json::Value],
        operation: &str,
    ) -> Result<AiMessage> {
        Self::ensure_budget(db, provider.provider_type())?;
        let result = provider.chat_with_tools_metered(messages, tools).await?;
        Self::record_stream_usage(
            db,
            provider,
            operation,
            result.prompt_eval_count,
            result.eval_count,
            result.cost_usd,
        )?;
        Ok(result.message)
    }

    /// [`AIProvider::chat_stream`] under the budget; see
    /// [`Self::chat_stream_with_tools`].
    pub async fn chat_stream(
        db: &Database,
        provider: &dyn AIProvider,
        messages: Vec<AiMessage>,
        on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ChatStreamResult> {
        Self::ensure_budget(db, provider.provider_type())?;
        let result = provider.chat_stream(messages, on_token).await?;
        Self::record_stream_usage(
            db,
            provider,
            "chat",
            result.prompt_eval_count,
            result.eval_count,
            result.cost_usd,
        )?;
        Ok(result)
    }

    /// [`AIProvider::complete`] under the budget, recorded as `operation`, for
    /// callers that hold a provider rather than an `AiService`; see
    /// [`Self::chat_stream_with_tools`]. The options reach the provider as they
    /// are.
    pub async fn complete_metered(
        db: &Database,
        provider: &dyn AIProvider,
        prompt: &str,
        options: CompletionOptions,
        operation: &str,
    ) -> Result<CompletionResult> {
        Self::ensure_budget(db, provider.provider_type())?;
        let result = provider.complete(prompt, options).await?;
        Self::record_charged_completion(db, provider, &result, operation)?;
        Ok(result)
    }

    /// [`AIProvider::complete_with_prefix`] under the budget; see
    /// [`Self::complete_metered`].
    pub async fn complete_with_prefix_metered(
        db: &Database,
        provider: &dyn AIProvider,
        prefix: &str,
        suffix: &str,
        options: CompletionOptions,
        operation: &str,
    ) -> Result<CompletionResult> {
        Self::ensure_budget(db, provider.provider_type())?;
        let result = provider.complete_with_prefix(prefix, suffix, options).await?;
        Self::record_charged_completion(db, provider, &result, operation)?;
        Ok(result)
    }

    /// The connection test Settings runs on `provider`. A paid call, so what
    /// it cost is recorded, but not refused for budget: like the probe of an
    /// embedding model it is one short fixed string the user asked for.
    pub async fn test_connection(db: &Database, provider: &dyn AIProvider) -> Result<CompletionResult> {
        let result = provider.complete("Reply with exactly: OK", Default::default()).await?;
        Self::record_charged_completion(db, provider, &result, "test_connection")?;
        Ok(result)
    }

    /// [`AIProvider::embed`] under the budget; see [`Self::complete_metered`].
    pub async fn embed_metered(db: &Database, provider: &dyn AIProvider, text: &str) -> Result<EmbeddingResult> {
        Self::ensure_budget(db, provider.embedding_provider_type())?;
        let result = provider.embed(text).await?;
        Self::record_charged_embedding(db, provider, result.tokens, result.cost_usd)?;
        Ok(result)
    }

    /// [`AIProvider::embed_batch`] under the budget, recorded as one call; see
    /// [`Self::complete_metered`].
    pub async fn embed_batch_metered(
        db: &Database,
        provider: &dyn AIProvider,
        texts: &[String],
    ) -> Result<Vec<EmbeddingResult>> {
        Self::ensure_budget(db, provider.embedding_provider_type())?;
        let results = provider.embed_batch(texts).await?;
        Self::record_charged_embedding(
            db,
            provider,
            results.iter().map(|r| r.tokens).sum(),
            results.iter().map(|r| r.cost_usd).sum(),
        )?;
        Ok(results)
    }

    pub async fn complete(&self, prompt: &str, operation: &str, options: Option<CompletionOptions>) -> Result<String> {
        self.complete_with_prefix("", prompt, operation, options).await
    }

    /// [`complete`](Self::complete) for a prompt whose `prefix` is identical
    /// on every call (a fixed instruction block) and whose `suffix` is the
    /// per-call part. Backends with a persistent KV cache keep the prefix
    /// decoded between calls; the others see `prefix + suffix`.
    pub async fn complete_with_prefix(
        &self,
        prefix: &str,
        suffix: &str,
        operation: &str,
        options: Option<CompletionOptions>,
    ) -> Result<String> {
        Ok(self
            .complete_with_prefix_result(prefix, suffix, operation, options)
            .await?
            .text)
    }

    /// [`complete_with_prefix`](Self::complete_with_prefix), returning the
    /// whole result: a caller that must not use a reply cut off by
    /// `max_tokens` reads `truncated`.
    pub async fn complete_with_prefix_result(
        &self,
        prefix: &str,
        suffix: &str,
        operation: &str,
        options: Option<CompletionOptions>,
    ) -> Result<CompletionResult> {
        let mut opts = options.unwrap_or_default();
        // Apply thinking preference from config if not explicitly set
        if opts.think.is_none() {
            let config = Self::get_config(&self.db)?;
            if !config.thinking_enabled {
                opts.think = Some(false);
            }
        }
        self.ensure_budget_remaining(self.provider.provider_type())?;
        let t = std::time::Instant::now();
        let result = if prefix.is_empty() {
            self.provider.complete(suffix, opts).await?
        } else {
            self.provider.complete_with_prefix(prefix, suffix, opts).await?
        };
        let latency_ms = t.elapsed().as_millis() as u64;
        self.record_usage(&result, operation)?;
        let input = format!("{prefix}{suffix}");
        crate::ai::tracing::driver().record_generation(crate::ai::tracing::GenerationParams {
            trace_name: operation,
            name: operation,
            model: &result.model,
            input: &input,
            output: &result.text,
            prompt_tokens: result.prompt_tokens,
            completion_tokens: result.completion_tokens,
            latency_ms,
            error: None,
        });
        Ok(result)
    }

    pub async fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let result = Self::embed_metered(&self.db, self.provider.as_ref(), text).await?;
        Ok(result.embedding)
    }

    /// One vector per text of `texts`, in order. A provider that sends one
    /// text per request gets one [`Self::embed`] call per text; one that sends
    /// several gets them all in one metered [`AIProvider::embed_batch`] call.
    pub async fn embed_texts(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if self.provider.embedding_batch_size() <= 1 {
            let mut vectors = Vec::with_capacity(texts.len());
            for text in texts {
                vectors.push(self.embed(text).await?);
            }
            return Ok(vectors);
        }
        let results = Self::embed_batch_metered(&self.db, self.provider.as_ref(), texts).await?;
        if results.len() != texts.len() {
            return Err(AppError::AiError(format!(
                "The embedding model returned {} vectors for {} texts",
                results.len(),
                texts.len()
            )));
        }
        Ok(results.into_iter().map(|r| r.embedding).collect())
    }

    pub async fn is_available(&self) -> bool {
        self.provider.is_available().await
    }

    pub async fn is_embedding_available(&self) -> bool {
        self.provider.is_embedding_available().await
    }

    pub async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        self.provider.list_models().await
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Normalize a user- or env-supplied AI base URL, then validate it.
///
/// Trims surrounding whitespace and trailing slashes (endpoints are built as
/// `{base}/...`, so a trailing slash would double it) and refuses an empty value
/// before applying [`validate_ai_base_url`]. Callers store and use the returned
/// string, never the raw input.
pub fn normalize_ai_base_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/').trim();
    if trimmed.is_empty() {
        return Err(AppError::AiError("AI base URL is empty.".to_string()));
    }
    validate_ai_base_url(trimmed)?;
    Ok(trimmed.to_string())
}

/// Whether `host` is this machine: `localhost`, `127.0.0.0/8` or `::1`.
fn is_loopback_host(host: &url::Host<&str>) -> bool {
    match host {
        url::Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    }
}

/// The host of a validated AI base URL, and whether it is this machine.
/// `None` when the URL has no host.
pub fn ai_base_url_host(url: &str) -> Option<(String, bool)> {
    let parsed = url::Url::parse(url).ok()?;
    let host = parsed.host()?;
    Some((host.to_string(), is_loopback_host(&host)))
}

/// Reject AI provider base URLs that would send email content somewhere unsafe.
///
/// Only `http://` and `https://` URLs with a host are accepted: anything else
/// (`file:`, `javascript:`, `data:`, `gopher:`, custom schemes …) would either
/// point the AI HTTP client at the local filesystem or open up SSRF-style pivots
/// through another protocol handler. Plain `http://` is further limited to
/// loopback hosts (`localhost`, `127.0.0.0/8`, `::1`), where the traffic never
/// leaves the machine; any other host must use `https://` so prompts built from
/// email never cross a network in cleartext (DASA 1.1.1). URLs carrying
/// credentials (`user:pass@host`) are refused, and the error never echoes them:
/// a key belongs in the keychain, not in a URL that ends up in preferences and
/// logs (DASA 1.10.2).
pub fn validate_ai_base_url(raw: &str) -> Result<()> {
    let parsed = url::Url::parse(raw).map_err(|e| {
        AppError::AiError(format!(
            "Invalid AI base URL: {e}. Expected an http(s) URL such as http://localhost:8080."
        ))
    })?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::AiError(
            "AI base URL must not contain a user name or password. Enter the API key in its own field.".to_string(),
        ));
    }

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(AppError::AiError(format!(
                "AI base URL '{raw}' uses unsupported scheme '{other}'. Only http and https are allowed."
            )));
        }
    }

    let Some(host) = parsed.host() else {
        return Err(AppError::AiError(format!("AI base URL '{raw}' has no host component.")));
    };

    if parsed.scheme() == "http" && !is_loopback_host(&host) {
        return Err(AppError::AiError(format!(
            "AI base URL '{raw}' would send email content unencrypted to another machine. \
             Use https:// for a remote server, or http:// only with localhost, 127.0.0.1 or ::1. \
             To reach a server on another machine without https, forward it to this one with an \
             SSH tunnel (ssh -L 8080:localhost:8080 <host>) or Tailscale, then use http://localhost."
        )));
    }

    Ok(())
}

/// Compute `(chat_model_path, embed_model_path)` for the llamacpp backend.
///
/// Reads the `app_data_dir` preference that is written at startup so that
/// `load_provider` / `build_provider` — which only have `&Database` — can
/// resolve the on-disk GGUF paths without an `AppState` reference.
#[cfg(feature = "llamacpp")]
fn llamacpp_model_paths(
    db: &Database,
    chat_model_id: &str,
    embed_model_id: &str,
) -> (Option<std::path::PathBuf>, Option<std::path::PathBuf>) {
    use crate::ai::{model_catalog::ModelKind, model_manager};

    let Some(app_data_dir) = db
        .get_preference("app_data_dir")
        .ok()
        .flatten()
        .map(std::path::PathBuf::from)
    else {
        return (None, None);
    };

    let chat_path = if !chat_model_id.is_empty() {
        Some(model_manager::model_path(&app_data_dir, ModelKind::Chat, chat_model_id))
    } else {
        None
    };
    let embed_path = if !embed_model_id.is_empty() {
        Some(model_manager::model_path(
            &app_data_dir,
            ModelKind::Embedding,
            embed_model_id,
        ))
    } else {
        None
    };

    (chat_path, embed_path)
}

#[cfg(test)]
mod provider_tests {
    use super::*;
    use crate::db::Database;

    #[test]
    fn llamacpp_runtime_cache_reuses_active_chat_runtime_for_embed_only_requests() {
        let chat_35b = std::path::Path::new("/models/chat/qwen3.6-35b.gguf");
        let chat_4b = std::path::Path::new("/models/chat/qwen3.5-4b.gguf");
        let nomic = std::path::Path::new("/models/embed/nomic.gguf");
        let other_embed = std::path::Path::new("/models/embed/bge.gguf");

        // Embed-only request reuses an active chat+embed runtime with the same embed model.
        assert!(llamacpp_runtime_matches(Some(chat_35b), Some(nomic), None, Some(nomic),));
        // Embed-only request misses if the embedding model changed.
        assert!(!llamacpp_runtime_matches(
            Some(chat_35b),
            Some(nomic),
            None,
            Some(other_embed),
        ));
        // Chat+embed request hits when both paths match.
        assert!(llamacpp_runtime_matches(
            Some(chat_35b),
            Some(nomic),
            Some(chat_35b),
            Some(nomic),
        ));
        // Chat+embed request misses when the chat model changed or was absent.
        assert!(!llamacpp_runtime_matches(
            Some(chat_35b),
            Some(nomic),
            Some(chat_4b),
            Some(nomic),
        ));
        assert!(!llamacpp_runtime_matches(
            None,
            Some(nomic),
            Some(chat_35b),
            Some(nomic),
        ));
    }

    #[test]
    fn load_embedding_provider_respects_ai_disabled_master_switch() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("ai_enabled", "false").expect("disable ai");
        assert!(matches!(
            AiService::load_embedding_provider(&db),
            Err(AppError::AiDisabled)
        ));
    }

    #[test]
    fn a_pinned_window_wins_over_the_stored_preference_and_leaves_it_alone() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("chat.n_ctx", "32768").expect("pref");
        assert_eq!(load_n_ctx_override(&db), 32_768);

        let before = pin_run_n_ctx(8192);
        let pinned = load_n_ctx_override(&db);
        pin_run_n_ctx(before);

        assert_eq!(pinned, 8192);
        assert_eq!(load_n_ctx_override(&db), 32_768, "unpinned: the preference again");
        assert_eq!(db.get_preference("chat.n_ctx").expect("pref").as_deref(), Some("32768"));
    }

    /// Serializes tests that mutate the process-global `OPENROUTER_API_KEY` so
    /// they don't stomp on each other under `cargo test`'s parallel runner.
    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        use std::sync::{Mutex, OnceLock};
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// RAII guard that removes `OPENROUTER_API_KEY` for the test body and
    /// restores the prior value on drop. The Makefile exports the developer's
    /// `.env.local` key into every recipe environment, so without this the
    /// "missing key" assertion would never fire under `make check`.
    struct ClearedOpenRouterKey(Option<String>);

    impl ClearedOpenRouterKey {
        fn new() -> Self {
            let prev = std::env::var("OPENROUTER_API_KEY").ok();
            std::env::remove_var("OPENROUTER_API_KEY");
            Self(prev)
        }
    }

    impl Drop for ClearedOpenRouterKey {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("OPENROUTER_API_KEY", value),
                None => std::env::remove_var("OPENROUTER_API_KEY"),
            }
        }
    }

    /// Zero data retention is opt-in: off until the user saves it on, and a
    /// save that doesn't mention it leaves the stored choice alone.
    #[test]
    fn zero_data_retention_defaults_off_and_round_trips() {
        let db = Database::new_for_testing().expect("test db");
        assert!(!AiService::get_config(&db).unwrap().zero_data_retention);

        AiService::save_config(&db, "openrouter", "m", None, 0.0, None, Some(true)).unwrap();
        assert!(AiService::get_config(&db).unwrap().zero_data_retention);

        AiService::save_config(&db, "openrouter", "m", None, 0.0, None, None).unwrap();
        assert!(AiService::get_config(&db).unwrap().zero_data_retention);

        AiService::save_config(&db, "openrouter", "m", None, 0.0, None, Some(false)).unwrap();
        assert!(!AiService::get_config(&db).unwrap().zero_data_retention);
    }

    /// When the user has configured OpenRouter as the AI provider but not yet
    /// entered an API key, `load_provider` must return an error rather than
    /// constructing a provider with an empty key. This is the production failure
    /// mode that surfaces as "Lens run failed to start: …" in the output panel.
    #[test]
    fn load_provider_openrouter_without_key_returns_error() {
        let _g = env_lock();
        let _no_env_key = ClearedOpenRouterKey::new();
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("ai_provider", "openrouter").unwrap();
        // No key stored — load_provider must fail with a descriptive message.
        let result = AiService::load_provider(&db);
        assert!(result.is_err(), "openrouter without key must fail");
        let msg = result.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(
            msg.to_lowercase().contains("api key") || msg.to_lowercase().contains("not configured"),
            "error must describe the missing key; got: {msg}"
        );
    }

    /// The master AI switch is the privacy control: with it off, no mail
    /// content may reach a model — least of all a remote one. The guard used to
    /// live in each `#[tauri::command]`, and every AI command had it except the
    /// three lens commands, which called `load_provider` directly. Turning AI
    /// off and running a Lens with OpenRouter configured sent mail content off
    /// the machine.
    ///
    /// The guard belongs here, at the single seam every AI path funnels
    /// through, so a future caller cannot reintroduce the hole by forgetting a
    /// line in a command.
    #[test]
    fn load_provider_refuses_when_the_master_ai_switch_is_off() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("ai_provider", "ollama").unwrap();
        db.set_preference("ai_enabled", "false").unwrap();

        match AiService::load_provider(&db) {
            Err(AppError::AiDisabled) => {}
            Err(other) => panic!("expected AiDisabled, got: {other}"),
            Ok(provider) => panic!("built a {} provider with AI disabled", provider.model_name()),
        }
    }

    /// Same seam, the per-turn-model entry point — the one the CLI `--model`
    /// and REPL `/model` paths use.
    #[test]
    fn load_provider_with_model_refuses_when_the_master_ai_switch_is_off() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("ai_provider", "ollama").unwrap();
        db.set_preference("ai_enabled", "false").unwrap();

        assert!(
            matches!(
                AiService::load_provider_with_model(&db, Some("qwen3.5-4b-q8_0")),
                Err(AppError::AiDisabled)
            ),
            "an explicit model override must not bypass the master switch"
        );
    }

    /// Reading what you have spent, and resetting the accounting period, are
    /// pure DB reads — but both commands routed through `AiService::new`, which
    /// builds a provider. That made them fail once the master switch grew a
    /// guard, and on a llama.cpp setup it would load a multi-GB model into RAM
    /// to read a counter. A user who hits their budget and turns AI off could
    /// then neither see their spend nor reset the period.
    #[test]
    fn usage_can_be_read_and_reset_without_a_provider() {
        let db = std::sync::Arc::new(Database::new_for_testing().expect("test db"));
        db.set_preference("ai_provider", "ollama").unwrap();
        db.set_preference("ai_enabled", "false").unwrap();

        // The old route: building a service just to reach the counter.
        assert!(
            matches!(AiService::new(db.clone()), Err(AppError::AiDisabled)),
            "the provider-building route is exactly what must not gate usage"
        );

        // The route the commands take now touches only the database.
        let usage = AiService::usage_summary(&db).expect("usage must be readable with AI off");
        assert_eq!(usage.total_calls, 0);
        AiService::reset_usage_period(&db).expect("the period must be resettable with AI off");
    }

    /// The switch defaults to on, and an explicit "true" keeps it on — the
    /// guard must not break every existing install.
    #[test]
    fn load_provider_works_when_ai_is_enabled_or_unset() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("ai_provider", "ollama").unwrap();

        // Unset: defaults to enabled.
        assert!(AiService::load_provider(&db).is_ok(), "unset must default to enabled");

        db.set_preference("ai_enabled", "true").unwrap();
        assert!(AiService::load_provider(&db).is_ok(), "explicit true must stay enabled");
    }

    /// Fresh installs must default to a tool-capable chat model that exists in
    /// the catalog. Gemma 4 was the old default but lacks reliable tool-calling
    /// and was retired, so the default moved to Qwen 3.5 4B.
    #[test]
    fn default_chat_model_is_qwen_3_5_4b_and_tool_capable() {
        let db = Database::new_for_testing().expect("test db");
        let cfg = AiService::get_config(&db).expect("get_config");
        assert_eq!(cfg.model, "qwen3.5-4b-q4_k_m");
        let entry = crate::ai::model_catalog::find(&cfg.model).expect("default chat model must be in catalog");
        assert_eq!(entry.kind, crate::ai::model_catalog::ModelKind::Chat);
        assert!(entry.supports_tools, "default chat model must support tools");
    }

    /// An explicit per-turn model overrides the stored `ai_model` preference, so
    /// a chat turn started with CLI `--model` / REPL `/model` actually runs the
    /// requested model instead of silently falling back to the preference.
    #[test]
    fn load_provider_with_model_overrides_pref_model() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("ai_provider", "ollama").unwrap();
        db.set_preference("ai_model", "qwen3.5-4b-q8_0").unwrap();

        let provider =
            AiService::load_provider_with_model(&db, Some("gemma-4-12b-it-qat-ud-q4_k_xl")).expect("provider");

        assert_eq!(provider.model_name(), "gemma-4-12b-it-qat-ud-q4_k_xl");
    }

    /// A `None` or blank override keeps the configured `ai_model` — so the
    /// desktop / eval callers (which pass the preference's own value) are
    /// unaffected, and an empty model never blanks out the selection.
    #[test]
    fn load_provider_with_model_none_or_blank_uses_pref() {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("ai_provider", "ollama").unwrap();
        db.set_preference("ai_model", "qwen3.5-4b-q8_0").unwrap();

        assert_eq!(
            AiService::load_provider_with_model(&db, None)
                .expect("provider")
                .model_name(),
            "qwen3.5-4b-q8_0"
        );
        assert_eq!(
            AiService::load_provider_with_model(&db, Some("   "))
                .expect("provider")
                .model_name(),
            "qwen3.5-4b-q8_0"
        );
    }
}

/// Charge `cost_usd` to the current period, as an earlier OpenRouter call would.
#[cfg(test)]
pub(crate) fn spend_for_testing(db: &Database, cost_usd: f64) {
    db.connection()
        .execute(
            "INSERT INTO ai_usage (provider, model, operation, prompt_tokens, completion_tokens, cost_usd, timestamp)
             VALUES ('openrouter', 'vendor/model', 'chat', 0, 0, ?1, ?2)",
            rusqlite::params![cost_usd, chrono::Utc::now().timestamp() + 1],
        )
        .unwrap();
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    use crate::ai::provider::{FakeAiProvider, ProviderType, SplitProvider};

    fn service_with_budget(budget: &str, fake: FakeAiProvider) -> (AiService, Arc<FakeAiProvider>) {
        let db = Arc::new(Database::new_for_testing().expect("test db"));
        db.set_preference("ai_monthly_budget", budget).unwrap();
        let fake = Arc::new(fake);
        (AiService::with_provider(db, fake.clone()), fake)
    }

    fn paid_completion(text: &str, cost_usd: f64) -> CompletionResult {
        CompletionResult {
            text: text.to_string(),
            cost_usd,
            model: "fake-model".to_string(),
            ..Default::default()
        }
    }

    /// A call that crosses the budget was already paid for: its cost is
    /// recorded and its output returned, not thrown away unrecorded.
    #[tokio::test]
    async fn a_completion_that_crosses_the_budget_is_recorded_and_returned() {
        let (svc, fake) = service_with_budget(
            "1.0",
            FakeAiProvider::new().with_provider_type(ProviderType::OpenRouter),
        );
        fake.push_completion_result(paid_completion("answer", 1.5));

        let text = svc.complete("q", "test", None).await.expect("paid output is kept");

        assert_eq!(text, "answer");
        let usage = AiService::usage_summary(&svc.db).unwrap();
        assert_eq!(usage.total_calls, 1);
        assert!((usage.total_cost_usd - 1.5).abs() < 1e-9);
    }

    /// Once the period's spend has reached the budget, the next call is
    /// refused before it reaches the provider.
    #[tokio::test]
    async fn a_completion_is_refused_before_the_call_once_the_budget_is_spent() {
        let (svc, fake) = service_with_budget(
            "1.0",
            FakeAiProvider::new().with_provider_type(ProviderType::OpenRouter),
        );
        fake.push_completion_result(paid_completion("first", 1.0));
        svc.complete("q1", "test", None).await.unwrap();

        let second = svc.complete("q2", "test", None).await;

        assert!(matches!(second, Err(AppError::BudgetExceeded(_))), "got {second:?}");
        assert_eq!(fake.completion_calls().len(), 1, "no paid call past the budget");
    }

    #[tokio::test]
    async fn a_paid_embedding_is_recorded() {
        let (svc, _fake) = service_with_budget(
            "1.0",
            FakeAiProvider::new()
                .with_provider_type(ProviderType::OpenRouter)
                .with_embedding_cost(0.25),
        );

        svc.embed("text").await.unwrap();

        let usage = AiService::usage_summary(&svc.db).unwrap();
        assert_eq!(usage.total_calls, 1);
        assert!((usage.total_cost_usd - 0.25).abs() < 1e-9);
    }

    #[tokio::test]
    async fn an_embedding_is_refused_before_the_call_once_the_budget_is_spent() {
        let (svc, fake) = service_with_budget(
            "0.5",
            FakeAiProvider::new()
                .with_provider_type(ProviderType::OpenRouter)
                .with_embedding_cost(0.5),
        );
        svc.embed("a").await.unwrap();

        assert!(matches!(svc.embed("b").await, Err(AppError::BudgetExceeded(_))));
        assert_eq!(fake.embed_calls().len(), 1);
    }

    // ── OpenRouter embeddings ───────────────────────────────────────────────

    /// A mock OpenRouter whose every embedding has `len` floats and costs
    /// `cost` USD, and a client for `vendor/embed` pointed at it.
    async fn openrouter_embedding(len: usize, cost: f64) -> (wiremock::MockServer, OpenRouterClient) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{ "embedding": vec![0.5_f32; len] }],
                "usage": { "prompt_tokens": 12, "total_tokens": 12, "cost": cost }
            })))
            .mount(&server)
            .await;
        let client = OpenRouterClient::new("key".into(), "vendor/model".into(), "vendor/embed".into())
            .with_base_url(server.uri());
        (server, client)
    }

    #[tokio::test]
    async fn an_openrouter_embedding_records_what_the_provider_charged() {
        let (_server, client) = openrouter_embedding(768, 0.0004).await;
        let db = Arc::new(db_with_budget("1.0"));
        let svc = AiService::with_provider(
            db.clone(),
            Arc::new(client.with_embedding_dimensions(Some(EmbeddingDimensions::Requested))),
        );

        assert_eq!(svc.embed("mail text").await.unwrap().len(), 768);

        let usage = AiService::usage_summary(&db).unwrap();
        assert_eq!(usage.total_calls, 1);
        assert_eq!(usage.total_prompt_tokens, 12);
        assert!((usage.total_cost_usd - 0.0004).abs() < 1e-9);
    }

    #[tokio::test]
    async fn an_openrouter_embedding_is_not_requested_once_the_budget_is_spent() {
        let (server, client) = openrouter_embedding(768, 0.5).await;
        let db = Arc::new(db_with_budget("0.5"));
        let svc = AiService::with_provider(
            db,
            Arc::new(client.with_embedding_dimensions(Some(EmbeddingDimensions::Native))),
        );
        svc.embed("a").await.unwrap();

        assert!(matches!(svc.embed("b").await, Err(AppError::BudgetExceeded(_))));
        assert_eq!(server.received_requests().await.unwrap_or_default().len(), 1);
    }

    #[tokio::test]
    async fn a_model_that_passes_the_probe_is_remembered_and_its_cost_recorded() {
        let (_server, client) = openrouter_embedding(768, 0.0001).await;
        let db = db_with_budget("1.0");
        db.set_preference("ai_embedding_model", "vendor/embed").unwrap();
        assert_eq!(
            AiService::openrouter_embedding_dimensions(&db, "vendor/embed").unwrap(),
            None
        );

        let mode = AiService::validate_openrouter_embedding_model(&db, &client)
            .await
            .unwrap();

        assert_eq!(mode, EmbeddingDimensions::Requested);
        assert_eq!(
            AiService::openrouter_embedding_dimensions(&db, "vendor/embed").unwrap(),
            Some(EmbeddingDimensions::Requested)
        );
        // Validation is per model: another id is not covered by it.
        assert_eq!(
            AiService::openrouter_embedding_dimensions(&db, "vendor/other").unwrap(),
            None
        );
        let usage = AiService::usage_summary(&db).unwrap();
        assert_eq!(usage.total_calls, 1);
        assert!((usage.total_cost_usd - 0.0001).abs() < 1e-9);
    }

    #[tokio::test]
    async fn a_model_that_fails_the_probe_is_not_remembered() {
        // A model the provider refuses (HTTP 404) — not merely one of another
        // vector size, which is usable and rebuilds the index.
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/embeddings"))
            .respond_with(
                wiremock::ResponseTemplate::new(404).set_body_string(r#"{"error":{"message":"No such model"}}"#),
            )
            .mount(&server)
            .await;
        let client = OpenRouterClient::new("key".into(), "vendor/chat".into(), "vendor/embed".into())
            .with_base_url(server.uri());
        let db = db_with_budget("0");

        let err = AiService::validate_openrouter_embedding_model(&db, &client)
            .await
            .unwrap_err();

        assert!(matches!(&err, AppError::AiError(_)), "{err:?}");
        assert_eq!(
            AiService::openrouter_embedding_dimensions(&db, "vendor/embed").unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn a_model_of_another_size_rebuilds_the_index_when_validated() {
        let (_server, client) = openrouter_embedding(1536, 0.0).await;
        let db = db_with_budget("0");

        let mode = AiService::validate_openrouter_embedding_model(&db, &client)
            .await
            .unwrap();

        assert_eq!(mode, EmbeddingDimensions::Native);
        assert_eq!(
            AiService::openrouter_embedding_dimensions(&db, "vendor/embed").unwrap(),
            Some(EmbeddingDimensions::Native)
        );
        assert_eq!(
            crate::db::embeddings::email_index_dim(&db).unwrap(),
            1536,
            "the index follows the validated model"
        );
    }

    /// The embedding preference is shared by every provider: the local model
    /// id it holds by default must not be sent to OpenRouter.
    #[test]
    fn the_loaded_openrouter_client_embeds_only_with_a_validated_model() {
        let db = db_with_budget("0");
        db.set_preference("ai_provider", "openrouter").unwrap();
        db.set_preference(OPENROUTER_DEV_KEY_PREF, "key").unwrap();
        db.set_preference("openrouter_api_key_id", OPENROUTER_KEY_ID).unwrap();

        assert!(!AiService::load_provider(&db).unwrap().embedding_configured());

        db.set_preference("ai_embedding_model", "vendor/embed").unwrap();
        assert!(!AiService::load_provider(&db).unwrap().embedding_configured());

        db.set_preference(OPENROUTER_EMBED_VALIDATED_PREF, "vendor/embed")
            .unwrap();
        db.set_preference(OPENROUTER_EMBED_DIMENSIONS_PREF, "native").unwrap();
        assert!(AiService::load_provider(&db).unwrap().embedding_configured());
        assert!(AiService::build_provider(&db, "openrouter", "vendor/other-chat")
            .unwrap()
            .embedding_configured());

        db.set_preference("ai_embedding_model", "vendor/changed").unwrap();
        assert!(!AiService::load_provider(&db).unwrap().embedding_configured());
    }

    /// No budget (0) never refuses, whatever was spent.
    #[tokio::test]
    async fn no_budget_never_refuses() {
        let (svc, fake) = service_with_budget("0", FakeAiProvider::new().with_provider_type(ProviderType::OpenRouter));
        fake.push_completion_result(paid_completion("a", 5.0));
        svc.complete("q1", "test", None).await.unwrap();
        assert!(svc.complete("q2", "test", None).await.is_ok());
    }

    // ── Streamed chat turns ─────────────────────────────────────────────────

    /// A mock OpenRouter whose every chat reply costs `cost` USD, and a client
    /// pointed at it.
    async fn openrouter_charging(cost: f64) -> (wiremock::MockServer, OpenRouterClient) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let body = format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"Paid.\"}},\"finish_reason\":\"stop\"}}]}}\n\n\
             data: {{\"choices\":[],\"usage\":{{\"prompt_tokens\":300,\"completion_tokens\":4,\"cost\":{cost}}}}}\n\n\
             data: [DONE]\n\n"
        );
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(body, "text/event-stream"))
            .mount(&server)
            .await;
        let client = OpenRouterClient::new("key".into(), "vendor/model".into(), "vendor/embed".into())
            .with_base_url(server.uri());
        (server, client)
    }

    fn question() -> Vec<AiMessage> {
        vec![AiMessage {
            role: "user".to_string(),
            content: "Is the invoice paid?".to_string(),
            tool_calls: None,
        }]
    }

    fn db_with_budget(budget: &str) -> Database {
        let db = Database::new_for_testing().expect("test db");
        db.set_preference("ai_monthly_budget", budget).unwrap();
        db
    }

    #[tokio::test]
    async fn a_streamed_tool_round_records_what_the_provider_charged() {
        let db = db_with_budget("1.0");
        let (_server, client) = openrouter_charging(0.002).await;

        let result = AiService::chat_stream_with_tools(&db, &client, question(), Vec::new(), Box::new(|_| true))
            .await
            .unwrap();

        assert_eq!(result.message.content, "Paid.");
        let usage = AiService::usage_summary(&db).unwrap();
        assert_eq!(usage.total_calls, 1);
        assert!((usage.total_cost_usd - 0.002).abs() < 1e-9);
        assert_eq!(usage.total_prompt_tokens, 300);
        assert_eq!(usage.total_completion_tokens, 4);
        let (provider, model, operation): (String, String, String) = db
            .reader()
            .query_row("SELECT provider, model, operation FROM ai_usage", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(
            (provider.as_str(), model.as_str(), operation.as_str()),
            ("openrouter", "vendor/model", "chat")
        );
    }

    #[tokio::test]
    async fn a_streamed_answer_records_what_the_provider_charged() {
        let db = db_with_budget("1.0");
        let (_server, client) = openrouter_charging(0.003).await;

        AiService::chat_stream(&db, &client, question(), Box::new(|_| true))
            .await
            .unwrap();

        let usage = AiService::usage_summary(&db).unwrap();
        assert_eq!(usage.total_calls, 1);
        assert!((usage.total_cost_usd - 0.003).abs() < 1e-9);
    }

    /// The streamed call that crosses the budget is kept and recorded; the
    /// next one never reaches the provider.
    #[tokio::test]
    async fn a_streamed_turn_is_refused_before_the_call_once_the_budget_is_spent() {
        let db = db_with_budget("0.5");
        let (server, client) = openrouter_charging(0.5).await;
        AiService::chat_stream_with_tools(&db, &client, question(), Vec::new(), Box::new(|_| true))
            .await
            .unwrap();

        let tools = AiService::chat_stream_with_tools(&db, &client, question(), Vec::new(), Box::new(|_| true)).await;
        let plain = AiService::chat_stream(&db, &client, question(), Box::new(|_| true)).await;

        assert!(matches!(tools, Err(AppError::BudgetExceeded(_))), "got {tools:?}");
        assert!(matches!(plain, Err(AppError::BudgetExceeded(_))), "got {plain:?}");
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "no paid call past the budget"
        );
    }

    /// A local backend reports no cost: its chat rounds add no usage rows.
    #[tokio::test]
    async fn a_stream_without_a_reported_cost_records_nothing() {
        let db = db_with_budget("1.0");
        let fake = FakeAiProvider::new();
        fake.push_chat_response("local answer");

        AiService::chat_stream(&db, &fake, question(), Box::new(|_| true))
            .await
            .unwrap();
        AiService::chat_stream_with_tools(&db, &fake, question(), Vec::new(), Box::new(|_| true))
            .await
            .unwrap();

        assert_eq!(AiService::usage_summary(&db).unwrap().total_calls, 0);
    }

    /// The budget is OpenRouter's spend: a user who hit it and moved to a free
    /// local or self-hosted backend must not be refused by it.
    #[tokio::test]
    async fn a_spent_budget_never_refuses_a_backend_that_is_not_openrouter() {
        for kind in [
            ProviderType::Ollama,
            ProviderType::LlamaCpp,
            ProviderType::OpenAiCompatible,
        ] {
            let (svc, fake) = service_with_budget("1.0", FakeAiProvider::new().with_provider_type(kind));
            spend_for_testing(&svc.db, 2.0);
            fake.push_chat_response("local answer");

            svc.complete("q", "test", None).await.expect("completion");
            svc.embed("text").await.expect("embedding");
            AiService::chat_stream(&svc.db, fake.as_ref(), question(), Box::new(|_| true))
                .await
                .expect("chat");
        }
    }

    // ── One-shot calls from callers that hold a provider ────────────────────

    fn openrouter_fake() -> FakeAiProvider {
        FakeAiProvider::new().with_provider_type(ProviderType::OpenRouter)
    }

    /// The `(provider, model, operation)` of the only usage row.
    fn only_usage_row(db: &Database) -> (String, String, String) {
        db.reader()
            .query_row("SELECT provider, model, operation FROM ai_usage", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_metered_completion_records_what_the_provider_charged() {
        let db = db_with_budget("1.0");
        let fake = openrouter_fake();
        fake.push_completion_result(CompletionResult {
            prompt_tokens: 12,
            completion_tokens: 3,
            ..paid_completion("answer", 0.25)
        });

        let result = AiService::complete_metered(&db, &fake, "q", CompletionOptions::default(), "classify_email")
            .await
            .unwrap();

        assert_eq!(result.text, "answer");
        let usage = AiService::usage_summary(&db).unwrap();
        assert_eq!(usage.total_calls, 1);
        assert!((usage.total_cost_usd - 0.25).abs() < 1e-9);
        assert_eq!(usage.total_prompt_tokens, 12);
        assert_eq!(usage.total_completion_tokens, 3);
        assert_eq!(
            only_usage_row(&db),
            (
                "openrouter".to_string(),
                "fake-model".to_string(),
                "classify_email".to_string()
            )
        );
    }

    /// The halves reach the provider apart: a backend's prefix cache depends
    /// on it.
    #[tokio::test]
    async fn a_metered_completion_with_a_prefix_records_what_the_provider_charged() {
        let db = db_with_budget("1.0");
        let fake = openrouter_fake();
        fake.push_completion_result(paid_completion("answer", 0.25));

        let result = AiService::complete_with_prefix_metered(
            &db,
            &fake,
            "head",
            "tail",
            CompletionOptions::default(),
            "chat_plan",
        )
        .await
        .unwrap();

        assert_eq!(result.text, "answer");
        assert_eq!(
            fake.prefix_completion_calls(),
            vec![("head".to_string(), "tail".to_string())]
        );
        assert_eq!(only_usage_row(&db).2, "chat_plan");
    }

    /// The call that crosses the budget is kept and recorded; the next one,
    /// with or without a prefix, never reaches the provider.
    #[tokio::test]
    async fn a_metered_completion_is_refused_before_the_call_once_the_budget_is_spent() {
        let db = db_with_budget("1.0");
        let fake = openrouter_fake();
        fake.push_completion_result(paid_completion("crosses", 1.5));
        let crossing = AiService::complete_metered(&db, &fake, "q", CompletionOptions::default(), "test")
            .await
            .expect("the crossing call was paid for");
        assert_eq!(crossing.text, "crosses");

        let plain = AiService::complete_metered(&db, &fake, "q", CompletionOptions::default(), "test").await;
        let prefixed =
            AiService::complete_with_prefix_metered(&db, &fake, "a", "b", CompletionOptions::default(), "test").await;

        assert!(matches!(plain, Err(AppError::BudgetExceeded(_))), "got {plain:?}");
        assert!(matches!(prefixed, Err(AppError::BudgetExceeded(_))), "got {prefixed:?}");
        assert_eq!(fake.completion_calls().len(), 1, "no paid call past the budget");
    }

    /// Local backends must not notice the meter: no refusal, and no usage row
    /// or log event per classified email.
    #[tokio::test]
    async fn a_local_completion_is_neither_refused_nor_recorded() {
        for kind in [
            ProviderType::Ollama,
            ProviderType::LlamaCpp,
            ProviderType::OpenAiCompatible,
        ] {
            let db = db_with_budget("1.0");
            spend_for_testing(&db, 2.0);
            let fake = FakeAiProvider::new().with_provider_type(kind);
            fake.push_completion("one");
            fake.push_completion("two");

            let plain = AiService::complete_metered(&db, &fake, "q", CompletionOptions::default(), "test").await;
            let prefixed =
                AiService::complete_with_prefix_metered(&db, &fake, "a", "b", CompletionOptions::default(), "test")
                    .await;

            assert_eq!(plain.expect("not refused").text, "one");
            assert_eq!(prefixed.expect("not refused").text, "two");
            assert_eq!(
                AiService::usage_summary(&db).unwrap().total_calls,
                1,
                "only the spend row"
            );
        }
    }

    #[tokio::test]
    async fn a_metered_embedding_records_the_charge_and_is_refused_once_the_budget_is_spent() {
        let db = db_with_budget("0.5");
        let fake = openrouter_fake().with_embedding_cost(0.5);

        AiService::embed_metered(&db, &fake, "a").await.unwrap();
        let refused = AiService::embed_metered(&db, &fake, "b").await;

        assert!(matches!(refused, Err(AppError::BudgetExceeded(_))), "got {refused:?}");
        assert_eq!(fake.embed_calls().len(), 1, "no paid call past the budget");
        assert_eq!(only_usage_row(&db).2, "embed");
    }

    #[tokio::test]
    async fn a_metered_batch_of_embeddings_records_each_charge_once_and_is_refused_as_a_whole() {
        let db = db_with_budget("0.5");
        let fake = openrouter_fake().with_embedding_cost(0.25);
        let texts = ["a".to_string(), "b".to_string()];

        AiService::embed_batch_metered(&db, &fake, &texts).await.unwrap();
        let usage = AiService::usage_summary(&db).unwrap();
        assert!((usage.total_cost_usd - 0.5).abs() < 1e-9, "{}", usage.total_cost_usd);

        let refused = AiService::embed_batch_metered(&db, &fake, &texts).await;
        assert!(matches!(refused, Err(AppError::BudgetExceeded(_))), "got {refused:?}");
        assert_eq!(fake.embed_calls().len(), 2, "no paid call past the budget");
    }

    /// The same rule as the probe of an embedding model: one short fixed
    /// string the user asked for from Settings is not refused, and what it
    /// cost still counts.
    #[tokio::test]
    async fn the_connection_test_is_recorded_and_never_refused() {
        let db = db_with_budget("1.0");
        spend_for_testing(&db, 2.0);
        let fake = openrouter_fake();
        fake.push_completion_result(paid_completion("OK", 0.25));

        let result = AiService::test_connection(&db, &fake).await.expect("not refused");

        assert_eq!(result.text, "OK");
        assert_eq!(fake.completion_calls(), vec!["Reply with exactly: OK".to_string()]);
        let usage = AiService::usage_summary(&db).unwrap();
        assert_eq!(usage.total_calls, 2);
        assert!((usage.total_cost_usd - 2.25).abs() < 1e-9);
    }

    /// Server chat with OpenRouter embeddings: only the OpenRouter side is
    /// metered, refused and recorded.
    #[tokio::test]
    async fn openrouter_embeddings_beside_a_server_chat_are_metered_on_their_own() {
        let chat = Arc::new(FakeAiProvider::new().with_provider_type(ProviderType::OpenAiCompatible));
        let embeddings = Arc::new(
            FakeAiProvider::new()
                .with_provider_type(ProviderType::OpenRouter)
                .with_embedding_cost(0.5),
        );
        let db = Arc::new(db_with_budget("0.5"));
        let svc = AiService::with_provider(db, Arc::new(SplitProvider::new(chat.clone(), embeddings.clone())));

        svc.embed("a").await.expect("first embedding");
        let second = svc.embed("b").await;
        svc.complete("q", "test", None)
            .await
            .expect("server chat is not metered");

        assert!(matches!(second, Err(AppError::BudgetExceeded(_))), "got {second:?}");
        assert_eq!(embeddings.embed_calls().len(), 1);
        let provider: String = svc
            .db
            .reader()
            .query_row("SELECT provider FROM ai_usage WHERE operation = 'embed'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(provider, "openrouter", "the row names who charged for it");
    }
}

#[cfg(test)]
mod provider_models_tests {
    use super::*;
    use crate::db::Database;

    const GGUF_EMBED: &str = DEFAULT_LLAMACPP_EMBEDDING_MODEL;

    fn plan(provider: &str, requested: Option<&str>, current: Option<&str>, remembered: Option<&str>) -> String {
        plan_embedding_model(provider, requested, current, remembered, Some("vendor/embed")).model
    }

    #[test]
    fn a_model_the_provider_can_use_is_kept() {
        assert_eq!(
            plan("openrouter", Some("vendor/embed"), Some(GGUF_EMBED), None),
            "vendor/embed"
        );
        assert_eq!(
            plan("openrouter", Some(""), Some("vendor/embed"), Some("vendor/embed")),
            ""
        );
        assert_eq!(
            plan("llamacpp", Some(GGUF_EMBED), Some("vendor/embed"), None),
            GGUF_EMBED
        );
        assert_eq!(plan("ollama", Some("bge-m3"), None, None), "bge-m3");
        // Ollama has namespaced models of its own: a slash alone is not OpenRouter's.
        assert_eq!(plan("ollama", Some("someone/bge-m3"), None, None), "someone/bge-m3");
        // No model requested keeps the stored one.
        assert_eq!(plan("ollama", None, Some("bge-m3"), Some("other")), "bge-m3");
    }

    #[test]
    fn a_model_of_another_provider_is_replaced_by_the_remembered_one() {
        assert_eq!(
            plan("llamacpp", None, Some("vendor/embed"), Some(GGUF_EMBED)),
            GGUF_EMBED
        );
        assert_eq!(plan("ollama", None, Some("vendor/embed"), Some("bge-m3")), "bge-m3");
        assert_eq!(plan("ollama", Some(GGUF_EMBED), None, Some("bge-m3")), "bge-m3");
        assert_eq!(
            plan("openrouter", None, Some(GGUF_EMBED), Some("vendor/embed")),
            "vendor/embed"
        );
        assert_eq!(plan("openrouter", Some("bge-m3"), None, Some("")), "");
    }

    #[test]
    fn without_a_usable_remembered_model_the_provider_default_is_used() {
        assert_eq!(plan("llamacpp", None, Some("vendor/embed"), None), GGUF_EMBED);
        assert_eq!(plan("llamacpp", Some("bge-m3"), None, Some("vendor/embed")), GGUF_EMBED);
        assert_eq!(plan("llamacpp", Some(""), None, None), GGUF_EMBED);
        assert_eq!(plan("ollama", None, Some("vendor/embed"), None), "nomic-embed-text");
        assert_eq!(plan("ollama", Some(""), None, Some(GGUF_EMBED)), "nomic-embed-text");
        assert_eq!(plan("openrouter", None, Some(GGUF_EMBED), None), "");
        assert_eq!(plan("openrouter", None, None, Some("bge-m3")), "");
    }

    #[test]
    fn the_plan_says_what_it_corrected() {
        let kept = plan_embedding_model("ollama", Some("bge-m3"), None, None, None);
        assert_eq!(kept.corrected_from, None);
        let fixed = plan_embedding_model("llamacpp", None, Some("vendor/embed"), None, None);
        assert_eq!(fixed.corrected_from.as_deref(), Some("vendor/embed"));
        // Nothing stored and nothing requested: a default, not a correction.
        let fresh = plan_embedding_model("openrouter", None, None, None, None);
        assert_eq!(fresh.corrected_from, None);
    }

    fn save(db: &Database, provider: &str, model: &str, embedding: Option<&str>) {
        AiService::save_config(db, provider, model, embedding, 0.0, None, None).unwrap();
    }

    fn remembered(db: &Database, provider: &str) -> ProviderModels {
        let config = AiService::get_config(db).unwrap();
        AiService::remembered_models(db, &config)
            .unwrap()
            .into_iter()
            .find(|(p, _)| *p == provider)
            .unwrap()
            .1
    }

    fn models(model: Option<&str>, embedding_model: Option<&str>) -> ProviderModels {
        ProviderModels {
            model: model.map(str::to_string),
            embedding_model: embedding_model.map(str::to_string),
        }
    }

    /// The quick switcher saves a provider without naming an embedding model.
    #[test]
    fn saving_another_provider_never_keeps_an_embedding_model_it_cannot_use() {
        let db = Database::new_for_testing().unwrap();
        save(&db, "openrouter", "vendor/model", Some("vendor/embed"));

        save(&db, "llamacpp", "chat-gguf", None);

        assert_eq!(AiService::get_config(&db).unwrap().embedding_model, GGUF_EMBED);
    }

    #[test]
    fn each_provider_gets_its_own_models_back() {
        let db = Database::new_for_testing().unwrap();
        save(&db, "openrouter", "vendor/model", Some("vendor/embed"));
        save(&db, "ollama", "ollama-chat", Some("bge-m3"));
        save(&db, "llamacpp", "chat-gguf", Some(GGUF_EMBED));

        assert_eq!(
            remembered(&db, "openrouter"),
            models(Some("vendor/model"), Some("vendor/embed"))
        );
        assert_eq!(remembered(&db, "ollama"), models(Some("ollama-chat"), Some("bge-m3")));
        assert_eq!(remembered(&db, "llamacpp"), models(Some("chat-gguf"), Some(GGUF_EMBED)));

        save(&db, "ollama", "ollama-chat", None);
        assert_eq!(AiService::get_config(&db).unwrap().embedding_model, "bge-m3");
    }

    #[test]
    fn choosing_no_openrouter_embedding_model_is_remembered_as_none() {
        let db = Database::new_for_testing().unwrap();
        db.set_preference(OPENROUTER_EMBED_VALIDATED_PREF, "vendor/embed")
            .unwrap();
        save(&db, "openrouter", "vendor/model", Some(""));
        save(&db, "llamacpp", "chat-gguf", Some(GGUF_EMBED));

        assert_eq!(remembered(&db, "openrouter").embedding_model.as_deref(), Some(""));
    }

    /// A model changed outside Settings (quick model selector, download
    /// auto-select) is still the one that comes back.
    #[test]
    fn the_models_in_use_are_remembered_when_the_provider_is_left() {
        let db = Database::new_for_testing().unwrap();
        save(&db, "ollama", "ollama-chat", Some("bge-m3"));
        db.set_preference("ai_model", "ollama-other").unwrap();

        save(&db, "openrouter", "vendor/model", Some(""));

        assert_eq!(remembered(&db, "ollama"), models(Some("ollama-other"), Some("bge-m3")));
    }

    /// An install from before models were remembered: the state the quick
    /// switcher could leave behind, with nothing recorded per provider.
    #[test]
    fn an_existing_install_is_seeded_from_what_it_already_stores() {
        let db = Database::new_for_testing().unwrap();
        db.set_preference("ai_provider", "llamacpp").unwrap();
        db.set_preference("ai_model", "chat-gguf").unwrap();
        db.set_preference("ai_embedding_model", "vendor/embed").unwrap();
        db.set_preference(OPENROUTER_EMBED_VALIDATED_PREF, "vendor/embed")
            .unwrap();
        db.set_preference(OPENROUTER_EMBED_DIMENSIONS_PREF, "requested")
            .unwrap();

        // The saved provider's chat model counts; its embedding model does
        // not, because the in-app runtime cannot use it.
        assert_eq!(remembered(&db, "llamacpp"), models(Some("chat-gguf"), None));
        assert_eq!(remembered(&db, "openrouter"), models(None, Some("vendor/embed")));
        assert_eq!(remembered(&db, "ollama"), models(None, None));
        assert_eq!(
            AiService::validated_openrouter_embedding_model(&db).unwrap().as_deref(),
            Some("vendor/embed")
        );

        // Saving that config again repairs it.
        save(&db, "llamacpp", "chat-gguf", Some("vendor/embed"));
        assert_eq!(AiService::get_config(&db).unwrap().embedding_model, GGUF_EMBED);
        assert_eq!(
            remembered(&db, "openrouter").embedding_model.as_deref(),
            Some("vendor/embed")
        );
    }

    #[test]
    fn a_validated_model_without_its_dimension_mode_is_not_reported() {
        let db = Database::new_for_testing().unwrap();
        assert_eq!(AiService::validated_openrouter_embedding_model(&db).unwrap(), None);
        db.set_preference(OPENROUTER_EMBED_VALIDATED_PREF, "vendor/embed")
            .unwrap();
        assert_eq!(AiService::validated_openrouter_embedding_model(&db).unwrap(), None);
    }
}

/// Base URLs every AI base URL caller must refuse: plain `http://` to anything
/// that is not loopback (LAN, private ranges, `*.local`, bare hostnames) and URLs
/// carrying credentials. Each caller's tests run this table through its own entry
/// point so the rule cannot be loosened for one of them by accident.
#[cfg(test)]
pub(crate) const REFUSED_AI_BASE_URLS: &[&str] = &[
    "http://10.0.0.5:11434",
    "http://192.168.1.20:1234",
    "http://172.16.0.9:8000",
    "http://studio.local:1234",
    "http://ollama:11434",
    "http://localhost.example.com:11434",
    "http://[::2]:11434",
    "http://[fe80::1]:11434",
    "http://0.0.0.0:11434",
    "https://user:secret@api.example.com/v1",
    "http://user@localhost:8080",
];

#[cfg(test)]
mod url_validation_tests {
    use super::{normalize_ai_base_url, validate_ai_base_url, REFUSED_AI_BASE_URLS};
    use crate::models::error::AppError;

    #[test]
    fn refuses_the_shared_table() {
        for refused in REFUSED_AI_BASE_URLS {
            assert!(
                matches!(normalize_ai_base_url(refused), Err(AppError::AiError(_))),
                "{refused} must be refused"
            );
        }
    }

    #[test]
    fn refuses_credentials_without_echoing_them() {
        let err = validate_ai_base_url("https://user:secret@api.example.com/v1").expect_err("creds");
        let msg = err.to_string();
        assert!(!msg.contains("secret"), "{msg}");
        assert!(!msg.contains("user:"), "{msg}");
    }

    #[test]
    fn the_lan_refusal_points_to_a_way_out() {
        let msg = validate_ai_base_url("http://192.168.1.20:1234")
            .expect_err("lan")
            .to_string();
        assert!(msg.contains("https://"), "{msg}");
        assert!(msg.contains("SSH tunnel"), "{msg}");
        assert!(msg.contains("Tailscale"), "{msg}");
    }

    #[test]
    fn normalize_trims_and_strips_trailing_slashes() {
        assert_eq!(
            normalize_ai_base_url("  http://localhost:1234/v1/  ").expect("ok"),
            "http://localhost:1234/v1"
        );
        assert_eq!(
            normalize_ai_base_url("https://api.example.com").expect("ok"),
            "https://api.example.com"
        );
    }

    #[test]
    fn normalize_rejects_an_empty_value() {
        for blank in ["", "   ", "/", " // "] {
            assert!(
                matches!(normalize_ai_base_url(blank), Err(AppError::AiError(_))),
                "{blank:?} must be refused"
            );
        }
    }

    #[test]
    fn accepts_localhost_and_https_hosts() {
        assert!(validate_ai_base_url("http://localhost:8080").is_ok());
        assert!(validate_ai_base_url("http://127.0.0.1:11434").is_ok());
        assert!(validate_ai_base_url("https://api.example.com/v1").is_ok());
    }

    #[test]
    fn rejects_dangerous_schemes() {
        assert!(validate_ai_base_url("file:///etc/passwd").is_err());
        assert!(validate_ai_base_url("javascript:alert(1)").is_err());
        assert!(validate_ai_base_url("data:text/html,evil").is_err());
        assert!(validate_ai_base_url("gopher://example.com").is_err());
    }

    #[test]
    fn rejects_malformed_input() {
        assert!(validate_ai_base_url("not a url").is_err());
        assert!(validate_ai_base_url("http://").is_err());
    }

    #[test]
    fn plain_http_is_allowed_only_for_loopback_hosts() {
        for ok in [
            "http://localhost:11434",
            "http://LOCALHOST:11434",
            "http://127.0.0.1:11434",
            "http://127.4.5.6:11434",
            "http://[::1]:11434",
            "https://ollama:11434",
            "https://10.0.0.5:11434",
        ] {
            assert!(validate_ai_base_url(ok).is_ok(), "{ok} must be accepted");
        }
        for refused in [
            "http://10.0.0.5:11434",
            "http://ollama:11434",
            "http://localhost.example.com:11434",
            "http://[::2]:11434",
            "http://0.0.0.0:11434",
        ] {
            assert!(
                matches!(validate_ai_base_url(refused), Err(AppError::AiError(_))),
                "{refused} must be refused"
            );
        }
    }
}

// "Keep model loaded" as Settings writes it: minutes × 60, `-1` to pin the
// model forever, `0` to free it right after use. The backend used to read `0`
// as "pin forever" and fail to parse `-1` (falling back to 30 minutes), so the
// two values the help text documents did the opposite of what it says.
#[cfg(test)]
mod keep_alive_tests {
    use super::*;

    #[test]
    fn minus_one_pins_the_model_forever() {
        assert_eq!(keep_alive_from_pref(Some("-1")), KEEP_ALIVE_FOREVER);
    }

    #[test]
    fn zero_frees_the_model_after_use() {
        assert_eq!(keep_alive_from_pref(Some("0")), 0);
    }

    #[test]
    fn a_few_seconds_are_raised_to_a_minute_and_minutes_are_kept() {
        assert_eq!(keep_alive_from_pref(Some("30")), 60);
        assert_eq!(keep_alive_from_pref(Some("1800")), 1800);
    }

    #[test]
    fn missing_or_garbage_means_the_default() {
        assert_eq!(keep_alive_from_pref(None), DEFAULT_KEEP_ALIVE_SECS);
        assert_eq!(keep_alive_from_pref(Some("soon")), DEFAULT_KEEP_ALIVE_SECS);
    }

    #[test]
    fn a_pinned_model_is_never_evicted() {
        assert!(!should_evict(KEEP_ALIVE_FOREVER, 10 * 24 * 3600));
    }

    #[test]
    fn zero_evicts_once_the_turn_is_over_but_not_between_its_rounds() {
        // A chat turn's tool rounds leave the model briefly idle; freeing it
        // there would reload it mid-answer.
        assert!(!should_evict(0, 2));
        assert!(should_evict(0, 10));
    }

    #[test]
    fn a_duration_evicts_only_after_it_has_passed() {
        assert!(!should_evict(1800, 100));
        assert!(should_evict(1800, 1800));
    }

    #[test]
    fn ollama_gets_its_own_spelling_of_forever_and_now() {
        assert_eq!(format_ollama_keep_alive(KEEP_ALIVE_FOREVER), "-1");
        assert_eq!(format_ollama_keep_alive(0), "0");
        assert_eq!(format_ollama_keep_alive(1800), "30m");
    }
}

#[cfg(test)]
mod server_provider_tests {
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::ai::provider::ProviderType;
    use crate::db::embeddings::EMAIL_EMBEDDING_DIM;
    use crate::services::ai_server::{EmbeddingSource, ServerSettingsInput};

    fn db() -> Database {
        Database::new_for_testing().expect("test db")
    }

    fn settings(server: &MockServer, embedding_model: &str, source: EmbeddingSource) -> AiSettingsInput {
        AiSettingsInput {
            provider: "openai_compatible".to_string(),
            model: "local-chat".to_string(),
            embedding_model: Some(embedding_model.to_string()),
            api_key: None,
            monthly_budget_usd: 0.0,
            thinking_enabled: None,
            zero_data_retention: None,
            server: Some(ServerSettingsInput {
                base_url: server.uri(),
                embedding_source: source,
                ..Default::default()
            }),
        }
    }

    async fn save(db: &Database, input: AiSettingsInput) -> Result<()> {
        let prepared = AiService::prepare_ai_settings(db, input).await?;
        AiService::apply_ai_settings(db, prepared)
    }

    async fn embedding_server(len: usize) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/embeddings"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": if len == 0 { json!([]) } else { json!([{ "embedding": vec![0.1_f32; len] }]) }
            })))
            .mount(&server)
            .await;
        server
    }

    async fn requests_to(server: &MockServer, route: &str) -> usize {
        server
            .received_requests()
            .await
            .expect("recording")
            .iter()
            .filter(|r| r.url.path() == route)
            .count()
    }

    #[tokio::test]
    async fn a_saved_server_answers_the_chat() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "content": "OK" }, "finish_reason": "stop" }]
            })))
            .mount(&server)
            .await;
        let db = db();

        save(&db, settings(&server, "", EmbeddingSource::Server))
            .await
            .expect("saved");
        let provider = AiService::load_provider(&db).expect("provider");

        assert_eq!(provider.provider_type(), ProviderType::OpenAiCompatible);
        assert_eq!(provider.model_name(), "local-chat");
        let reply = provider
            .complete("hi", CompletionOptions::default())
            .await
            .expect("reply");
        assert_eq!(reply.text, "OK");
        assert_eq!(requests_to(&server, "/chat/completions").await, 1);
        assert!(!provider.embedding_configured(), "no embedding model chosen");
    }

    #[tokio::test]
    async fn the_server_embedding_model_is_probed_on_save_and_then_used() {
        let server = embedding_server(EMAIL_EMBEDDING_DIM).await;
        let db = db();

        save(&db, settings(&server, "local-embed", EmbeddingSource::Server))
            .await
            .expect("saved");
        let provider = AiService::load_provider(&db).expect("provider");

        assert_eq!(requests_to(&server, "/embeddings").await, 1, "probed once on save");
        assert!(provider.embedding_configured());
        assert_eq!(provider.embedding_provider_type(), ProviderType::OpenAiCompatible);
        provider.embed("mail").await.expect("server embeds");
        assert_eq!(requests_to(&server, "/embeddings").await, 2);

        save(&db, settings(&server, "local-embed", EmbeddingSource::Server))
            .await
            .expect("saved again");
        assert_eq!(
            requests_to(&server, "/embeddings").await,
            2,
            "an unchanged model is not probed again"
        );
    }

    // mistral-embed and friends: the model ignores `dimensions` and returns
    // its own size (1024, not the index's 768). The save is not refused — the
    // index is rebuilt at 1024 and the model then embeds for it.
    #[tokio::test]
    async fn a_model_with_another_vector_size_rebuilds_the_index_on_save() {
        let server = embedding_server(1024).await;
        let db = db();
        assert_eq!(
            crate::db::embeddings::email_index_dim(&db).unwrap(),
            EMAIL_EMBEDDING_DIM,
            "the test starts at the default dimension"
        );

        save(&db, settings(&server, "mistral-embed", EmbeddingSource::Server))
            .await
            .expect("saved");

        assert_eq!(
            crate::db::embeddings::email_index_dim(&db).unwrap(),
            1024,
            "the index follows the validated model"
        );
        assert_eq!(
            db.get_preference("ai_provider").unwrap().as_deref(),
            Some("openai_compatible")
        );
        let provider = AiService::load_provider(&db).expect("provider");
        assert!(provider.embedding_configured());
        let embedded = provider.embed("mail").await.expect("the model embeds");
        assert_eq!(embedded.embedding.len(), 1024);
    }

    #[tokio::test]
    async fn the_saved_chunks_per_request_reach_the_server_embeddings_only() {
        let server = embedding_server(EMAIL_EMBEDDING_DIM).await;
        let db = db();
        let mut input = settings(&server, "local-embed", EmbeddingSource::Server);
        if let Some(s) = input.server.as_mut() {
            s.embedding_batch_size = Some(8);
        }

        save(&db, input).await.expect("saved");

        assert_eq!(
            AiService::load_provider(&db).expect("provider").embedding_batch_size(),
            8
        );

        db.set_preference(OPENROUTER_DEV_KEY_PREF, "or-key").unwrap();
        db.set_preference("openrouter_api_key_id", OPENROUTER_KEY_ID).unwrap();
        db.set_preference(OPENROUTER_EMBED_VALIDATED_PREF, "vendor/embed")
            .unwrap();
        db.set_preference(OPENROUTER_EMBED_DIMENSIONS_PREF, "native").unwrap();
        let mut input = settings(&server, "vendor/embed", EmbeddingSource::OpenRouter);
        if let Some(s) = input.server.as_mut() {
            s.embedding_batch_size = Some(8);
        }
        save(&db, input).await.expect("saved");

        assert_eq!(
            AiService::load_provider(&db).expect("provider").embedding_batch_size(),
            1,
            "OpenRouter keeps one chunk per request"
        );
    }

    #[tokio::test]
    async fn a_model_without_vectors_is_refused_and_nothing_is_saved() {
        let server = embedding_server(0).await;
        let db = db();

        let result = save(&db, settings(&server, "chat-only", EmbeddingSource::Server)).await;

        assert!(result.is_err(), "{result:?}");
        assert_eq!(db.get_preference("ai_provider").unwrap(), None);
        assert_eq!(
            crate::services::ai_server::load_server_settings(&db).unwrap().base_url,
            None
        );
    }

    #[tokio::test]
    async fn an_invalid_field_saves_nothing() {
        let server = MockServer::start().await;
        let db = db();
        let mut input = settings(&server, "", EmbeddingSource::Server);
        if let Some(s) = input.server.as_mut() {
            s.api_key = Some("sk-new".to_string());
            s.context_window = Some(100);
        }

        assert!(save(&db, input).await.is_err());

        assert_eq!(db.get_preference("ai_provider").unwrap(), None);
        assert!(
            !crate::services::ai_server::load_server_settings(&db)
                .unwrap()
                .has_api_key
        );
    }

    #[tokio::test]
    async fn openrouter_embeddings_can_sit_beside_a_server_chat() {
        let server = MockServer::start().await;
        let db = db();
        db.set_preference(OPENROUTER_DEV_KEY_PREF, "or-key").unwrap();
        db.set_preference("openrouter_api_key_id", OPENROUTER_KEY_ID).unwrap();
        db.set_preference(OPENROUTER_EMBED_VALIDATED_PREF, "vendor/embed")
            .unwrap();
        db.set_preference(OPENROUTER_EMBED_DIMENSIONS_PREF, "native").unwrap();

        save(&db, settings(&server, "vendor/embed", EmbeddingSource::OpenRouter))
            .await
            .expect("saved");
        let provider = AiService::load_provider(&db).expect("provider");

        assert_eq!(provider.provider_type(), ProviderType::OpenAiCompatible);
        assert_eq!(provider.embedding_provider_type(), ProviderType::OpenRouter);
        assert!(provider.embedding_configured());
        assert_eq!(
            requests_to(&server, "/embeddings").await,
            0,
            "the server never sees the index"
        );
    }

    #[cfg(not(feature = "llamacpp"))]
    #[tokio::test]
    async fn in_app_embeddings_are_refused_where_the_runtime_is_missing() {
        let server = MockServer::start().await;
        let db = db();

        let err = save(
            &db,
            settings(&server, DEFAULT_LLAMACPP_EMBEDDING_MODEL, EmbeddingSource::InApp),
        )
        .await
        .expect_err("no runtime");

        assert!(
            matches!(&err, AppError::InvalidInput(m) if m.contains("in-app")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn settings_are_told_the_window_the_server_has_loaded() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v0/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{ "id": "local-chat", "state": "loaded", "loaded_context_length": 4096 }]
            })))
            .mount(&server)
            .await;

        let report = AiService::server_context(&db(), &server.uri(), None, "local-chat", 32_768)
            .await
            .expect("report");

        assert_eq!(report.served, Some(4096));
        assert_eq!(report.window, 4096);
        assert!(report.below_recommended);
    }

    #[tokio::test]
    async fn the_server_window_is_not_read_from_a_refused_url() {
        let err = AiService::server_context(&db(), "http://192.168.1.20:1234/v1", None, "m", 0)
            .await
            .expect_err("plain http to the LAN");

        assert!(matches!(err, AppError::AiError(_)), "{err:?}");
    }

    #[tokio::test]
    async fn the_configured_context_window_reaches_the_provider() {
        let server = MockServer::start().await;
        let db = db();
        let mut input = settings(&server, "", EmbeddingSource::Server);
        if let Some(s) = input.server.as_mut() {
            s.context_window = Some(16_384);
        }

        save(&db, input).await.expect("saved");

        let provider = AiService::load_provider(&db).expect("provider");
        assert_eq!(provider.resolve_context_window().await, Some(16_384));
    }

    async fn models_server() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [{ "id": "local-chat" }] })))
            .mount(&server)
            .await;
        server
    }

    fn last_auth(requests: &[wiremock::Request]) -> Option<String> {
        requests
            .last()
            .and_then(|r| r.headers.get("authorization"))
            .map(|v| v.to_str().unwrap_or_default().to_string())
    }

    #[tokio::test]
    async fn listing_an_unsaved_server_uses_the_typed_key() {
        let server = models_server().await;
        let db = db();

        let models = AiService::list_server_models(&db, &server.uri(), Some("sk-typed"))
            .await
            .expect("models");

        assert_eq!(
            models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["local-chat"]
        );
        assert_eq!(
            last_auth(&server.received_requests().await.unwrap()),
            Some("Bearer sk-typed".to_string())
        );
    }

    #[tokio::test]
    async fn the_stored_key_goes_only_to_the_saved_server() {
        let saved = models_server().await;
        let typed = models_server().await;
        let db = db();
        let mut input = settings(&saved, "", EmbeddingSource::Server);
        if let Some(s) = input.server.as_mut() {
            s.api_key = Some("sk-saved".to_string());
        }
        save(&db, input).await.expect("saved");

        AiService::list_server_models(&db, &saved.uri(), None)
            .await
            .expect("saved server");
        // Another port on the same host is another server.
        AiService::list_server_models(&db, &typed.uri(), None)
            .await
            .expect("typed server");

        assert_eq!(
            last_auth(&saved.received_requests().await.unwrap()),
            Some("Bearer sk-saved".to_string())
        );
        assert_eq!(last_auth(&typed.received_requests().await.unwrap()), None);
    }

    #[tokio::test]
    async fn listing_refuses_a_url_the_rule_refuses() {
        let db = db();
        for refused in REFUSED_AI_BASE_URLS {
            assert!(
                AiService::list_server_models(&db, refused, None).await.is_err(),
                "{refused}"
            );
        }
    }

    #[tokio::test]
    async fn the_embedding_provider_names_where_the_index_is_sent() {
        let server = MockServer::start().await;
        let db = db();
        assert_eq!(AiService::embedding_provider(&db).unwrap(), "llamacpp");

        save(&db, settings(&server, "", EmbeddingSource::OpenRouter))
            .await
            .expect("saved");
        assert_eq!(AiService::embedding_provider(&db).unwrap(), "openrouter");

        save(&db, settings(&server, "", EmbeddingSource::Server))
            .await
            .expect("saved");
        assert_eq!(AiService::embedding_provider(&db).unwrap(), "openai_compatible");
    }

    #[tokio::test]
    async fn the_saved_key_is_sent_and_can_be_cleared() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "content": "OK" }, "finish_reason": "stop" }]
            })))
            .mount(&server)
            .await;
        let db = db();
        let mut input = settings(&server, "", EmbeddingSource::Server);
        if let Some(s) = input.server.as_mut() {
            s.api_key = Some("sk-server".to_string());
        }
        save(&db, input).await.expect("saved");
        AiService::load_provider(&db)
            .unwrap()
            .complete("x", CompletionOptions::default())
            .await
            .unwrap();

        let mut clear = settings(&server, "", EmbeddingSource::Server);
        if let Some(s) = clear.server.as_mut() {
            s.clear_api_key = true;
        }
        save(&db, clear).await.expect("cleared");
        AiService::load_provider(&db)
            .unwrap()
            .complete("x", CompletionOptions::default())
            .await
            .unwrap();

        let auth: Vec<Option<String>> = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|r| {
                r.headers
                    .get("authorization")
                    .map(|v| v.to_str().unwrap_or_default().to_string())
            })
            .collect();
        assert_eq!(auth, vec![Some("Bearer sk-server".to_string()), None]);
    }

    #[test]
    fn openrouter_key_lookup_cannot_be_redirected_to_another_vault_secret() {
        let _guard = crate::services::events::seam_test_lock();
        crate::services::secrets_vault::reset_for_testing();
        let _kc = crate::services::keychain::install_for_testing();
        let db = db();

        // Store an OAuth token under an account_id in the shared `"emailops"`
        // vault namespace and tamper with `openrouter_api_key_id` to point at it.
        crate::services::secrets_vault::set(KEYRING_SERVICE, "acct-oauth-1", r#"{"access_token":"secret-oauth"}"#)
            .expect("vault set");
        db.set_preference("openrouter_api_key_id", "acct-oauth-1")
            .expect("pref set");

        // Must NOT return the OAuth token — `OPENROUTER_KEY_ID` is not set.
        assert!(AiService::load_openrouter_api_key_from(&db, false).is_err());

        // When `OPENROUTER_KEY_ID` IS set, only that entry is returned.
        crate::services::secrets_vault::set(KEYRING_SERVICE, OPENROUTER_KEY_ID, "sk-or-real").expect("vault set");
        assert_eq!(
            AiService::load_openrouter_api_key_from(&db, false).expect("real key"),
            "sk-or-real"
        );
    }
}
