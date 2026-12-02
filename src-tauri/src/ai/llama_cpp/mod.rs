// Embedded llama.cpp backend — only compiled when the `llamacpp` feature is on.
//
// Architecture:
//   runtime.rs    — global LlamaBackend singleton + model load/swap + API
//   actor.rs      — persistent inference thread owning the chat context,
//                   reuses the KV cache across requests (prefix caching)
//   planner.rs    — pure prompt-budget / prefix-reuse planning functions
//   tool_parser.rs — pure parsers that lift tool calls out of generated text

pub(crate) mod actor;
pub(crate) mod embed_actor;
pub(crate) mod planner;
pub mod runtime;
pub(crate) mod tool_parser;

use std::sync::Arc;

use async_trait::async_trait;

use crate::ai::provider::{
    AIProvider, AiMessage, BackendCapabilities, ChatStreamResult, CompletionOptions, CompletionResult, EmbeddingResult,
    ModelInfo, ModelPricing, ProviderType, ToolStreamResult,
};
use crate::models::error::Result;

use self::runtime::LlamaCppRuntime;

/// Embedded llama.cpp AI backend.
///
/// Wraps a shared `LlamaCppRuntime` that owns the loaded models.
/// Multiple `LlamaCppBackend` instances can share the same runtime;
/// only one model is loaded at a time and swapped on change.
pub struct LlamaCppBackend {
    runtime: Arc<LlamaCppRuntime>,
    model_name: String,
    embedding_model_name: String,
}

impl LlamaCppBackend {
    pub fn new(runtime: Arc<LlamaCppRuntime>, model_name: String, embedding_model_name: String) -> Self {
        Self {
            runtime,
            model_name,
            embedding_model_name,
        }
    }
}

#[async_trait]
impl AIProvider for LlamaCppBackend {
    fn provider_type(&self) -> ProviderType {
        ProviderType::LlamaCpp
    }

    fn model_name(&self) -> &str {
        &self.model_name
    }

    fn embedding_model_name(&self) -> &str {
        &self.embedding_model_name
    }

    fn context_window(&self) -> Option<u32> {
        self.runtime.chat_context_window()
    }

    async fn resolve_context_window(&self) -> Option<u32> {
        self.runtime.resolve_chat_context_window().await
    }

    async fn is_available(&self) -> bool {
        self.runtime.is_ready()
    }

    async fn is_embedding_available(&self) -> bool {
        self.runtime.is_embed_ready()
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        // For llama.cpp the "available models" are the local GGUFs on disk.
        // Delegated to the model manager; here we return just the currently
        // configured chat model so the settings UI can show it.
        let name = self.model_name.clone();
        if name.is_empty() {
            return Ok(vec![]);
        }
        Ok(vec![ModelInfo {
            id: name.clone(),
            name,
            pricing: ModelPricing {
                prompt: 0.0,
                completion: 0.0,
                request: 0.0,
            },
        }])
    }

    async fn list_embedding_models(&self) -> Result<Vec<ModelInfo>> {
        let name = self.embedding_model_name.clone();
        if name.is_empty() {
            return Ok(vec![]);
        }
        Ok(vec![ModelInfo {
            id: name.clone(),
            name,
            pricing: ModelPricing {
                prompt: 0.0,
                completion: 0.0,
                request: 0.0,
            },
        }])
    }

    async fn complete(&self, prompt: &str, options: CompletionOptions) -> Result<CompletionResult> {
        let outcome = self.runtime.generate(prompt, &options).await?;
        Ok(CompletionResult {
            text: outcome.text,
            prompt_tokens: outcome.prompt_tokens,
            completion_tokens: outcome.gen_tokens,
            cost_usd: 0.0,
            model: self.model_name.clone(),
            prefill_ms: Some(outcome.prefill_ms),
            cached_prompt_tokens: Some(outcome.cached_prompt_tokens),
            aux_plan: outcome.aux_plan,
            truncated: outcome.truncated,
        })
    }

    async fn complete_with_prefix(
        &self,
        prefix: &str,
        suffix: &str,
        options: CompletionOptions,
    ) -> Result<CompletionResult> {
        let outcome = self.runtime.generate_with_prefix(prefix, suffix, &options).await?;
        Ok(CompletionResult {
            text: outcome.text,
            prompt_tokens: outcome.prompt_tokens,
            completion_tokens: outcome.gen_tokens,
            cost_usd: 0.0,
            model: self.model_name.clone(),
            prefill_ms: Some(outcome.prefill_ms),
            cached_prompt_tokens: Some(outcome.cached_prompt_tokens),
            aux_plan: outcome.aux_plan,
            truncated: outcome.truncated,
        })
    }

    async fn embed(&self, text: &str) -> Result<EmbeddingResult> {
        let embedding = self.runtime.embed(text).await?;
        Ok(EmbeddingResult {
            embedding,
            tokens: 0,
            cost_usd: 0.0,
        })
    }

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<EmbeddingResult>> {
        let vectors = self.runtime.embed_batch(texts).await?;
        Ok(vectors
            .into_iter()
            .map(|embedding| EmbeddingResult {
                embedding,
                tokens: 0,
                cost_usd: 0.0,
            })
            .collect())
    }

    async fn chat_with_tools(&self, messages: &[AiMessage], tools: &[serde_json::Value]) -> Result<AiMessage> {
        self.runtime.chat_with_tools(messages, tools).await
    }

    async fn chat_stream(
        &self,
        messages: Vec<AiMessage>,
        on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ChatStreamResult> {
        self.runtime.chat_stream(messages, on_token).await
    }

    async fn chat_stream_with_tools(
        &self,
        messages: Vec<AiMessage>,
        tools: Vec<serde_json::Value>,
        on_token: Box<dyn FnMut(String) -> bool + Send>,
    ) -> Result<ToolStreamResult> {
        self.runtime.chat_stream_with_tools(&messages, &tools, on_token).await
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            tools: true,
            streaming: true,
            embeddings: true,
        }
    }

    /// Run a tiny 1-token generation so the GGUF is fully loaded and any
    /// lazy Metal buffers are allocated. Skipped if no chat model has been
    /// configured yet (clean install before the user picks a model). Also
    /// warms the embedding model so the first RAG turn skips its encoder
    /// cold load — an embed failure is logged but never fails the warmup.
    async fn warmup(&self) -> Result<()> {
        if !self.runtime.is_ready() {
            return Ok(());
        }
        self.runtime.warmup_chat().await?;
        if let Err(e) = self.runtime.warmup_embed().await {
            crate::services::logger::log("warn", "ai", format!("embed warmup failed: {e}"));
        }
        Ok(())
    }

    /// Decode the invariant chat prompt prefix into the actor's persistent
    /// KV cache (prefill-only, nothing sampled) so the first real turn
    /// Extends / restarts from the system anchor instead of cold-prefilling.
    async fn prewarm_chat_prefix(&self, messages: Vec<AiMessage>) -> Result<()> {
        if !self.runtime.is_ready() {
            return Ok(());
        }
        self.runtime.prewarm_prefix(messages).await
    }
}
