// Pure planning functions for KV-prefix reuse (no I/O).
//
// The inference actor is the thin executor that applies these plans against
// the real `LlamaContext`; everything decision-shaped lives here so it can be
// unit-tested exhaustively without loading a model.

use llama_cpp_2::token::LlamaToken;

/// Generation headroom (in tokens) that is always preserved inside the context
/// window before the prompt gets tail-truncated. Cutting the prompt shifts
/// every following token to a new position, which invalidates the whole KV
/// prefix — so we prefer shrinking the generation budget down to this floor
/// over cutting the prompt.
pub(crate) const GEN_RESERVE_TOKENS: usize = 1024;

/// Lower bound on the context window. A window below this leaves no room for a
/// useful RAG prompt + generation reserve, so we floor every model (and every
/// user override) here.
pub(crate) const N_CTX_FLOOR: u32 = 1024;

/// Default upper bound on the context window when the user has NOT set an
/// explicit override. Even on models trained for 32k+ tokens, prompt-eval time
/// on M1 CPU/Metal scales roughly linearly with the number of attended tokens,
/// and the KV allocation scales with n_ctx — 8k is plenty for the RAG chat
/// pipeline and keeps the resident cache bounded by default. A user who needs
/// more can override it up to the model's own trained context (see
/// [`effective_n_ctx`]); this is only the auto/default ceiling, not a hard cap.
pub(crate) const DEFAULT_N_CTX_CAP: u32 = 8192;

/// RAM-aware cap for the AUTOMATIC context window (`override_ctx == 0`).
///
/// Starts from the machine's RAM tier (`util::system::auto_n_ctx_tier`:
/// 8192 / 16384 / 32768, hard-capped at 32k — larger windows stay opt-in via
/// the `chat.n_ctx` preference) and shrinks it when the KV buffer for the
/// tier would not fit next to the model weights inside the GPU working set
/// (~2/3 of unified RAM on Apple Silicon, minus ~1.5 GiB of compute/embed/app
/// overhead). Never returns below [`DEFAULT_N_CTX_CAP`] — if even that KV
/// buffer doesn't fit, behaviour degrades exactly like today's fixed default.
///
/// `kv_bytes_per_token == 0` (unknown model geometry) skips the fit check.
pub(crate) fn plan_auto_n_ctx_cap(total_ram_bytes: Option<u64>, model_bytes: u64, kv_bytes_per_token: u64) -> u32 {
    let tier = crate::util::system::auto_n_ctx_tier(total_ram_bytes);
    let Some(ram) = total_ram_bytes else {
        return tier;
    };
    if kv_bytes_per_token == 0 {
        return tier;
    }
    // GPU working set ≈ 2/3 of unified RAM on Apple Silicon; reserve ~1.5 GiB
    // for compute graphs, the embed model, and the app itself.
    const OVERHEAD_BYTES: u64 = 3 * 1024 * 1024 * 1024 / 2;
    let usable = ram / 3 * 2;
    let kv_budget = usable.saturating_sub(model_bytes).saturating_sub(OVERHEAD_BYTES);
    // Round DOWN to a 1024 boundary so the allocation stays inside the budget.
    let fits = u32::try_from(kv_budget / kv_bytes_per_token).unwrap_or(u32::MAX) / 1024 * 1024;
    // Never sink below the historical fixed default: if even 8k of KV doesn't
    // fit next to the weights, the model is oversized for the machine anyway
    // and a smaller window would only cripple prompts further.
    tier.min(fits).max(DEFAULT_N_CTX_CAP)
}

/// When a prompt had to be front-truncated, work out the context window worth
/// suggesting to the user: the smallest 1024-multiple that would have fit
/// `orig_prompt_tokens + reserve`. Returns `None` when there is nothing
/// actionable — the target isn't larger than the current window, or the model
/// wasn't trained for it (raising past `n_ctx_train` degrades quality).
pub(crate) fn plan_n_ctx_suggestion(
    n_ctx: usize,
    n_ctx_train: u32,
    orig_prompt_tokens: usize,
    reserve: usize,
) -> Option<u32> {
    let needed = orig_prompt_tokens.checked_add(reserve)?;
    if needed <= n_ctx {
        return None; // fits already — the truncation had another cause
    }
    let target = u32::try_from(needed.div_ceil(1024).checked_mul(1024)?).ok()?;
    if target > n_ctx_train {
        return None; // raising past the trained context degrades quality
    }
    Some(target)
}

/// Resolve the context window the actor should create its `LlamaContext` with.
///
/// - `override_ctx == 0` (unset / "auto"): the model's trained context clamped
///   into `[N_CTX_FLOOR, auto_cap]`, where `auto_cap` comes from
///   [`plan_auto_n_ctx_cap`] (RAM-aware, ≥ [`DEFAULT_N_CTX_CAP`], ≤ 32k).
/// - `override_ctx > 0` honours the user's explicit choice, clamped into
///   `[N_CTX_FLOOR, n_ctx_train]` — it may exceed `auto_cap`, but never the
///   window the model was actually trained for (going past that degrades
///   quality via RoPE over-extension and wastes KV memory).
pub(crate) fn effective_n_ctx(override_ctx: u32, n_ctx_train: u32, auto_cap: u32) -> u32 {
    // The model's own ceiling can never go below the floor, even for a model
    // reporting a tiny trained context — the floor wins so the context is
    // always usable.
    let model_cap = n_ctx_train.max(N_CTX_FLOOR);
    if override_ctx == 0 {
        n_ctx_train.clamp(N_CTX_FLOOR, auto_cap.max(N_CTX_FLOOR))
    } else {
        override_ctx.clamp(N_CTX_FLOOR, model_cap)
    }
}

/// How many leading tokens of `new` can reuse KV entries computed for
/// `cached` (the token sequence currently materialised in the context).
///
/// Returns the longest common prefix, capped at `new.len() - 1` so at least
/// one token is always decoded — llama.cpp needs a fresh decode to produce
/// logits for sampling the first generated token.
pub(crate) fn plan_prefix_reuse(cached: &[LlamaToken], new: &[LlamaToken]) -> usize {
    if new.is_empty() {
        return 0;
    }
    let lcp = cached.iter().zip(new.iter()).take_while(|(a, b)| a == b).count();
    lcp.min(new.len() - 1)
}

/// How many leading tokens of `full` (the rendered prompt) are STABLE — i.e.
/// will re-appear verbatim at the same positions in the next turn's prompt —
/// and may therefore be persisted in the seq-0 prompt cache.
///
/// `stable` is the tokenisation of the prompt rendered WITHOUT the generation
/// header (`add_generation_prompt=false`). The header tail (e.g. Qwen's
/// `<|im_start|>assistant\n<think>\n\n</think>\n\n` under
/// `enable_thinking=false`) is re-rendered as the assistant HISTORY message in
/// the next turn, so caching it leaves a stale suffix that hybrid-attention
/// caches cannot partially evict — which collapses reuse to zero.
///
/// Token-level LCP (not byte length) absorbs tokenisation merges at the seam.
/// The result never drops below `lcp` (those positions already match the
/// resident cache) and never exceeds `full.len()`.
pub(crate) fn plan_stable_boundary(full: &[LlamaToken], stable: &[LlamaToken], lcp: usize) -> usize {
    let common = full.iter().zip(stable.iter()).take_while(|(a, b)| a == b).count();
    common.max(lcp).min(full.len())
}

/// What to do with the working prompt sequence (seq 0) for a `cache_prompt`
/// request, given its current token mirror, the system-anchor mirror (seq 2),
/// and the new prompt's tokens. The anchor lets a DIVERGING prompt still reuse
/// the invariant system prefix without a partial mid-sequence eviction (which
/// hybrid-attention caches reject) — we fully evict seq 0 and rebuild its head
/// by copying the anchor, then decode only the divergent suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrefixPlan {
    /// `new` purely extends the resident seq-0 prefix: keep seq 0, decode
    /// tokens `[reuse..]` on it. No eviction (the within-conversation case).
    Extend { reuse: usize },
    /// `new` diverges from seq 0 but the system anchor (seq 2) is a prefix of
    /// it: fully evict seq 0, copy the anchor back into seq 0, then decode
    /// `[reuse..]`. `reuse` == the anchor length (the new-conversation case).
    RestartFromAnchor { reuse: usize },
    /// No reuse possible (anchor absent or itself diverged): full re-prefill.
    ColdPrefill,
}

/// Decide the seq-0 strategy for a `cache_prompt` request.
///
/// Pure extension wins first (it reuses the MOST, including within-turn
/// history); only on divergence do we fall back to the system anchor, and only
/// to a cold prefill when even the anchor's system prefix no longer matches
/// (e.g. a route flip that re-renders the system message).
pub(crate) fn plan_cached_prefix(
    cached: &[LlamaToken],
    cached_system: &[LlamaToken],
    new: &[LlamaToken],
) -> PrefixPlan {
    let reuse = plan_prefix_reuse(cached, new);
    if reuse == cached.len() {
        // All resident seq-0 tokens matched and at least one new token remains
        // to decode (the cap guarantees the latter) — a pure suffix-append.
        return PrefixPlan::Extend { reuse };
    }
    let anchor = plan_prefix_reuse(cached_system, new);
    if !cached_system.is_empty() && anchor == cached_system.len() {
        return PrefixPlan::RestartFromAnchor { reuse: anchor };
    }
    PrefixPlan::ColdPrefill
}

/// Whether applying `plan` to seq 0 leaves the system anchor (seq 2) sharing its
/// cells with seq 0. The anchor overlaps seq 0 only while seq 0 still holds the
/// system prefix: `Extend` keeps it, `RestartFromAnchor` rebuilds from it. On
/// `ColdPrefill` seq 0 is re-prefilled with content that diverges at position 0,
/// so on a unified KV cache the anchor's cells become DISJOINT and count against
/// `n_ctx` — a long cold prompt then overflows with `NoKvCacheSlot`. The anchor
/// is also stale in that case (the system prefix itself diverged), so the actor
/// drops it before the cold prefill and reseeds it afterwards.
pub(crate) fn anchor_shares_cells_with_seq0(plan: PrefixPlan) -> bool {
    !matches!(plan, PrefixPlan::ColdPrefill)
}

/// Whether the seq-2 system anchor must be (re)seeded for this prompt, and the
/// token length of the system prefix it should hold.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AnchorSeed {
    /// Copy the system prefix `[0, sys_len)` from seq 0 onto seq 2. `false`
    /// when the anchor already holds exactly this system prefix.
    pub reseed: bool,
    /// Token length of the system prefix (clamped to the prompt length).
    pub sys_len: usize,
}

/// Plan system-anchor maintenance: reseed when the anchor is empty or holds a
/// different system prefix than the current prompt (the route-flip case), so
/// the never-evicted anchor always mirrors the live system message.
pub(crate) fn plan_anchor_seed(cached_system: &[LlamaToken], new: &[LlamaToken], sys_len: usize) -> AnchorSeed {
    let sys_len = sys_len.min(new.len());
    let matches = cached_system.len() == sys_len
        && cached_system.iter().zip(new.iter()).take_while(|(a, b)| a == b).count() == sys_len;
    AnchorSeed {
        reseed: !matches,
        sys_len,
    }
}

/// How to split the stable-suffix prefill on `seq 0` so the system anchor
/// (`seq 2`) is snapshotted via a **whole-sequence** copy when `seq 0` ends
/// at `sys_tok`.
///
/// On hybrid attention + recurrent/SSM models (Qwen 3.5 / Qwen 3.6
/// GatedDeltaNet), a ranged `copy_kv_cache_seq(0, 2, None, Some(sys_tok))`
/// run *after* decoding past `sys_tok` copies the recurrent state from the
/// END of `seq 0` (conversation 1's emails), poisoning future conversations
/// that restart from `seq 2`. Decoding `head` first, copying the whole
/// sequence while `seq 0` is at `sys_tok`, and then decoding `tail` keeps
/// both attention KV and recurrent state exact at zero extra token cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnchorPrefillSplit {
    /// Tokens to decode on `seq 0` before snapshotting `seq 2`.
    pub head: std::ops::Range<usize>,
    /// When true, `seq 0` ends at `sys_tok` after `head` decodes — clear
    /// `seq 2` and copy `seq 0 -> seq 2` whole-sequence.
    pub snapshot_anchor: bool,
    /// Remaining stable tokens to decode on `seq 0` after the snapshot.
    pub tail: std::ops::Range<usize>,
}

/// Plan the two-phase stable prefill around `sys_tok`.
///
/// If `lcp > sys_tok`, `seq 0` has already decoded past `sys_tok` on an
/// earlier pass, so its recurrent state no longer represents position
/// `sys_tok` — skip snapshotting rather than poisoning `seq 2`.
pub(crate) fn plan_anchor_prefill_split(
    lcp: usize,
    sys_tok: usize,
    stable_tok: usize,
    reseed: bool,
) -> AnchorPrefillSplit {
    let split_at = sys_tok.min(stable_tok);
    if reseed && split_at > 0 && lcp <= split_at {
        AnchorPrefillSplit {
            head: lcp..split_at,
            snapshot_anchor: true,
            tail: split_at..stable_tok,
        }
    } else {
        AnchorPrefillSplit {
            head: lcp..stable_tok,
            snapshot_anchor: false,
            tail: stable_tok..stable_tok,
        }
    }
}

/// Sampling chain configuration for embedded `llama.cpp` generation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum SamplingPlan {
    /// Deterministic argmax (used for `temperature <= 0.0`, e.g. tool rounds
    /// and query planning).
    Greedy,
    /// Grounded nucleus sampling with tail truncation (`top_k` → `top_p` →
    /// `min_p` → `temp` → `dist`) matching the grounded defaults used by the
    /// Ollama and OpenRouter backends.
    Nucleus {
        top_k: i32,
        top_p: f32,
        min_p: f32,
        temperature: f32,
    },
}

/// Choose the sampler chain for a requested `temperature`.
pub(crate) fn plan_sampling(temperature: f32) -> SamplingPlan {
    if temperature <= 0.0 {
        SamplingPlan::Greedy
    } else {
        SamplingPlan::Nucleus {
            top_k: 40,
            top_p: 0.9,
            min_p: 0.05,
            temperature,
        }
    }
}

/// Whether a generation error left the underlying ggml backend (e.g. Metal
/// command queue after an OOM) in a permanently poisoned state that cannot be
/// cleared with `clear_kv_cache()`.
///
/// When `true`, the inference actor exits after replying so its `LlamaContext`
/// is dropped and the next request spawns a fresh actor with a healthy backend
/// instead of failing every subsequent turn until restart.
pub(crate) fn backend_requires_recreation(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("recreate the backend")
        || lower.contains("backend is in error state")
        || lower.contains("outofmemory")
        || lower.contains("insufficient memory")
        || lower.contains("decode error -3")
}

/// How to fit a prompt plus generation into a fixed `n_ctx` window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PromptBudget {
    /// Tokens to drop from the FRONT of the prompt (tail bias: keep the most
    /// recent content). 0 in the common case — see `GEN_RESERVE_TOKENS`.
    pub drop_front: usize,
    /// Effective generation budget after fitting the prompt.
    pub max_gen: usize,
}

/// Plan the prompt/generation split for a fixed context window.
///
/// Priority order: (1) keep the full prompt and the full `max_tokens` if both
/// fit; (2) keep the full prompt and shrink generation, but never below
/// `min(max_tokens, GEN_RESERVE_TOKENS)`; (3) only then tail-truncate the
/// prompt (which sacrifices KV-prefix reuse for that call).
pub(crate) fn plan_prompt_budget(prompt_len: usize, max_tokens: usize, n_ctx: usize) -> PromptBudget {
    if prompt_len + max_tokens <= n_ctx {
        return PromptBudget {
            drop_front: 0,
            max_gen: max_tokens,
        };
    }
    // The reserve never exceeds half the window, so a small n_ctx still keeps
    // most of the prompt instead of truncating it to make room for headroom.
    let reserve = max_tokens.min(GEN_RESERVE_TOKENS).min(n_ctx / 2).max(1);
    if prompt_len + reserve <= n_ctx {
        return PromptBudget {
            drop_front: 0,
            max_gen: n_ctx - prompt_len,
        };
    }
    let keep = n_ctx - reserve;
    PromptBudget {
        drop_front: prompt_len - keep,
        max_gen: reserve,
    }
}

/// How to fit an UNCACHED (one-shot) prompt next to the resident seq-0
/// prompt prefix, which we want to keep warm for the next chat turn.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UncachedPlan {
    /// Evict the resident seq-0 prefix first. Only when the one-shot prompt
    /// cannot fit in the cells left over — correctness beats cache warmth.
    pub evict_resident: bool,
    /// Prompt/generation split for the cell budget that remains.
    pub budget: PromptBudget,
}

/// Plan a one-shot (non-cached) request: keep the resident seq-0 prefix if
/// the prompt + a generation reserve fit in the remaining cells, otherwise
/// sacrifice the resident prefix and plan against the full window.
pub(crate) fn plan_uncached_budget(
    prompt_len: usize,
    max_tokens: usize,
    n_ctx: usize,
    resident: usize,
) -> UncachedPlan {
    let avail = n_ctx.saturating_sub(resident);
    let beside = plan_prompt_budget(prompt_len, max_tokens, avail.max(1));
    if avail > 0 && beside.drop_front == 0 {
        return UncachedPlan {
            evict_resident: false,
            budget: beside,
        };
    }
    UncachedPlan {
        evict_resident: true,
        budget: plan_prompt_budget(prompt_len, max_tokens, n_ctx),
    }
}

/// Smallest context window that can hold a second resident prefix beside the
/// chat one. Below this the cells simply are not there — an 8192 window
/// already front-truncates a full chat prompt (see `oneshot_kv_bench`).
const AUX_MIN_N_CTX: u32 = 16384;

/// A prefix shorter than this is cheaper to re-decode than to keep resident.
const AUX_MIN_PREFIX_TOKENS: usize = 64;

/// How far the resident mirror may fall short of the requested boundary and
/// still count as covering it. The prefix/suffix split is made on bytes, and
/// the tokeniser merges across the seam, so the boundary moves by a token or
/// two between prompts that share the same prefix text.
const AUX_BOUNDARY_SLACK: usize = 4;

/// What to do with the auxiliary one-shot prefix sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuxPrefixPlan {
    /// The slot already holds a prefix of this prompt: copy it into the
    /// generation sequence and decode only what follows.
    Reuse { reuse: usize },
    /// Decode `prefix_len` tokens into the slot first, then proceed as above.
    Reseed { prefix_len: usize },
    /// Don't use the slot for this call.
    Bypass,
}

/// Decide how the one-shot prefix slot can serve this prompt.
///
/// `mirror` is what the slot currently holds, `prefix_boundary` the token
/// index the caller marked as invariant.
pub(crate) fn plan_aux_prefix(
    mirror: &[LlamaToken],
    tokens: &[LlamaToken],
    prefix_boundary: usize,
    n_ctx: u32,
) -> AuxPrefixPlan {
    if n_ctx < AUX_MIN_N_CTX || prefix_boundary < AUX_MIN_PREFIX_TOKENS {
        return AuxPrefixPlan::Bypass;
    }
    // At or past the end there would be nothing left to decode, and the final
    // decode is what produces the logits to sample the first token from.
    if prefix_boundary >= tokens.len() {
        return AuxPrefixPlan::Bypass;
    }

    let lcp = plan_prefix_reuse(mirror, tokens);
    // The slot is copied WHOLE — a ranged copy would bring the recurrent state
    // from the end of the source sequence on a hybrid model — so everything it
    // holds must be a prefix of this prompt, it must stop short of the prompt's
    // last token (something has to decode and produce logits), and it must
    // reach the boundary bar the merge slack.
    if lcp == mirror.len() && mirror.len() < tokens.len() && lcp + AUX_BOUNDARY_SLACK >= prefix_boundary {
        return AuxPrefixPlan::Reuse { reuse: lcp };
    }
    AuxPrefixPlan::Reseed {
        prefix_len: prefix_boundary,
    }
}

/// Which resident cells a one-shot prompt needs out of the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OneshotEvict {
    /// It fits beside everything already resident.
    Nothing,
    /// It fits once the auxiliary prefix slot is dropped.
    Aux,
    /// It only fits with the whole cache cleared.
    Everything,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OneshotCells {
    pub evict: OneshotEvict,
    pub budget: PromptBudget,
}

/// Plan the cells for a one-shot (uncached) prompt, given what the chat
/// prefix and the auxiliary slot are holding.
///
/// `aux_shared` is the number of leading prompt tokens that will be served by
/// copying `AUX_SEQ` via cell-tagging (`AuxPrefixPlan::Reuse`). Those cells
/// are already accounted for in `aux_resident`, so counting them again in
/// `prompt_len` would double-count up to ~2.6k tokens and falsely evict
/// `AUX_SEQ` on 16k windows.
///
/// The auxiliary slot is always given up before the chat prefix: chat latency
/// is what the user waits on, and a re-seeded one-shot prefix costs one
/// prefill of its own, not a turn.
pub(crate) fn plan_oneshot_cells(
    prompt_len: usize,
    max_tokens: usize,
    n_ctx: usize,
    chat_resident: usize,
    aux_resident: usize,
    aux_shared: usize,
) -> OneshotCells {
    let shared = aux_shared.min(aux_resident).min(prompt_len);
    let effective_resident = chat_resident + aux_resident - shared;
    let beside_both = plan_uncached_budget(prompt_len, max_tokens, n_ctx, effective_resident);
    if !beside_both.evict_resident {
        return OneshotCells {
            evict: OneshotEvict::Nothing,
            budget: beside_both.budget,
        };
    }
    let beside_chat = plan_uncached_budget(prompt_len, max_tokens, n_ctx, chat_resident);
    if aux_resident > 0 && !beside_chat.evict_resident {
        return OneshotCells {
            evict: OneshotEvict::Aux,
            budget: beside_chat.budget,
        };
    }
    OneshotCells {
        evict: OneshotEvict::Everything,
        budget: beside_chat.budget,
    }
}

/// Whether a chat turn has to drop the auxiliary slot to fit.
///
/// The chat budget itself is still computed against the full window, so a
/// resident one-shot prefix can never cause front truncation — it is given up
/// first instead.
pub(crate) fn chat_must_evict_aux(n_prompt: usize, max_gen: usize, n_ctx: usize, aux_resident: usize) -> bool {
    aux_resident > 0 && n_prompt + max_gen + aux_resident > n_ctx
}

/// Whether a generation stopped because it spent its token budget: it wrote
/// `max_gen` tokens and never produced an end-of-generation token (nor was
/// stopped by its caller). Pure.
pub(crate) fn ran_out_of_budget(ended: bool, n_gen: u32, max_gen: u32) -> bool {
    !ended && n_gen >= max_gen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(ids: &[i32]) -> Vec<LlamaToken> {
        ids.iter().map(|&i| LlamaToken(i)).collect()
    }

    #[test]
    fn effective_n_ctx_table() {
        // (override_ctx, n_ctx_train, auto_cap, expected, label)
        let cases: &[(u32, u32, u32, u32, &str)] = &[
            (0, 32768, 8192, 8192, "auto: large model clamps down to the auto cap"),
            (0, 32768, 16384, 16384, "auto: 16GB-tier auto cap unlocks 16k"),
            (0, 32768, 32768, 32768, "auto: 24GB-tier auto cap unlocks 32k"),
            (0, 4096, 8192, 4096, "auto: small model uses its own trained context"),
            (0, 4096, 32768, 4096, "auto: big auto cap never exceeds trained context"),
            (0, 512, 8192, 1024, "auto: tiny model floored to N_CTX_FLOOR"),
            (16384, 32768, 8192, 16384, "override above the auto cap is honoured"),
            (
                40000,
                32768,
                8192,
                32768,
                "override above trained context clamps to the model cap",
            ),
            (
                200,
                32768,
                8192,
                1024,
                "override below the floor clamps up to N_CTX_FLOOR",
            ),
            (
                8192,
                8192,
                8192,
                8192,
                "override equal to trained context passes through",
            ),
            (4096, 512, 8192, 1024, "override on a tiny model floored to N_CTX_FLOOR"),
        ];
        for &(override_ctx, train, auto_cap, expected, label) in cases {
            assert_eq!(effective_n_ctx(override_ctx, train, auto_cap), expected, "{label}");
        }
    }

    #[test]
    fn auto_n_ctx_cap_table() {
        const GIB: u64 = 1024 * 1024 * 1024;
        // KV per token for the qwen3.5-4b/9b class (36 layers × 2 × 8 kv-heads
        // × 128 head-dim × 2 bytes f16) ≈ 144 KiB.
        const KV_9B: u64 = 147_456;
        // (total_ram, model_bytes, kv_per_token, expected, label)
        let cases: &[(Option<u64>, u64, u64, u32, &str)] = &[
            (None, 3 * GIB, KV_9B, 8192, "unknown RAM → conservative baseline"),
            (Some(8 * GIB), 3 * GIB, KV_9B, 8192, "8GB machine stays at 8k"),
            (
                Some(16 * GIB),
                27 * GIB / 10,
                KV_9B,
                16384,
                "16GB + 4b-q4 weights: 16k KV (~2.3GB) fits the working set",
            ),
            (
                Some(16 * GIB),
                54 * GIB / 10,
                KV_9B,
                16384,
                "16GB + 9b-q4 weights: 16k still fits (~3.7GB KV budget)",
            ),
            (
                Some(24 * GIB),
                54 * GIB / 10,
                KV_9B,
                32768,
                "24GB + 9b-q4: 32k KV (~4.6GB) fits",
            ),
            (
                Some(32 * GIB),
                168 * GIB / 10,
                265_000,
                12288,
                "32GB + 27b-q4 weights: tier 32k shrinks to what the KV budget allows",
            ),
            (
                Some(24 * GIB),
                21 * GIB,
                265_000,
                8192,
                "weights alone blow the working set: floor at the 8k baseline, never below",
            ),
            (
                Some(64 * GIB),
                54 * GIB / 10,
                KV_9B,
                32768,
                "big RAM never exceeds the 32k auto cap — larger is user opt-in",
            ),
            (
                Some(16 * GIB),
                54 * GIB / 10,
                0,
                16384,
                "unknown model geometry skips the fit check and trusts the tier",
            ),
        ];
        for (ram, weights, kv, want, label) in cases {
            assert_eq!(plan_auto_n_ctx_cap(*ram, *weights, *kv), *want, "{label}");
        }
    }

    #[test]
    fn n_ctx_suggestion_table() {
        // (n_ctx, n_ctx_train, orig_prompt_tokens, reserve, expected, label)
        type Case<'a> = (usize, u32, usize, usize, Option<u32>, &'a str);
        let cases: &[Case] = &[
            (
                8192,
                32768,
                7592,
                1024,
                Some(9216),
                "truncated 7.6k prompt + 1k reserve → suggest the next 1024 step that fits",
            ),
            (
                8192,
                8192,
                9000,
                1024,
                None,
                "model already at its trained max: nothing to suggest",
            ),
            (
                16384,
                32768,
                12000,
                1024,
                None,
                "prompt fits the current window: nothing to suggest",
            ),
            (
                8192,
                32768,
                40000,
                1024,
                None,
                "needed window exceeds the trained context: nothing actionable",
            ),
            (
                8192,
                32768,
                8192,
                0,
                None,
                "prompt+reserve exactly fills the window: not truncated, nothing to suggest",
            ),
            (
                8192,
                32768,
                8193,
                0,
                Some(9216),
                "one token over the window rounds up to the next 1024 step",
            ),
        ];
        for (n_ctx, train, prompt, reserve, want, label) in cases {
            assert_eq!(
                plan_n_ctx_suggestion(*n_ctx, *train, *prompt, *reserve),
                *want,
                "{label}"
            );
        }
    }

    #[test]
    fn uncached_budget_table() {
        // (prompt_len, max_tokens, n_ctx, resident, expected, label)
        let cases: &[(usize, usize, usize, usize, UncachedPlan, &str)] = &[
            (
                1100,
                2048,
                8192,
                3000,
                UncachedPlan {
                    evict_resident: false,
                    budget: PromptBudget {
                        drop_front: 0,
                        max_gen: 2048,
                    },
                },
                "aux prompt fits alongside the resident chat prefix",
            ),
            (
                1500,
                2048,
                8192,
                5500,
                UncachedPlan {
                    evict_resident: false,
                    budget: PromptBudget {
                        drop_front: 0,
                        max_gen: 1192,
                    },
                },
                "fits only by shrinking generation: keep the resident prefix",
            ),
            (
                1500,
                2048,
                8192,
                7000,
                UncachedPlan {
                    evict_resident: true,
                    budget: PromptBudget {
                        drop_front: 0,
                        max_gen: 2048,
                    },
                },
                "cannot fit beside the resident prefix: evict it, then plan on the full window",
            ),
            (
                1100,
                2048,
                8192,
                0,
                UncachedPlan {
                    evict_resident: false,
                    budget: PromptBudget {
                        drop_front: 0,
                        max_gen: 2048,
                    },
                },
                "no resident prefix: same as the plain budget",
            ),
            (
                8500,
                2048,
                8192,
                3000,
                UncachedPlan {
                    evict_resident: true,
                    budget: PromptBudget {
                        drop_front: 1332,
                        max_gen: 1024,
                    },
                },
                "prompt larger than the window even after eviction: tail-truncate",
            ),
        ];
        for (prompt_len, max_tokens, n_ctx, resident, want, label) in cases {
            let got = plan_uncached_budget(*prompt_len, *max_tokens, *n_ctx, *resident);
            assert_eq!(&got, want, "{label}");
        }
    }

    #[test]
    fn cached_prefix_table() {
        // (cached, cached_system, new, expected, label)
        type Case<'a> = (&'a [i32], &'a [i32], &'a [i32], PrefixPlan, &'a str);
        let cases: &[Case] = &[
            (
                &[1, 2, 3],
                &[1, 2],
                &[1, 2, 3, 4, 5],
                PrefixPlan::Extend { reuse: 3 },
                "pure extension reuses the whole seq-0 prefix (within-conversation)",
            ),
            (
                &[],
                &[],
                &[1, 2, 3],
                PrefixPlan::Extend { reuse: 0 },
                "first ever call: empty seq 0 'extends' from nothing",
            ),
            (
                &[1, 2, 8, 9],
                &[1, 2],
                &[1, 2, 3, 4, 5],
                PrefixPlan::RestartFromAnchor { reuse: 2 },
                "diverges after the system prefix: restart from the anchor (new conversation)",
            ),
            (
                &[1, 2, 8, 9],
                &[1, 2],
                &[1, 2],
                PrefixPlan::ColdPrefill,
                "anchor equals the whole new prompt: no token left to decode, cannot reuse",
            ),
            (
                &[7, 7, 7],
                &[7, 7],
                &[1, 2, 3, 4],
                PrefixPlan::ColdPrefill,
                "system prefix itself diverged (route flip): cold",
            ),
            (
                &[1, 2, 8, 9],
                &[],
                &[1, 2, 3, 4],
                PrefixPlan::ColdPrefill,
                "no anchor seeded yet and seq 0 diverges: cold",
            ),
            (
                &[1, 2, 3, 4],
                &[1, 2],
                &[1, 2, 3],
                PrefixPlan::RestartFromAnchor { reuse: 2 },
                "new is a strict prefix of seq 0 (shorter): not an extension, fall to anchor",
            ),
        ];
        for (cached, cached_system, new, want, label) in cases {
            let got = plan_cached_prefix(&toks(cached), &toks(cached_system), &toks(new));
            assert_eq!(&got, want, "{label}");
        }
    }

    #[test]
    fn anchor_shares_cells_table() {
        // The never-evicted system anchor (seq 2) only overlaps seq 0's cells
        // while seq 0 still holds the system prefix — true for Extend (keeps it)
        // and RestartFromAnchor (rebuilds it by copying the anchor). On
        // ColdPrefill seq 0 is re-prefilled with content that diverges at
        // position 0, so on a unified KV cache the anchor's cells become
        // disjoint and count against n_ctx: a long cold prompt overflows with
        // NoKvCacheSlot. The actor must therefore drop the (now-stale) anchor
        // before a cold prefill and reseed it afterward.
        assert!(anchor_shares_cells_with_seq0(PrefixPlan::Extend { reuse: 5 }));
        assert!(anchor_shares_cells_with_seq0(PrefixPlan::Extend { reuse: 0 }));
        assert!(anchor_shares_cells_with_seq0(PrefixPlan::RestartFromAnchor {
            reuse: 3
        }));
        assert!(!anchor_shares_cells_with_seq0(PrefixPlan::ColdPrefill));
    }

    #[test]
    fn anchor_seed_table() {
        // (cached_system, new, sys_len, expected, label)
        type Case<'a> = (&'a [i32], &'a [i32], usize, AnchorSeed, &'a str);
        let cases: &[Case] = &[
            (
                &[],
                &[1, 2, 3, 4],
                2,
                AnchorSeed {
                    reseed: true,
                    sys_len: 2,
                },
                "empty anchor: seed it with the system prefix",
            ),
            (
                &[1, 2],
                &[1, 2, 3, 4],
                2,
                AnchorSeed {
                    reseed: false,
                    sys_len: 2,
                },
                "anchor already holds this system prefix: no-op",
            ),
            (
                &[9, 9],
                &[1, 2, 3, 4],
                2,
                AnchorSeed {
                    reseed: true,
                    sys_len: 2,
                },
                "anchor holds a different system prefix (route flip): reseed",
            ),
            (
                &[1, 2],
                &[1, 2, 3, 4],
                3,
                AnchorSeed {
                    reseed: true,
                    sys_len: 3,
                },
                "system prefix grew: anchor too short, reseed",
            ),
            (
                &[1, 2, 3, 4],
                &[1, 2],
                3,
                AnchorSeed {
                    reseed: true,
                    sys_len: 2,
                },
                "sys_len clamped to the (shorter) prompt length",
            ),
        ];
        for (cached_system, new, sys_len, want, label) in cases {
            let got = plan_anchor_seed(&toks(cached_system), &toks(new), *sys_len);
            assert_eq!(&got, want, "{label}");
        }
    }

    #[test]
    fn prefix_reuse_table() {
        // (cached, new, expected_lcp, label)
        let cases: &[(&[i32], &[i32], usize, &str)] = &[
            (&[], &[1, 2, 3], 0, "empty cache reuses nothing"),
            (&[1, 2, 3], &[], 0, "empty new prompt reuses nothing"),
            (&[], &[], 0, "both empty"),
            (&[9, 8, 7], &[1, 2, 3], 0, "disjoint sequences"),
            (&[1, 2, 9, 9], &[1, 2, 3, 4], 2, "partial shared prefix"),
            (&[1, 2, 3, 4], &[1, 2, 3, 4], 3, "identical: cap at len-1 for logits"),
            (&[1], &[1], 0, "identical single token: still decode it"),
            (
                &[1, 2, 3, 4, 5],
                &[1, 2, 3],
                2,
                "new is strict prefix of cached: cap at len-1",
            ),
            (&[1, 2, 3], &[1, 2, 3, 4, 5], 3, "cached is strict prefix of new"),
            (&[2, 2, 3], &[1, 2, 3], 0, "first token differs"),
        ];
        for (cached, new, want, label) in cases {
            let got = plan_prefix_reuse(&toks(cached), &toks(new));
            assert_eq!(got, *want, "{label}");
        }
    }

    #[test]
    fn stable_boundary_table() {
        // (full, stable, lcp, expected, label)
        type Case<'a> = (&'a [i32], &'a [i32], usize, usize, &'a str);
        let cases: &[Case] = &[
            (
                &[1, 2, 3, 4, 90, 91, 92, 93],
                &[1, 2, 3, 4],
                0,
                4,
                "generation-header tail stays out of the stable prefix",
            ),
            (
                &[1, 2, 3, 4],
                &[1, 2, 3, 4],
                0,
                4,
                "no volatile tail: whole prompt is stable",
            ),
            (&[1, 2, 3], &[], 2, 2, "empty stable render: never go below lcp"),
            (
                &[1, 2, 3, 4, 5],
                &[9, 9],
                3,
                3,
                "divergent stable render: clamp up to lcp",
            ),
            (
                &[1, 2, 3],
                &[1, 2, 3, 4, 5],
                0,
                3,
                "stable render longer than the prompt: cap at prompt length",
            ),
            (&[], &[], 0, 0, "empty prompt"),
            (
                &[1, 2, 7, 8, 90],
                &[1, 2, 3],
                0,
                2,
                "tokenisation merge at the seam: stable ends at the token-level lcp",
            ),
        ];
        for (full, stable, lcp, want, label) in cases {
            let got = plan_stable_boundary(&toks(full), &toks(stable), *lcp);
            assert_eq!(got, *want, "{label}");
        }
    }

    #[test]
    fn prompt_budget_table() {
        // (prompt_len, max_tokens, n_ctx, expected, label)
        let cases: &[(usize, usize, usize, PromptBudget, &str)] = &[
            (
                1000,
                2048,
                8192,
                PromptBudget {
                    drop_front: 0,
                    max_gen: 2048,
                },
                "everything fits: full budget",
            ),
            (
                2500,
                0,
                8192,
                PromptBudget {
                    drop_front: 0,
                    max_gen: 0,
                },
                "prefill-only (max_tokens=0): decode the prompt, sample nothing — the prewarm contract",
            ),
            (
                4096,
                4096,
                8192,
                PromptBudget {
                    drop_front: 0,
                    max_gen: 4096,
                },
                "exactly fills the window",
            ),
            (
                5000,
                4096,
                8192,
                PromptBudget {
                    drop_front: 0,
                    max_gen: 3192,
                },
                "prompt kept whole, generation shrunk (the tool-round case)",
            ),
            (
                7168,
                4096,
                8192,
                PromptBudget {
                    drop_front: 0,
                    max_gen: 1024,
                },
                "generation shrunk exactly to the reserve floor",
            ),
            (
                7800,
                4096,
                8192,
                PromptBudget {
                    drop_front: 632,
                    max_gen: 1024,
                },
                "prompt over the floor line: tail-truncate, keep reserve",
            ),
            (
                8500,
                1,
                8192,
                PromptBudget {
                    drop_front: 309,
                    max_gen: 1,
                },
                "tiny max_tokens caps the reserve (warmup-style call)",
            ),
            (
                0,
                100,
                8192,
                PromptBudget {
                    drop_front: 0,
                    max_gen: 100,
                },
                "empty prompt",
            ),
            (
                500,
                4096,
                1024,
                PromptBudget {
                    drop_front: 0,
                    max_gen: 524,
                },
                "small window: shrink generation below requested",
            ),
        ];
        for (prompt_len, max_tokens, n_ctx, want, label) in cases {
            let got = plan_prompt_budget(*prompt_len, *max_tokens, *n_ctx);
            assert_eq!(&got, want, "{label}");
        }
    }

    /// `n` distinct tokens, so a prefix comparison means something.
    fn seq(n: usize) -> Vec<LlamaToken> {
        (0..n as i32).map(LlamaToken::new).collect()
    }

    /// A prompt past the window loses its front, and the front is the system
    /// prompt: the turn goes on without the instructions it was given.
    #[test]
    #[ignore = "known gap: keeping the system prompt changes what the model receives, so the fix needs a chat eval"]
    fn front_truncation_keeps_the_system_prompt() {
        let system = 1500;
        let prompt = seq(9000);
        let budget = plan_prompt_budget(prompt.len(), 4096, 8192);
        assert!(budget.drop_front > 0, "this prompt has to overflow the window");
        let kept = &prompt[budget.drop_front..];
        assert!(
            kept.starts_with(&prompt[..system]),
            "the first {} tokens were dropped, and the {system}-token system prompt with them",
            budget.drop_front
        );
    }

    // ── Auxiliary one-shot prefix slot ──────────────────────────────────

    #[test]
    fn aux_prefix_plan_table() {
        // A planner-shaped prompt: ~1.5k invariant tokens then the question.
        let prompt = seq(1600);
        let boundary = 1500;

        // A window too small to hold a second resident prefix: never anchor.
        assert_eq!(
            plan_aux_prefix(&[], &prompt, boundary, 8192),
            AuxPrefixPlan::Bypass,
            "8k tier has no cells to spare"
        );
        // A prefix too short to be worth a sequence of its own.
        assert_eq!(
            plan_aux_prefix(&[], &prompt, 32, 16384),
            AuxPrefixPlan::Bypass,
            "a handful of tokens is cheaper to re-decode"
        );
        // A boundary at or past the end would leave nothing to decode, and the
        // final decode is what produces the logits to sample from.
        assert_eq!(
            plan_aux_prefix(&[], &prompt, prompt.len(), 16384),
            AuxPrefixPlan::Bypass
        );
        // Nothing resident yet.
        assert_eq!(
            plan_aux_prefix(&[], &prompt, boundary, 16384),
            AuxPrefixPlan::Reseed { prefix_len: boundary }
        );
        // The slot holds exactly this prefix.
        assert_eq!(
            plan_aux_prefix(&seq(1500), &prompt, boundary, 16384),
            AuxPrefixPlan::Reuse { reuse: 1500 }
        );
        // The slot holds a little less than the boundary — token merges at the
        // seam move it by a token or two, which must not force a reseed.
        assert_eq!(
            plan_aux_prefix(&seq(1497), &prompt, boundary, 16384),
            AuxPrefixPlan::Reuse { reuse: 1497 }
        );
        // The slot is a prefix but falls short of the boundary by more than
        // the merge slack.
        assert_eq!(
            plan_aux_prefix(&seq(1200), &prompt, boundary, 16384),
            AuxPrefixPlan::Reseed { prefix_len: boundary }
        );
        // The slot holds a different prefix (the date rolled over, the account
        // changed, the glossary grew).
        let mut diverged = seq(1500);
        diverged[700] = LlamaToken::new(9999);
        assert_eq!(
            plan_aux_prefix(&diverged, &prompt, boundary, 16384),
            AuxPrefixPlan::Reseed { prefix_len: boundary }
        );
    }

    #[test]
    fn aux_prefix_never_leaves_the_prompt_with_nothing_to_decode() {
        // A boundary at the end is rejected up front.
        let prompt = seq(1600);
        assert_eq!(plan_aux_prefix(&prompt, &prompt, 1600, 16384), AuxPrefixPlan::Bypass);
        // A slot holding the WHOLE prompt cannot be reused either: the copy is
        // whole-sequence, so there would be no token left to decode logits
        // from. Re-seed one token short instead.
        assert_eq!(
            plan_aux_prefix(&prompt, &prompt, 1599, 16384),
            AuxPrefixPlan::Reseed { prefix_len: 1599 }
        );
        // A slot reaching past the boundary but short of the end is fine, and
        // reuses everything it holds.
        assert_eq!(
            plan_aux_prefix(&seq(1550), &prompt, 1500, 16384),
            AuxPrefixPlan::Reuse { reuse: 1550 }
        );
    }

    #[test]
    fn oneshot_cells_table() {
        // Fits beside both the chat prefix and the aux slot
        // (16384 - 6900 - 1900 = 7584 cells free).
        let plan = plan_oneshot_cells(1800, 128, 16384, 6900, 1900, 0);
        assert_eq!(plan.evict, OneshotEvict::Nothing);
        assert_eq!(plan.budget.drop_front, 0);
        assert_eq!(plan.budget.max_gen, 128);

        // 8128 cells needed: more than the 7584 free beside both, less than
        // the 9484 free beside the chat prefix alone.
        let plan = plan_oneshot_cells(8000, 128, 16384, 6900, 1900, 0);
        assert_eq!(plan.evict, OneshotEvict::Aux);
        assert_eq!(plan.budget.drop_front, 0);

        // Does not fit even without the aux slot.
        let plan = plan_oneshot_cells(12000, 128, 16384, 6900, 1900, 0);
        assert_eq!(plan.evict, OneshotEvict::Everything);

        // The 8k tier with a chat prefix resident: the aux slot is empty there
        // by construction, and a planner prompt still needs the window.
        let plan = plan_oneshot_cells(1800, 128, 8192, 6900, 0, 0);
        assert_eq!(plan.evict, OneshotEvict::Everything);

        // Reusing AUX_SEQ shares its cells via cell-tagging: on a 16k window
        // with 12k chat resident and a 2586-token planner prefix, only the 25
        // unshared tail tokens + 128 gen tokens need new cells (14739 <= 16384),
        // so AUX_SEQ must NOT be evicted.
        let plan = plan_oneshot_cells(2611, 128, 16384, 12000, 2586, 2586);
        assert_eq!(plan.evict, OneshotEvict::Nothing);
        assert_eq!(plan.budget.drop_front, 0);
        assert_eq!(plan.budget.max_gen, 128);
    }

    #[test]
    fn oneshot_cells_matches_the_old_two_way_decision_without_an_aux_slot() {
        for (prompt_len, max_tokens, n_ctx, resident) in [
            (1800usize, 128usize, 16384usize, 6900usize),
            (12000, 128, 16384, 6900),
            (500, 256, 8192, 0),
        ] {
            let old = plan_uncached_budget(prompt_len, max_tokens, n_ctx, resident);
            let new = plan_oneshot_cells(prompt_len, max_tokens, n_ctx, resident, 0, 0);
            assert_eq!(
                old.evict_resident,
                new.evict == OneshotEvict::Everything,
                "{prompt_len}/{max_tokens}/{n_ctx}/{resident}"
            );
            assert_eq!(old.budget, new.budget);
        }
    }

    #[test]
    fn chat_evicts_the_aux_slot_only_when_its_own_cells_would_not_fit() {
        // Plenty of room beside a 1.9k aux prefix.
        assert!(!chat_must_evict_aux(6900, 1024, 16384, 1900));
        // The chat turn alone nearly fills the window: the aux slot has to go.
        assert!(chat_must_evict_aux(14000, 1024, 16384, 1900));
        // Nothing resident to evict.
        assert!(!chat_must_evict_aux(14000, 1024, 16384, 0));
        // Exactly at the limit is still fine.
        assert!(!chat_must_evict_aux(15000, 1024, 16384, 360));
    }
}

#[cfg(test)]
mod generation_limit_tests {
    use super::ran_out_of_budget;

    #[test]
    fn only_a_generation_that_used_its_whole_budget_without_ending_is_cut() {
        assert!(
            ran_out_of_budget(false, 512, 512),
            "no end-of-generation token, budget spent"
        );
        assert!(
            !ran_out_of_budget(true, 512, 512),
            "it ended on the last token it could write"
        );
        assert!(!ran_out_of_budget(true, 40, 512));
        assert!(!ran_out_of_budget(false, 40, 512), "the caller stopped it early");
    }
}

#[cfg(test)]
mod anchor_prefill_split_tests {
    use super::{plan_anchor_prefill_split, AnchorPrefillSplit};

    #[test]
    fn splits_stable_prefill_around_sys_tok_so_hybrid_anchor_is_copied_whole_sequence() {
        // (lcp, sys_tok, stable_tok, reseed, expected, label)
        let cases: &[(usize, usize, usize, bool, AnchorPrefillSplit, &str)] = &[
            (
                0,
                2500,
                4500,
                true,
                AnchorPrefillSplit {
                    head: 0..2500,
                    snapshot_anchor: true,
                    tail: 2500..4500,
                },
                "cold prefill: decode system prefix first, snapshot seq 2, then decode conv suffix",
            ),
            (
                0,
                2500,
                2500,
                true,
                AnchorPrefillSplit {
                    head: 0..2500,
                    snapshot_anchor: true,
                    tail: 2500..2500,
                },
                "prewarm with no user suffix: head decodes system prefix, snapshot seq 2, empty tail",
            ),
            (
                2500,
                2500,
                4500,
                true,
                AnchorPrefillSplit {
                    head: 2500..2500,
                    snapshot_anchor: true,
                    tail: 2500..4500,
                },
                "seq 0 already ends exactly at sys_tok: snapshot immediately, then decode conv suffix",
            ),
            (
                2500,
                2500,
                4500,
                false,
                AnchorPrefillSplit {
                    head: 2500..4500,
                    snapshot_anchor: false,
                    tail: 4500..4500,
                },
                "anchor already matches: single decode, no snapshot",
            ),
            (
                0,
                0,
                4500,
                true,
                AnchorPrefillSplit {
                    head: 0..4500,
                    snapshot_anchor: false,
                    tail: 4500..4500,
                },
                "sys_tok == 0 (anchoring disabled): single decode, no snapshot",
            ),
            (
                3000,
                2500,
                4500,
                true,
                AnchorPrefillSplit {
                    head: 3000..4500,
                    snapshot_anchor: false,
                    tail: 4500..4500,
                },
                "lcp > sys_tok: seq 0 recurrent state is already past sys_tok — never poison seq 2",
            ),
        ];
        for (lcp, sys_tok, stable_tok, reseed, want, label) in cases {
            let got = plan_anchor_prefill_split(*lcp, *sys_tok, *stable_tok, *reseed);
            assert_eq!(&got, want, "{label}");
        }
    }
}

#[cfg(test)]
mod sampling_plan_tests {
    use super::{backend_requires_recreation, plan_sampling, SamplingPlan};

    #[test]
    fn greedy_at_zero_and_grounded_nucleus_above_zero() {
        assert_eq!(plan_sampling(0.0), SamplingPlan::Greedy);
        assert_eq!(plan_sampling(-0.5), SamplingPlan::Greedy);
        assert_eq!(
            plan_sampling(0.2),
            SamplingPlan::Nucleus {
                top_k: 40,
                top_p: 0.9,
                min_p: 0.05,
                temperature: 0.2,
            }
        );
    }

    #[test]
    fn backend_error_detection_flags_metal_oom_and_decode_minus_three() {
        assert!(backend_requires_recreation(
            "Decode failed during generation: Decode Error -3: unknown (llama.cpp: error: Insufficient Memory (00000008:kIOGPUCommandBufferCallbackErrorOutOfMemory) | ggml_metal_graph_compute: backend is in error state from a previous command buffer failure - recreate the backend to recover)"
        ));
        assert!(backend_requires_recreation(
            "Prefill decode failed: Decode Error -3: unknown"
        ));
        assert!(backend_requires_recreation(
            "ggml_metal_graph_compute: backend is in error state"
        ));
        // Benign or transient errors should keep the warm context alive.
        assert!(!backend_requires_recreation("NoKvCacheSlot"));
        assert!(!backend_requires_recreation("Grammar sampler failed"));
    }
}
