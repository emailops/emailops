// Persistent embedding actor — owns one `LlamaContext` (embeddings=true) on a
// dedicated OS thread so repeated `embed` / `embed_batch` calls reuse the same
// Metal buffers instead of allocating and freeing a context per text chunk.

use std::num::NonZeroU32;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use llama_cpp_2::{
    context::{params::LlamaContextParams, LlamaContext},
    llama_batch::LlamaBatch,
    model::LlamaModel,
};

use super::planner::backend_requires_recreation;
use super::runtime::{backend, decode_failure};

struct EmbedRequest {
    texts: Vec<String>,
    reply: tokio::sync::oneshot::Sender<std::result::Result<Vec<Vec<f32>>, String>>,
}

/// Cloneable handle to the persistent embedding actor thread. Dropping every
/// handle closes the channel, making the thread exit and release the
/// `LlamaContext` + `Arc<LlamaModel>`.
#[derive(Clone)]
pub(crate) struct EmbedActorHandle {
    tx: Sender<EmbedRequest>,
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl EmbedActorHandle {
    pub(crate) fn spawn(model: Arc<LlamaModel>) -> std::result::Result<Self, String> {
        let (tx, rx) = std::sync::mpsc::channel::<EmbedRequest>();
        let join = std::thread::Builder::new()
            .name("llama-embed".into())
            .spawn(move || embed_actor_loop(&model, &rx))
            .map_err(|e| format!("Failed to spawn embedding thread: {e}"))?;
        Ok(Self {
            tx,
            thread: Arc::new(Mutex::new(Some(join))),
        })
    }

    pub(crate) fn is_alive(&self) -> bool {
        let guard = self.thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.as_ref().is_some_and(|handle| !handle.is_finished())
    }

    pub(crate) fn exit_waiter(&self) -> EmbedActorExitWaiter {
        EmbedActorExitWaiter {
            thread: Arc::clone(&self.thread),
        }
    }

    pub(crate) async fn embed_batch(&self, texts: Vec<String>) -> std::result::Result<Vec<Vec<f32>>, String> {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(EmbedRequest { texts, reply: reply_tx })
            .map_err(|_| "Embedding thread is no longer running".to_string())?;
        reply_rx
            .await
            .map_err(|_| "Embedding thread dropped the request".to_string())?
    }
}

pub(crate) struct EmbedActorExitWaiter {
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl EmbedActorExitWaiter {
    pub(crate) fn wait_for_exit(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            {
                let Ok(mut guard) = self.thread.lock() else {
                    return false;
                };
                match guard.as_ref() {
                    None => return true,
                    Some(handle) if handle.is_finished() => {
                        if let Some(handle) = guard.take() {
                            let _ = handle.join();
                        }
                        return true;
                    }
                    Some(_) => {}
                }
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

fn refuse_embed_requests(rx: &Receiver<EmbedRequest>, msg: &str) {
    let Ok(first) = rx.recv() else {
        return;
    };
    let _ = first.reply.send(Err(msg.to_string()));
    while let Ok(req) = rx.try_recv() {
        let _ = req.reply.send(Err(msg.to_string()));
    }
}

fn embed_actor_loop(model: &LlamaModel, rx: &Receiver<EmbedRequest>) {
    // Max context for standard embedding models (nomic-embed-text, e5) is 512 tokens.
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(512))
        .with_embeddings(true);

    let mut ctx = match model.new_context(backend(), ctx_params) {
        Ok(ctx) => ctx,
        Err(e) => {
            let msg = format!("Embedding context creation failed: {e}");
            crate::services::logger::log("error", "ai", format!("llamacpp: {msg}"));
            refuse_embed_requests(rx, &msg);
            return;
        }
    };

    while let Ok(req) = rx.recv() {
        if req.reply.is_closed() {
            continue;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            embed_texts(model, &mut ctx, &req.texts)
        }))
        .unwrap_or_else(|payload| {
            let what = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_string());
            let msg = format!("Embedding panicked: {what}");
            crate::services::logger::log("error", "ai", format!("llamacpp: {msg}"));
            Err(msg)
        });

        let recreate_backend = match &result {
            Err(err) => {
                ctx.clear_kv_cache();
                backend_requires_recreation(err)
            }
            Ok(_) => false,
        };
        let _ = req.reply.send(result);
        if recreate_backend {
            crate::services::logger::log(
                "warn",
                "ai",
                "llamacpp: embedding backend entered an error state; stopping embed actor to recreate context",
            );
            break;
        }
    }
}

fn embed_texts(
    model: &LlamaModel,
    ctx: &mut LlamaContext,
    texts: &[String],
) -> std::result::Result<Vec<Vec<f32>>, String> {
    let mut out = Vec::with_capacity(texts.len());
    for text in texts {
        ctx.clear_kv_cache();
        let tokens = model.vocab().tokenize(text.as_bytes(), true, true);
        if tokens.is_empty() {
            out.push(Vec::new());
            continue;
        }

        // Clamp to the 512-token context window.
        let n = tokens.len().min(511);
        let mut batch = LlamaBatch::new(n, 1);
        for (i, &token) in tokens.iter().take(n).enumerate() {
            // Enable logits for every token so mean pooling works correctly.
            batch
                .add(token, i as i32, &[0], true)
                .map_err(|e| format!("Batch add error: {e}"))?;
        }

        ctx.decode(&mut batch)
            .map_err(|e| decode_failure("Embedding decode failed", e))?;

        let raw = ctx
            .embeddings_seq_ith(0)
            .map_err(|e| format!("Failed to read embeddings: {e}"))?;

        // L2-normalise so cosine similarity == dot product.
        let norm: f32 = raw.iter().map(|x| x * x).sum::<f32>().sqrt();
        let vec: Vec<f32> = if norm > 1e-9 {
            raw.iter().map(|x| x / norm).collect()
        } else {
            raw.to_vec()
        };
        out.push(vec);
    }
    Ok(out)
}
