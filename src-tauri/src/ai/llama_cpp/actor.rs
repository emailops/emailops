// Persistent inference actor — owns one `LlamaContext` and reuses its KV
// cache across requests via longest-common-prefix planning (planner.rs).
//
// WHY A DEDICATED THREAD
// ──────────────────────
// `LlamaContext<'model>` is `!Send` and borrows the model, so it cannot hop
// between `spawn_blocking` workers. A dedicated OS thread owns the
// `Arc<LlamaModel>` plus one fixed-`n_ctx` context for as long as the model
// stays loaded; requests arrive over an mpsc channel and are answered over
// per-request oneshots. Streaming callbacks run on this thread.
//
// KV REUSE — FOUR SEQUENCES
// ─────────────────────────
// `cached_tokens` mirrors exactly the PROMPT tokens materialised in sequence
// 0 (the working prompt prefix). Generation happens on sequence 1 (a copy of
// seq 0), dropped wholesale at the start of the next request. Sequence 2 is a
// never-evicted ANCHOR holding only the invariant system prefix.
//
// Sequence 3 (`AUX_SEQ`) belongs to ONE-SHOT prompts — the query planner's
// instructions, which are the same ~1.5k tokens for every question asked in a
// session. One-shots still run with `cache_prompt: false` and still never
// touch seq 0; the slot only spares them re-processing their own head. It is
// always the first thing evicted when cells run short, from either side:
// `plan_oneshot_cells` gives it up before the chat prefix, and
// `chat_must_evict_aux` drops it before a chat turn would truncate.
//
// Why no partial eviction: each tool round's prompt is a strict extension of
// the previous round's PROMPT, but a NEW conversation's prompt only shares the
// system prefix and then diverges. Rolling back a partially-divergent sequence
// needs a partial KV removal, which llama.cpp does not support for
// hybrid-attention / SWA / recurrent caches (clear_kv_cache_seq returns
// Ok(false)) — a failed rollback forces a full multi-second re-prefill. So we
// never evict mid-sequence; instead, per `plan_cached_prefix`:
//   1. evict all of seq 1 (full-sequence removal always succeeds)
//   2. Extend: prompt purely extends seq 0 → keep it (the tool-round case)
//      RestartFromAnchor: prompt diverges but shares the system prefix → fully
//        evict seq 0, copy the seq-2 anchor back into it (the new-conversation
//        case — reuses the system prefix with no partial eviction)
//      ColdPrefill: even the system prefix diverged (route flip) → full evict
//   3. decode the STABLE prompt suffix on seq 0 (see below)
//   4. (re)seed seq 2 from seq 0's system prefix when it changed
//   5. copy seq 0 → seq 1, decode the volatile tail on seq 1, generate on seq 1
//
// VOLATILE TAIL
// ─────────────
// The rendered prompt ends with a generation header that is NOT stable
// across turns: e.g. Qwen under `enable_thinking=false` appends
// `<think>\n\n</think>\n\n` after `<|im_start|>assistant\n`, but the next
// turn re-renders that assistant slot as a history message (header +
// content, no empty think block). Persisting the tail in seq 0 leaves a
// stale suffix the next turn cannot evict on hybrid caches — collapsing
// reuse to zero. So callers pass `stable_prompt_bytes` (the byte length of
// the prompt rendered with `add_generation_prompt=false`) and the tail past
// the stable boundary is decoded on seq 1 only, after the seq-0 copy.
// The cache lives in RAM only and dies with the actor — it derives from
// email plaintext, so it is never persisted to disk.

use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use llama_cpp_2::{
    context::{params::LlamaContextParams, LlamaContext},
    llama_batch::LlamaBatch,
    model::LlamaModel,
    sampling::LlamaSampler,
    token::LlamaToken,
};

use super::planner::{
    anchor_shares_cells_with_seq0, backend_requires_recreation, chat_must_evict_aux, effective_n_ctx,
    plan_anchor_prefill_split, plan_anchor_seed, plan_auto_n_ctx_cap, plan_aux_prefix, plan_cached_prefix,
    plan_n_ctx_suggestion, plan_oneshot_cells, plan_prompt_budget, plan_sampling, plan_stable_boundary, AuxPrefixPlan,
    OneshotEvict, PrefixPlan, SamplingPlan,
};
use super::runtime::backend;
use crate::ai::utf8_stream::Utf8Stream;

/// Physical batch size. llama.cpp splits submitted batches into ubatch-sized
/// chunks internally; sizing this to n_ctx makes Metal allocate huge per-graph
/// buffers and is a known cause of fatal `llama_decode` failures on Apple
/// Silicon under memory pressure. 512 is llama.cpp's own default.
/// Measured with `make bench-ab` (19/11/2026, qwen3.5-4b, 64 GB M-series):
/// 1024 was within noise on prefill, 2048 was 5% slower on the cold ~8K-token
/// prefix and peaked 0.26 GB higher. Rerun it before changing this value.
const N_UBATCH: u32 = 512;

/// Sequences reserved for one-shot prompt prefixes, on top of the three the
/// chat path uses (working prefix, generation scratch, system anchor).
///
/// One, for the query planner: its ~1.5k-token invariant prefix accounts for
/// 682 ms of its 1161 ms, measured by `oneshot_kv_bench`. The classifier has
/// an invariant prefix too, but its prefill is 2 ms of 587 ms — a slot for it
/// would cost cells and recurrent state to save nothing measurable.
const AUX_SLOTS: u32 = 1;

/// Sequence id of the one-shot prefix slot.
const AUX_SEQ: i32 = 3;

/// Result of one generation pass.
pub(crate) struct GenOutcome {
    /// Generated text (all sampled pieces concatenated).
    pub text: String,
    /// Prompt tokens in the final (possibly tail-truncated) prompt.
    pub prompt_tokens: u32,
    /// Tokens sampled during generation.
    pub gen_tokens: u32,
    /// Generation stopped at its token budget, mid-reply.
    pub truncated: bool,
    /// Wall-clock ms from tokenisation start until the prompt decode finished,
    /// i.e. the latency before the first token can be sampled.
    pub prefill_ms: i64,
    /// Leading prompt tokens served from the KV cache instead of re-decoded.
    pub cached_prompt_tokens: u32,
    /// Which `PrefixPlan` the actor picked for this call. `None` for one-shot
    /// uncached calls (`cache_prompt=false`); cache_prompt=true calls always
    /// populate this. Stable strings for serialisation:
    /// `"Extend"` | `"RestartFromAnchor"` | `"ColdPrefill"`.
    pub prefix_plan: Option<&'static str>,
    /// Token length of the system anchor (seq 2) BEFORE this call ran. Tells
    /// the reasoning trace whether a populated anchor was wiped mid-call
    /// (`prev_sys_cached > 0 && plan == ColdPrefill`).
    pub sys_cached_before: u32,
    /// Token length of the system anchor AFTER this call ran. May differ from
    /// `sys_cached_before` on ColdPrefill (anchor wiped then reseeded) or when
    /// the system prefix grew/shrank.
    pub sys_cached_after: u32,
    /// Token length of the invariant system prefix used for this call (the
    /// `sys_tok` boundary the actor computed from `system_prefix_bytes`).
    /// `0` when the caller didn't pass `system_prefix_bytes` (one-shots).
    pub system_prefix_tokens: u32,
    /// Token boundary up to which seq-0 holds the stable prompt prefix after
    /// this call. Everything past it was decoded on seq 1 only (volatile gen
    /// header).
    pub stable_tokens: u32,
    /// Tokens dropped from the FRONT of the prompt to fit `n_ctx`. Non-zero
    /// when the prompt exceeded the prompt budget (`n_ctx − generation
    /// reserve`). When this fires, the leading bytes of the prompt change
    /// between turns → cache reuse is impossible across truncated rounds,
    /// regardless of whether the rest of the cache logic is healthy. Surface
    /// it in the trace so a user staring at a wall of cold prefills can tell
    /// "out of context" from "actual cache bug".
    pub dropped_front_tokens: u32,
    /// What the one-shot prefix slot did this call — `"Reuse"`, `"Reseed"` or
    /// `"Bypass"`. `None` on the chat path, which does not use it.
    pub aux_plan: Option<&'static str>,
}

/// Streaming callback: receives each generated piece; return `false` to stop.
pub(crate) type OnToken = Box<dyn FnMut(String) -> bool + Send>;

struct GenRequest {
    prompt: String,
    temperature: f32,
    max_tokens: usize,
    /// `false` for one-shot prompts (rewrite/rerank/classification/warmup):
    /// prefill + generate entirely on seq 1, leaving the seq-0 chat-prompt
    /// prefix warm for the next chat turn. Their next prompt never extends
    /// the previous one, so caching them only evicts what IS reusable.
    cache_prompt: bool,
    /// Byte length of the invariant head of a ONE-SHOT prompt (the planner
    /// instructions, a classifier template). Only meaningful with
    /// `cache_prompt: false`: the actor keeps those tokens in a sequence of
    /// their own so the next one-shot sharing that head skips re-processing
    /// it. `None` runs the prompt exactly as before.
    aux_prefix_bytes: Option<usize>,
    /// Byte length of the prompt prefix that is stable across turns (the
    /// render without the generation header). Tokens past it stay out of the
    /// persistent seq-0 cache — see "VOLATILE TAIL" above. `None` caches the
    /// whole prompt.
    stable_prompt_bytes: Option<usize>,
    /// Byte length of the invariant SYSTEM prefix (the system message rendered
    /// alone, with no generation header). Its tokens are pinned on the
    /// never-evicted anchor sequence so a NEW conversation that shares only the
    /// system message can still reuse it. `None` disables anchoring.
    system_prefix_bytes: Option<usize>,
    on_token: Option<OnToken>,
    /// GBNF grammar the reply must follow (`JsonShape::to_gbnf`): tokens
    /// that would leave it are never sampled. `None` samples freely.
    grammar: Option<String>,
    reply: tokio::sync::oneshot::Sender<std::result::Result<GenOutcome, String>>,
}

impl GenRequest {
    /// The caller stopped waiting for this reply (its future was dropped by a
    /// timeout or a cancelled turn), so generating it is wasted work that
    /// holds up the queue.
    fn caller_gone(&self) -> bool {
        self.reply.is_closed()
    }
}

/// Cloneable handle to the actor thread. Dropping every handle closes the
/// channel, which makes the thread exit and release the context + model Arc.
#[derive(Clone)]
pub(crate) struct InferenceActorHandle {
    tx: Sender<GenRequest>,
    /// Join handle for the inference thread, shared across clones.
    ///
    /// Dropping the handles closes the channel but returns immediately — the
    /// thread may still be mid-decode, and it is the thread that owns the
    /// `LlamaContext` and therefore the Metal buffers. On shutdown we must
    /// actually WAIT for it: ggml asserts at process exit that every Metal
    /// residency-set entry has been released
    /// (`ggml_metal_rsets_free`: `GGML_ASSERT([rsets->data count] == 0)`),
    /// and aborts the process if the context outlived us. See
    /// [`InferenceActorHandle::wait_for_exit`].
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
    /// The context window the thread settled on (`0` until it has): the
    /// `chat.n_ctx` setting after the RAM / KV-fit / trained-window clamps.
    n_ctx: Arc<AtomicU32>,
}

impl InferenceActorHandle {
    /// The window this actor runs with, once its thread has computed it.
    pub(crate) fn n_ctx(&self) -> Option<u32> {
        Some(self.n_ctx.load(Ordering::Relaxed)).filter(|n| *n > 0)
    }

    /// Spawn the actor thread for `model`. The context is created lazily on
    /// the thread itself (it cannot be sent across). `n_ctx_override` is the
    /// user's configured context window (`0` = auto); the actor resolves the
    /// effective window via [`effective_n_ctx`] once the model is known.
    pub(crate) fn spawn(model: Arc<LlamaModel>, n_ctx_override: u32) -> std::result::Result<Self, String> {
        let (tx, rx) = std::sync::mpsc::channel::<GenRequest>();
        let n_ctx = Arc::new(AtomicU32::new(0));
        let published = Arc::clone(&n_ctx);
        let join = std::thread::Builder::new()
            .name("llama-inference".into())
            .spawn(move || actor_loop(&model, &rx, n_ctx_override, &published))
            .map_err(|e| format!("Failed to spawn inference thread: {}", e))?;
        Ok(Self {
            tx,
            thread: Arc::new(Mutex::new(Some(join))),
            n_ctx,
        })
    }

    /// Whether the inference thread is still running. A dead thread (a panic
    /// that escaped, a context that could not be created) answers nothing
    /// again, so the runtime spawns a fresh actor instead of reusing it.
    pub(crate) fn is_alive(&self) -> bool {
        let guard = self.thread.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.as_ref().is_some_and(|handle| !handle.is_finished())
    }

    /// A waiter for this actor's thread that outlives the handle itself.
    ///
    /// Shutdown has to drop every `InferenceActorHandle` clone first (that is
    /// what closes the channel and lets the loop return), but it still needs to
    /// join the thread afterwards. Cloning the shared join handle out first
    /// keeps that possible.
    pub(crate) fn exit_waiter(&self) -> ActorExitWaiter {
        ActorExitWaiter {
            thread: Arc::clone(&self.thread),
        }
    }

    /// Run one generation pass on the actor thread. `cache_prompt: false`
    /// keeps the request out of the persistent seq-0 prompt cache (one-shot
    /// prompts that would otherwise clobber the reusable chat prefix).
    pub(crate) async fn generate(
        &self,
        prompt: String,
        temperature: f32,
        max_tokens: usize,
        cache_prompt: bool,
        aux_prefix_bytes: Option<usize>,
        stable_prompt_bytes: Option<usize>,
        system_prefix_bytes: Option<usize>,
        on_token: Option<OnToken>,
        grammar: Option<String>,
    ) -> std::result::Result<GenOutcome, String> {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        self.tx
            .send(GenRequest {
                prompt,
                temperature,
                max_tokens,
                cache_prompt,
                aux_prefix_bytes,
                stable_prompt_bytes,
                system_prefix_bytes,
                on_token,
                grammar,
                reply: reply_tx,
            })
            .map_err(|_| "Inference thread is no longer running".to_string())?;
        reply_rx
            .await
            .map_err(|_| "Inference thread dropped the request".to_string())?
    }
}

/// Waits for an inference thread to finish releasing its `LlamaContext`.
///
/// Held separately from [`InferenceActorHandle`] so shutdown can drop every
/// handle (closing the channel) and *then* wait for the thread to unwind.
pub(crate) struct ActorExitWaiter {
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl ActorExitWaiter {
    /// Block until the inference thread exits, or `timeout` elapses.
    ///
    /// Returns `true` if the thread is confirmed gone — i.e. its
    /// `LlamaContext`, and with it every Metal buffer, has been dropped.
    ///
    /// The timeout matters: a request already in flight keeps decoding until
    /// it finishes, and a long generation can run for many seconds. We would
    /// rather exit with the assert-avoidance backstop than hang the quit, so
    /// callers treat `false` as "give up waiting", not as an error.
    pub(crate) fn wait_for_exit(&self, timeout: std::time::Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            {
                let Ok(mut guard) = self.thread.lock() else {
                    // Poisoned means a previous panic — nothing left to join.
                    return false;
                };
                match guard.as_ref() {
                    // Already joined by an earlier shutdown call.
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

/// Compute the effective context window `actor_loop` will create its
/// `LlamaContext` with for `model` and `n_ctx_override`. Shared with
/// `LlamaCppRuntime::resolve_chat_context_window` so `prewarm_chat` chooses
/// the exact same compact-vs-full system prompt before the actor spawns.
pub(crate) fn compute_model_n_ctx(model: &LlamaModel, n_ctx_override: u32) -> (u32, u32, u64) {
    // KV bytes per token from the model's real geometry (f16 K+V per layer).
    // Hybrid/SWA layers cap their own KV, so this is a safe upper bound.
    let kv_bytes_per_token = {
        let n_head = u64::from(model.n_head().max(1));
        let head_dim = (model.n_embd().max(0) as u64) / n_head;
        u64::from(model.n_layer()) * 2 * u64::from(model.n_head_kv()) * head_dim * 2
    };
    let auto_cap = plan_auto_n_ctx_cap(crate::util::system::total_ram_bytes(), model.size(), kv_bytes_per_token);
    let n_ctx = effective_n_ctx(n_ctx_override, model.n_ctx_train(), auto_cap);
    (n_ctx, auto_cap, kv_bytes_per_token)
}

fn actor_loop(model: &LlamaModel, rx: &Receiver<GenRequest>, n_ctx_override: u32, published_n_ctx: &AtomicU32) {
    let (n_ctx, auto_cap, kv_bytes_per_token) = compute_model_n_ctx(model, n_ctx_override);
    published_n_ctx.store(n_ctx, Ordering::Relaxed);
    crate::services::logger::log(
        "info",
        "ai",
        format!(
            "llamacpp: context window {} tokens (override={}, trained={}, auto_cap={}, kv/token={}B)",
            n_ctx,
            n_ctx_override,
            model.n_ctx_train(),
            auto_cap,
            kv_bytes_per_token,
        ),
    );
    // n_batch = n_ctx so a full-window prompt fits in a single decode call
    // (GGML_ASSERT(n_tokens_all <= cparams.n_batch) trips otherwise). n_ubatch
    // stays pinned at N_UBATCH so a large window doesn't blow up the per-graph
    // Metal buffers — that cap is the real memory mitigation, not n_batch.
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(n_ctx))
        .with_n_batch(n_ctx)
        .with_n_ubatch(n_ctx.min(N_UBATCH))
        // Seq 0 = working prompt prefix, seq 1 = per-request generation,
        // seq 2 = never-evicted system-prefix anchor. Unified buffer: without
        // it llama.cpp splits the n_ctx cell budget per sequence (→
        // NoKvCacheSlot on long prompts). The sequences share cells via
        // tagging, so unified costs nothing.
        .with_n_seq_max(3 + AUX_SLOTS)
        .with_kv_unified(true);

    let mut ctx = match model.new_context(backend(), ctx_params) {
        Ok(ctx) => ctx,
        Err(e) => {
            let msg = format!("Context creation failed: {}", e);
            crate::services::logger::log("error", "ai", format!("llamacpp: {msg}"));
            refuse_requests(rx, &msg);
            return;
        }
    };

    let mut cached_tokens: Vec<LlamaToken> = Vec::new();
    // Token mirror of the seq-2 system-prefix anchor (never evicted except on
    // a route flip that re-renders the system message, or a hard error).
    let mut cached_system: Vec<LlamaToken> = Vec::new();
    // Token mirror of the one-shot prefix slot (seq 3). Dropped before the
    // chat prefix whenever cells run short — chat latency is what the user
    // waits on, and re-seeding this costs one one-shot prefill, not a turn.
    let mut aux_prefix: Vec<LlamaToken> = Vec::new();
    // The "raise your context window" hint fires at most once per actor
    // lifetime — long multi-turn chats truncate every turn once they overflow
    // and repeating the same advice would spam the output panel.
    let mut n_ctx_suggested = false;
    while let Ok(req) = rx.recv() {
        if req.caller_gone() {
            crate::services::logger::log("debug", "ai", "llamacpp: skipped a request its caller abandoned");
            continue;
        }
        let GenRequest {
            prompt,
            temperature,
            max_tokens,
            cache_prompt,
            aux_prefix_bytes,
            stable_prompt_bytes,
            system_prefix_bytes,
            mut on_token,
            grammar,
            reply,
        } = req;
        let result = run_catching_panics(|| {
            generate_with_cache(
                model,
                &mut ctx,
                &mut cached_tokens,
                &mut cached_system,
                &mut aux_prefix,
                &prompt,
                temperature,
                max_tokens,
                cache_prompt,
                aux_prefix_bytes,
                stable_prompt_bytes,
                system_prefix_bytes,
                on_token.as_mut(),
                &mut n_ctx_suggested,
                grammar.as_deref(),
                &|| reply.is_closed(),
            )
        });
        let recreate_backend = match &result {
            Err(err) => {
                // The decode state is unknown after a failure — drop everything so
                // the mirrors never disagree with the real KV contents.
                ctx.clear_kv_cache();
                cached_tokens.clear();
                cached_system.clear();
                aux_prefix.clear();
                backend_requires_recreation(err)
            }
            Ok(_) => false,
        };
        let _ = reply.send(result);
        if recreate_backend {
            crate::services::logger::log(
                "warn",
                "ai",
                "llamacpp: backend entered an error state; stopping actor so the next request recreates the context",
            );
            break;
        }
    }
}

/// Give the request waiting on this actor, and any queued behind it, the
/// reason there is no context. The caller then lets the thread stop:
/// `is_alive` turns false and the next call builds a fresh actor, so a context
/// that failed for a passing reason (memory still being released) recovers
/// without restarting the app.
///
/// The blocking first `recv` is what makes the caller that spawned this actor
/// hear the reason: its request can still be on the way.
fn refuse_requests(rx: &Receiver<GenRequest>, msg: &str) {
    let Ok(first) = rx.recv() else {
        return;
    };
    let _ = first.reply.send(Err(msg.to_string()));
    while let Ok(req) = rx.try_recv() {
        let _ = req.reply.send(Err(msg.to_string()));
    }
}

/// Run one request, turning a panic into that request's error.
///
/// A panic that unwound out of the actor loop killed the thread, and the
/// runtime kept handing out its handle: embedded AI stayed broken until the
/// app restarted. The caller treats the error like any failed pass and resets
/// the KV mirrors.
fn run_catching_panics(
    request: impl FnOnce() -> std::result::Result<GenOutcome, String>,
) -> std::result::Result<GenOutcome, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(request)).unwrap_or_else(|payload| {
        let what = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown panic".to_string());
        let msg = format!("Inference panicked: {what}");
        crate::services::logger::log("error", "ai", format!("llamacpp: {msg}"));
        Err(msg)
    })
}

/// Copy the whole one-shot prefix sequence onto the generation sequence.
///
/// Whole-sequence: a ranged copy would bring the recurrent state from the END
/// of the source sequence on a hybrid model (Qwen 3.5), which is not the state
/// that belongs at the copied position.
fn copy_aux_into_generation(ctx: &mut LlamaContext) -> std::result::Result<(), String> {
    ctx.copy_kv_cache_seq(AUX_SEQ, 1, None, None)
        .map_err(|e| format!("KV aux-seq→generation copy failed: {}", e))
}

/// The raw bytes of `token`'s text, special tokens rendered. A piece can be
/// part of a multi-byte character, so it is decoded by the caller's
/// [`Utf8Stream`], never on its own. `token_to_piece` grows its buffer to the
/// piece's size, and a token llama.cpp writes nothing for is an empty piece.
pub(crate) fn token_bytes(model: &LlamaModel, token: LlamaToken) -> Vec<u8> {
    model.vocab().token_to_piece(token, true, None)
}

/// One generation pass against the persistent context.
///
/// `cached` is the token mirror of the seq-0 (working prompt-prefix) KV
/// contents and `cached_system` the mirror of the seq-2 system anchor; both are
/// updated in lockstep with every successful KV mutation, so they stay accurate
/// even when the pass fails midway (the caller still resets on error for
/// defence in depth).
#[allow(clippy::too_many_arguments)]
fn generate_with_cache(
    model: &LlamaModel,
    ctx: &mut LlamaContext,
    cached: &mut Vec<LlamaToken>,
    cached_system: &mut Vec<LlamaToken>,
    aux_prefix: &mut Vec<LlamaToken>,
    prompt: &str,
    temperature: f32,
    max_tokens: usize,
    cache_prompt: bool,
    aux_prefix_bytes: Option<usize>,
    stable_prompt_bytes: Option<usize>,
    system_prefix_bytes: Option<usize>,
    mut on_token: Option<&mut OnToken>,
    n_ctx_suggested: &mut bool,
    grammar: Option<&str>,
    caller_gone: &dyn Fn() -> bool,
) -> std::result::Result<GenOutcome, String> {
    // Prefill clock starts before tokenisation: everything up to the first
    // sampled token is latency the user perceives as "thinking".
    let t_prefill = std::time::Instant::now();
    // Snapshot the cache mirrors BEFORE any in-call mutation so the kv:
    // log line can show an explicit BEFORE/AFTER transition (the visualizer
    // in `tools/kv_viz/` reads these to render the per-call cache strip).
    let prev_sys_cached = cached_system.len();
    let mut tokens = model.vocab().tokenize(prompt.as_bytes(), true, true);

    if tokens.is_empty() {
        return Ok(GenOutcome {
            text: String::new(),
            prompt_tokens: 0,
            gen_tokens: 0,
            truncated: false,
            prefill_ms: 0,
            cached_prompt_tokens: 0,
            prefix_plan: None,
            sys_cached_before: prev_sys_cached as u32,
            sys_cached_after: prev_sys_cached as u32,
            system_prefix_tokens: 0,
            stable_tokens: 0,
            dropped_front_tokens: 0,
            aux_plan: None,
        });
    }

    let n_ctx = ctx.n_ctx() as usize;

    // Drop the previous request's generation sequence. Full-sequence
    // removals always succeed, including on hybrid/SWA/recurrent caches.
    ctx.clear_kv_cache_seq(Some(1), None, None)
        .map_err(|e| format!("KV generation-seq eviction failed: {}", e))?;

    let max_gen;
    let lcp;
    let stable_tok;
    // Token boundary of the invariant system prefix within `tokens`; 0 disables
    // anchoring for this pass (one-shots, dropped-front prompts, no hint).
    let sys_tok;
    let prefill_seq: i32;
    // Name of the PrefixPlan the actor picked for this call — flows back into
    // the chat reasoning trace so the UI can show "ColdPrefill 🔥 wiped"
    // etc. instead of just a cached-token count. None for cache_prompt=false.
    let plan_name: Option<&'static str>;
    // What the one-shot prefix slot did; None on the chat path.
    let mut aux_plan_name: Option<&'static str> = None;
    // Tokens dropped from the front of the prompt to fit n_ctx (0 if no
    // truncation was needed). Reported back via GenOutcome so the trace can
    // distinguish "cold because of context overflow" from "cold because of
    // anchor / plan failures".
    let mut dropped_front: usize = 0;
    if cache_prompt {
        let budget = plan_prompt_budget(tokens.len(), max_tokens, n_ctx);
        if budget.drop_front > 0 {
            tokens.drain(0..budget.drop_front);
            dropped_front = budget.drop_front;
        }
        max_gen = budget.max_gen;

        // The one-shot prefix slot is given up before the chat turn has to
        // give up anything of its own. The budget above is computed against
        // the FULL window, so a resident one-shot prefix can never push a chat
        // prompt into front truncation.
        if chat_must_evict_aux(tokens.len(), max_gen, n_ctx, aux_prefix.len()) {
            ctx.clear_kv_cache_seq(Some(AUX_SEQ as u32), None, None)
                .map_err(|e| format!("KV aux-seq eviction failed: {}", e))?;
            aux_prefix.clear();
        }

        // Decide the seq-0 strategy WITHOUT any partial mid-sequence eviction
        // (unsupported on hybrid caches): extend the resident prefix, restart
        // from the system anchor, or cold-prefill — see `plan_cached_prefix`.
        let prev_cached = cached.len();
        let plan = plan_cached_prefix(cached, cached_system, &tokens);
        plan_name = Some(match plan {
            PrefixPlan::Extend { .. } => "Extend",
            PrefixPlan::RestartFromAnchor { .. } => "RestartFromAnchor",
            PrefixPlan::ColdPrefill => "ColdPrefill",
        });
        match plan {
            PrefixPlan::Extend { reuse } => {
                // seq 0 already holds [0, reuse); keep it as-is.
                cached.truncate(reuse);
                lcp = reuse;
            }
            PrefixPlan::RestartFromAnchor { reuse } => {
                // Fully evict seq 0 (always succeeds), then rebuild its head by
                // copying the entire system anchor (seq 2) back in —
                // whole-sequence copy preserves recurrent state on hybrid models.
                ctx.clear_kv_cache_seq(Some(0), None, None)
                    .map_err(|e| format!("KV seq-0 eviction failed: {}", e))?;
                ctx.copy_kv_cache_seq(2, 0, None, None)
                    .map_err(|e| format!("KV anchor→seq-0 copy failed: {}", e))?;
                cached.clear();
                cached.extend_from_slice(&cached_system[..reuse]);
                lcp = reuse;
            }
            PrefixPlan::ColdPrefill => {
                ctx.clear_kv_cache_seq(Some(0), None, None)
                    .map_err(|e| format!("KV seq-0 eviction failed: {}", e))?;
                cached.clear();
                lcp = 0;
            }
        }

        // The system anchor (seq 2) shares its cells with seq 0 only while seq 0
        // still holds the system prefix. On a ColdPrefill seq 0 diverges at
        // position 0, so on the unified KV cache the anchor's cells become
        // disjoint and count against n_ctx — a long cold prompt would overflow
        // with NoKvCacheSlot. The anchor is also stale then, so drop it here and
        // let `plan_anchor_seed` reseed it after the fresh prefill.
        if !anchor_shares_cells_with_seq0(plan) {
            ctx.clear_kv_cache_seq(Some(2), None, None)
                .map_err(|e| format!("KV anchor eviction failed: {}", e))?;
            cached_system.clear();
        }

        // Keep the volatile generation-header tail out of the persistent
        // prefix. Token-level boundary: a separate tokenisation of the stable
        // byte prefix absorbs merges at the seam.
        //
        // CRITICAL: also gate on `budget.drop_front == 0`. When the prompt was
        // front-truncated to fit n_ctx, `tokens` no longer starts with BOS —
        // it starts mid-sequence at whatever was at byte-offset
        // `drop_front`. But `&prompt[..b]` still tokenizes with a BOS at
        // position 0 (it sees the ORIGINAL bytes), so plan_stable_boundary's
        // LCP collapses to 0 → stable_tok = 0 → the actor decodes zero
        // tokens on seq 0 and the entire prompt lands on seq 1 (throwaway).
        // After that, cached stays empty, every subsequent round goes cold,
        // and the chat loops forever cold-prefilling — the exact regression
        // reproduced in `reports/bench/kv_personal_20260615_153947.stderr.log`.
        // Pathological prompts that need front-truncation are already
        // sacrificing cache warmth; just decode the whole thing on seq 0.
        stable_tok = match stable_prompt_bytes {
            Some(b) if budget.drop_front == 0 && b < prompt.len() && prompt.is_char_boundary(b) => {
                let stable_tokens = model.vocab().tokenize(&prompt.as_bytes()[..b], true, true);
                plan_stable_boundary(&tokens, &stable_tokens, lcp)
            }
            _ => tokens.len(),
        };
        if budget.drop_front > 0 {
            // Surface the truncation so the chat trace explains the cache
            // regression cleanly (matches the "system prefix not detected
            // this call" hint the FE shows when sys_tok=0).
            crate::services::logger::log(
                "info",
                "ai",
                format!(
                    "llamacpp: prompt front-truncated by {} tokens (orig {} → kept {}, max_tokens={}, n_ctx={}) — \
                     stable boundary disabled, whole prompt decodes on seq 0 (anchor not seeded)",
                    budget.drop_front,
                    budget.drop_front + tokens.len(),
                    tokens.len(),
                    max_tokens,
                    n_ctx,
                ),
            );
            // Actionable follow-up, once per actor lifetime: when the model
            // was trained for a bigger window, tell the user what to raise
            // the Context window setting to (and what it costs in memory).
            if !*n_ctx_suggested {
                let orig_prompt = budget.drop_front + tokens.len();
                if let Some(target) = plan_n_ctx_suggestion(n_ctx, model.n_ctx_train(), orig_prompt, budget.max_gen) {
                    *n_ctx_suggested = true;
                    let n_head = u64::from(model.n_head().max(1));
                    let head_dim = (model.n_embd().max(0) as u64) / n_head;
                    let kv_per_token = u64::from(model.n_layer()) * 2 * u64::from(model.n_head_kv()) * head_dim * 2;
                    let extra_mib = (u64::from(target) - n_ctx as u64) * kv_per_token / (1024 * 1024);
                    crate::services::logger::log(
                        "warn",
                        "ai",
                        format!(
                            "chat prompt ({} tokens) did not fit the {}-token context window and was cut — \
                             answers may miss context and the prompt cache resets each turn. This model supports \
                             up to {} tokens: consider raising \"Context window\" to {} in Settings → AI \
                             (~{} MiB more memory).",
                            orig_prompt,
                            n_ctx,
                            model.n_ctx_train(),
                            target,
                            extra_mib,
                        ),
                    );
                }
            }
        }

        // Token boundary of the system prefix (for anchor seeding). Only when
        // the prompt was not tail-truncated (byte offsets would misalign) and
        // never past the stable region we actually decode on seq 0.
        sys_tok = match system_prefix_bytes {
            Some(b) if budget.drop_front == 0 && b <= prompt.len() && prompt.is_char_boundary(b) => {
                let sys_tokens = model.vocab().tokenize(&prompt.as_bytes()[..b], true, true);
                plan_stable_boundary(&tokens, &sys_tokens, 0).min(stable_tok)
            }
            _ => 0,
        };
        // Positions only — never token contents (derived from email plaintext).
        crate::services::logger::log(
            "info",
            "ai",
            format!(
                "llamacpp kv: cached={} sys_cached_before={} sys_cached={} prompt={} lcp={} stable={} sys={} plan={:?}",
                prev_cached,
                prev_sys_cached,
                cached_system.len(),
                tokens.len(),
                lcp,
                stable_tok,
                sys_tok,
                plan
            ),
        );
        prefill_seq = 0;
    } else {
        // One-shot request: keep the seq-0 chat prefix warm and run this
        // prompt entirely on the throwaway generation sequence. Resolve the
        // auxiliary prefix boundary first so `plan_oneshot_cells` knows how
        // many cells will be shared via cell-tagging (`Reuse`) instead of
        // double-counting `aux_prefix.len() + tokens.len()`.
        let prelim_aux_tok = match aux_prefix_bytes {
            Some(b) if b < prompt.len() && prompt.is_char_boundary(b) => {
                let prefix_tokens = model.vocab().tokenize(&prompt.as_bytes()[..b], true, true);
                plan_stable_boundary(&tokens, &prefix_tokens, 0)
            }
            _ => 0,
        };
        let aux_shared = match plan_aux_prefix(aux_prefix, &tokens, prelim_aux_tok, n_ctx as u32) {
            AuxPrefixPlan::Reuse { reuse } => reuse,
            _ => 0,
        };
        let plan = plan_oneshot_cells(
            tokens.len(),
            max_tokens,
            n_ctx,
            cached.len(),
            aux_prefix.len(),
            aux_shared,
        );
        crate::services::logger::log(
            "info",
            "ai",
            format!(
                "llamacpp kv: uncached prompt={} resident={} aux={} sys_cached={} evict={:?}",
                tokens.len(),
                cached.len(),
                aux_prefix.len(),
                prev_sys_cached,
                plan.evict
            ),
        );
        match plan.evict {
            OneshotEvict::Nothing => {}
            OneshotEvict::Aux => {
                // The one-shot prefix is the cheapest thing in the cache to
                // rebuild, so it goes before the chat prefix does.
                ctx.clear_kv_cache_seq(Some(AUX_SEQ as u32), None, None)
                    .map_err(|e| format!("KV aux-seq eviction failed: {}", e))?;
                aux_prefix.clear();
            }
            OneshotEvict::Everything => {
                // Full clear frees the anchor's and the aux slot's cells too;
                // drop every mirror so none disagrees with the real KV. The
                // next chat turn reseeds the anchor (correctness beats keeping
                // it warm).
                ctx.clear_kv_cache();
                cached.clear();
                cached_system.clear();
                aux_prefix.clear();
            }
        }
        if plan.budget.drop_front > 0 {
            tokens.drain(0..plan.budget.drop_front);
            dropped_front = plan.budget.drop_front;
        }
        max_gen = plan.budget.max_gen;
        stable_tok = tokens.len();
        sys_tok = 0;
        prefill_seq = 1;
        plan_name = None;

        // Reuse the boundary computed above unless front truncation shifted
        // token positions (in which case the aux prefix no longer aligns).
        let aux_tok = if dropped_front == 0 { prelim_aux_tok } else { 0 };

        let aux_plan = plan_aux_prefix(aux_prefix, &tokens, aux_tok, n_ctx as u32);
        aux_plan_name = Some(match aux_plan {
            AuxPrefixPlan::Reuse { .. } => "Reuse",
            AuxPrefixPlan::Reseed { .. } => "Reseed",
            AuxPrefixPlan::Bypass => "Bypass",
        });
        lcp = match aux_plan {
            AuxPrefixPlan::Bypass => 0,
            AuxPrefixPlan::Reseed { prefix_len } => {
                // Re-seed the slot from scratch: whole-sequence eviction only,
                // which every cache type supports.
                ctx.clear_kv_cache_seq(Some(AUX_SEQ as u32), None, None)
                    .map_err(|e| format!("KV aux-seq eviction failed: {}", e))?;
                aux_prefix.clear();
                let mut seed = LlamaBatch::new(prefix_len, 1);
                for (pos, &token) in tokens[..prefix_len].iter().enumerate() {
                    seed.add(token, pos as i32, &[AUX_SEQ], false)
                        .map_err(|e| format!("Batch add error during aux prefill: {}", e))?;
                }
                ctx.decode(&mut seed)
                    .map_err(|e| super::runtime::decode_failure("Aux-prefix decode failed", e))?;
                aux_prefix.extend_from_slice(&tokens[..prefix_len]);
                copy_aux_into_generation(ctx)?;
                prefix_len
            }
            AuxPrefixPlan::Reuse { reuse } => {
                copy_aux_into_generation(ctx)?;
                reuse
            }
        };
    }
    let n_prompt = tokens.len();

    // Decode the non-reused STABLE suffix on the prefill sequence. When
    // `seq 2` (the system anchor) needs reseeding on the chat path, split the
    // decode at `sys_tok` so we snapshot `seq 0 -> seq 2` via a whole-sequence
    // copy BEFORE decoding conversation-specific tokens past `sys_tok`. That
    // keeps recurrent/SSM state on hybrid models (Qwen 3.5/3.6) exact.
    let anchor_seed = if cache_prompt && sys_tok > 0 {
        Some(plan_anchor_seed(cached_system, &tokens, sys_tok))
    } else {
        None
    };
    let split = plan_anchor_prefill_split(
        lcp,
        anchor_seed.as_ref().map(|s| s.sys_len).unwrap_or(0),
        stable_tok,
        anchor_seed.as_ref().is_some_and(|s| s.reseed),
    );
    let mut batch = LlamaBatch::new(n_prompt - lcp, 1);
    let decode_range = |ctx: &mut LlamaContext,
                        batch: &mut LlamaBatch,
                        range: std::ops::Range<usize>,
                        seq: i32,
                        label: &str|
     -> std::result::Result<(), String> {
        if range.is_empty() {
            return Ok(());
        }
        for pos in range {
            batch
                .add(tokens[pos], pos as i32, &[seq], pos == n_prompt - 1)
                .map_err(|e| format!("Batch add error during {label}: {}", e))?;
        }
        ctx.decode(batch)
            .map_err(|e| super::runtime::decode_failure(&format!("{label} decode failed"), e))?;
        batch.clear();
        Ok(())
    };

    decode_range(ctx, &mut batch, split.head.clone(), prefill_seq, "Prefill")?;
    if cache_prompt {
        cached.extend_from_slice(&tokens[split.head.clone()]);

        if split.snapshot_anchor {
            // `seq 0` now ends at `sys_tok` in both attention KV and recurrent
            // state: whole-sequence copy snapshots both cleanly onto `seq 2`.
            let sys_len = split.head.end;
            ctx.clear_kv_cache_seq(Some(2), None, None)
                .map_err(|e| format!("KV anchor eviction failed: {}", e))?;
            ctx.copy_kv_cache_seq(0, 2, None, None)
                .map_err(|e| format!("KV seq-0→anchor copy failed: {}", e))?;
            cached_system.clear();
            cached_system.extend_from_slice(&tokens[..sys_len]);
        }

        decode_range(ctx, &mut batch, split.tail.clone(), prefill_seq, "Prefill suffix")?;
        cached.extend_from_slice(&tokens[split.tail.clone()]);

        // Generate on a copy so sampled tokens never pollute the seq-0 prompt
        // prefix (KV cells are shared via tagging; only recurrent state, if
        // any, is physically copied).
        ctx.copy_kv_cache_seq(0, 1, None, None)
            .map_err(|e| format!("KV seq copy failed: {}", e))?;
        // Volatile tail (generation header): decoded on seq 1 only, so the
        // persistent seq-0 prefix ends at a boundary the next turn extends.
        decode_range(ctx, &mut batch, stable_tok..n_prompt, 1, "Tail prefill")?;
    }
    let prefill_ms = t_prefill.elapsed().as_millis() as i64;

    // Sampler chain: [grammar →] greedy (temp <= 0) OR grounded nucleus
    // (top_k → top_p → min_p → temp → dist). A grammar masks every token that
    // would leave it, so the reply always parses; one llama.cpp rejects fails
    // the call rather than silently sampling freely.
    let mut chain = Vec::with_capacity(6);
    if let Some(grammar) = grammar {
        chain.push(
            LlamaSampler::grammar(model, grammar, "root")
                .map_err(|e| format!("The reply grammar was rejected: {e}"))?,
        );
    }
    match plan_sampling(temperature) {
        SamplingPlan::Greedy => {
            chain.push(LlamaSampler::greedy());
        }
        SamplingPlan::Nucleus {
            top_k,
            top_p,
            min_p,
            temperature,
        } => {
            chain.push(LlamaSampler::top_k(top_k));
            chain.push(LlamaSampler::top_p(top_p, 1));
            chain.push(LlamaSampler::min_p(min_p, 1));
            chain.push(LlamaSampler::temp(temperature));
            chain.push(LlamaSampler::dist(u32::MAX)); // LLAMA_DEFAULT_SEED
        }
    }
    let mut sampler = LlamaSampler::chain_simple(chain);

    let mut output = String::new();
    // One decoder for the whole reply: a character split across tokens is
    // emitted once its last byte arrives.
    let mut utf8 = Utf8Stream::new();
    let mut n_gen = 0u32;
    // Set when the model ends the reply itself or the caller stops it.
    let mut ended = false;

    for i in 0..max_gen {
        // Nobody is waiting for the rest of this reply: stop, so the next
        // request is not stuck behind it.
        if caller_gone() {
            ended = true;
            break;
        }
        // `sample` already accepts the token into every sampler of the chain
        // (`llama_sampler_sample` → `llama_sampler_accept`). Accepting it again
        // is a no-op for temperature and distribution but advances a grammar
        // twice, which corrupts it and makes llama.cpp throw.
        let token = sampler.sample(ctx, -1);

        if model.vocab().is_eog(token) {
            ended = true;
            break;
        }

        let piece = utf8.push(&token_bytes(model, token));

        n_gen += 1;
        output.push_str(&piece);

        if let Some(ref mut cb) = on_token {
            if !cb(piece) {
                ended = true;
                break; // caller requested early stop
            }
        }

        batch
            .add(token, (n_prompt + i) as i32, &[1], true)
            .map_err(|e| format!("Batch add error during generation: {}", e))?;
        ctx.decode(&mut batch)
            .map_err(|e| super::runtime::decode_failure("Decode failed during generation", e))?;
        batch.clear();
        // Sampled tokens land only in seq 1 — `cached` stays prompt-only.
    }
    // A character the reply never completed.
    let unfinished = utf8.finish();
    if !unfinished.is_empty() {
        output.push_str(&unfinished);
        if let Some(ref mut cb) = on_token {
            cb(unfinished);
        }
    }

    Ok(GenOutcome {
        text: output,
        prompt_tokens: n_prompt as u32,
        gen_tokens: n_gen,
        truncated: super::planner::ran_out_of_budget(ended, n_gen, max_gen as u32),
        prefill_ms,
        cached_prompt_tokens: lcp as u32,
        prefix_plan: plan_name,
        sys_cached_before: prev_sys_cached as u32,
        sys_cached_after: cached_system.len() as u32,
        system_prefix_tokens: sys_tok as u32,
        stable_tokens: stable_tok as u32,
        dropped_front_tokens: dropped_front as u32,
        aux_plan: aux_plan_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A handle wired to a channel the test reads, with no inference thread.
    fn detached_handle() -> (InferenceActorHandle, Receiver<GenRequest>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = InferenceActorHandle {
            tx,
            thread: Arc::new(Mutex::new(None)),
            n_ctx: Arc::new(AtomicU32::new(0)),
        };
        (handle, rx)
    }

    /// A caller that stops waiting (a timeout, a cancelled turn) drops its
    /// `generate` future; the actor must see that, so it skips a queued request
    /// and stops decoding one in flight instead of running it to `max_tokens`.
    #[tokio::test]
    async fn the_actor_sees_a_caller_that_stopped_waiting() {
        let (handle, rx) = detached_handle();
        let mut call = Box::pin(handle.generate("p".into(), 0.0, 8, false, None, None, None, None, None));
        // Drive the call until it is parked on the reply.
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut call)
            .await
            .is_err());
        let request = rx.try_recv().expect("the request was queued");
        assert!(!request.caller_gone(), "the caller is still waiting");

        drop(call);

        assert!(request.caller_gone());
    }

    fn handle_on_thread(body: impl FnOnce() + Send + 'static) -> InferenceActorHandle {
        let (tx, _rx) = std::sync::mpsc::channel();
        InferenceActorHandle {
            tx,
            thread: Arc::new(Mutex::new(Some(std::thread::spawn(body)))),
            n_ctx: Arc::new(AtomicU32::new(0)),
        }
    }

    /// A handle whose thread died (a panic that escaped) must not be handed
    /// out again: every call through it fails until the app restarts.
    #[test]
    fn a_handle_whose_thread_exited_is_not_alive() {
        let handle = handle_on_thread(|| {});
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while handle.is_alive() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!handle.is_alive());
    }

    #[test]
    fn a_handle_whose_thread_runs_is_alive() {
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let handle = handle_on_thread(move || {
            let _ = stop_rx.recv();
        });
        assert!(handle.is_alive());
        drop(stop_tx);
    }

    /// A context that could not be created tells the caller why, then the
    /// thread stops. Staying alive to refuse requests kept the handle looking
    /// healthy, so every later call failed until the app restarted.
    #[tokio::test]
    async fn a_context_failure_answers_the_caller_and_stops_the_thread() {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = InferenceActorHandle {
            tx,
            thread: Arc::new(Mutex::new(Some(std::thread::spawn(move || {
                refuse_requests(&rx, "out of memory");
            })))),
            n_ctx: Arc::new(AtomicU32::new(0)),
        };

        let reply = Box::pin(handle.generate("p".into(), 0.0, 8, false, None, None, None, None, None)).await;

        assert_eq!(reply.err().as_deref(), Some("out of memory"));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while handle.is_alive() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!handle.is_alive(), "the runtime would keep handing out this actor");
    }

    /// A panic inside one request becomes that request's error; the thread,
    /// and with it the loaded model, keeps serving the next one.
    #[test]
    fn a_panicking_request_becomes_an_error() {
        let result = run_catching_panics(|| panic!("decoder blew up"));
        match result {
            Err(msg) => assert!(msg.contains("decoder blew up"), "{msg}"),
            Ok(_) => panic!("a panic must not look like success"),
        }
    }
}
