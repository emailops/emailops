Status: resolved

# Goldfish Annotated Review Report

**Target:** [`../2026-12-10-chinese-ui-language-design.md`](../2026-12-10-chinese-ui-language-design.md) (full file)

**Findings source:** [`consolidated_review_report.md`](consolidated_review_report.md).
Items keep their ids (B1, M1–M18, N1–N12).

**Resolution:** the developer answered the Open Questions on 2026-12-10 and approved
applying every proposed fix ("auto accept"). Counts: 31 PROPOSE FIX applied, 0 CONTEST,
0 ESCALATE, 0 DECLINE of action items; the 10 Stage 8 declines stay declined; 1 reviewer
claim was contested in the consolidated report (features.md line number) and is moot now
that the spec quotes sentences.

## Prioritized Findings & AI Suggestions

### [B1] Open Questions unresolved — Severity: Blocker
*   ***AI Suggestion:*** PROPOSE FIX (needs developer input, obtained)
*   ***Resolution:*** New section "Decisions (formerly Open Questions)": Traditional locales
    → English; work on `feature/i18n-zh` with authorship kept, #241 closed with credit;
    release announces Chinese with its search and help limits; `tool:` / `tool_call:` stay
    English in zh. Item 5 has the full tag → language table. Item 24 carries the decision
    entry text.

### [M1] Footer / `thread_clean` — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** §4 "The footer" rewritten: `footer_label` returns the whole line; three
    callers named; byte-identical existing footers; item 6 covers `thread_clean.rs` and
    names its two footer tests.

### [M2] Reply drafts follow the thread — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Goal 3, CUJ 3 and §3 "Which name reaches the prompt" rewritten;
    `LANGUAGE_NAMES` keeps "Chinese" (keeps a Traditional thread's script);
    `missing_fact_example` arm added (item 13).

### [M3] Memory-settings bug — Major
*   ***AI Suggestion:*** PROPOSE FIX (record, do not fix)
*   ***Resolution:*** Non-Goal + Risks row; separate `fix/` PR; CUJ 3 deletes the legacy key.

### [M4] CUJ 3 CLI check cannot run — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Verification Plan: scratch copy of the demo DB, SQL to set/clear the
    prefs, `make cli-run EMAILOPS_DATA_DIR=<copy>` (the Makefile exports it), assert on
    `han_ratio(answer)`.

### [M5] Eval design — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** New §8 "Eval coverage": shared `han_ratio` (`\p{L}`, ≥ 0.3), OR-ed with
    `is_foreign_line`, Han-heavy answers fail non-zh rubrics, full YAML for three cases,
    exact eval commands (`--case` substring vs exact id).

### [M6] Commit phasing — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Phase table; Phase 2 (items 4–13) one atomic commit with tests first.

### [M7] Terminology rules — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Problem 4 cites `src/CLAUDE.md`; §6 adds `terminology.test.ts`
    (Embedding, Logs) and names the two rule files; it surfaced one existing German
    violation, fixed in item 17 and listed under Non-Goals exceptions.

### [M8] Exact Embedding list — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** §5 lists the 36 keys (computed from `origin/main` en vs PR zh) and
    the 向量-means-vector exceptions; translation method and quality model stated.

### [M9] Release notes — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Ship only `0.7.0/zh.md`; delete the PR's 0.6.17/0.6.18 notes (item 3).

### [M10] Verbatim Chinese literals — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Both §4 tables give every string; research templates written around
    the already-counted `{read}`, with rendered examples and exact test strings (item 10).

### [M11] `kind_label` not exhaustive — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** §4 splits exhaustive vs fallback matches; one table-test pattern;
    hand-written four-language tests switch to `Language::ALL`.

### [M12] Risks section — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** "Risks & Mitigations" H2 with eight rows.

### [M13] Retrieval gap measurement — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Verification Plan step; result goes into the decision entry.

### [M14] Dates in mixed scripts — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** §2 "Dates" + item 16 (`zh-Hans-<region>`).

### [M15] One `languageChanged` listener — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** §2 + item 15 (`initI18n`, `htmlLang.test.ts`).

### [M16] Unsupported claims — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Problem 1 reworded to a checkable fact; "30-string sample found no
    mistranslation"; "is intended to steer"; Alternative B "cannot meet Goal 3";
    Alternative C has its own rationale; "Rejected by author" removed; font caveat tied to
    the release note and `docs/RELEASE.md`.

### [M17] Verification precision — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Goal 5 gate sets match `scripts/gates.sh`; `make check` described;
    `origin/main` smoke baseline; layout check about full-width glyphs and line height;
    CUJ 2 unit-verified.

### [M18] Structure — Major
*   ***AI Suggestion:*** PROPOSE FIX
*   ***Resolution:*** Additional Resources and Future Improvements are H2; DECISIONS cited by
    heading; docs sentences quoted per language; `feat-interface-1` noted as `{ app = true }`.

### [N1–N12] Nits
*   ***AI Suggestion:*** PROPOSE FIX (all cheap)
*   ***Resolution:*** N1 both error strings; N2 `from_pref` = `zh`/`chinese`, doc comments,
    `[Language; 5]`; N3 placeholder test dropped; N4 import + `privacyPolicy.test.ts` row;
    N5 `AiSettings.server.test.tsx`; N6 keyword-gap inventory in Non-Goals; N7 rollback
    note; N8 contradictions removed; N9 style; N10 tooling pointer in Overview; N11 CUJ →
    Goal table; N12 Future Improvements (trigram side table, exhaustive refactor).

## Declined (unchanged from Stage 8)

See the Declined table in `consolidated_review_report.md`. The `tool:` row is now decided
by the developer (Decision 4) rather than declined.
