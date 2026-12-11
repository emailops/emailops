# Consolidated Review — Simplified Chinese as a Fifth Language

*   **Target:** [`../2026-12-10-chinese-ui-language-design.md`](../2026-12-10-chinese-ui-language-design.md)
*   **Mode:** EGM review, uninterrupted (Stages 5 → 9, no remediation between stages)
*   **Date:** 2026-12-10
*   **Stage reports:** [zoom_out](zoom_out_report.md) · [comprehension](comprehension_report.md) ·
    [critic](critic_report.md) · [intermediate_zoom_out](intermediate_zoom_out_report.md) ·
    [implementation_readiness](implementation_readiness_report.md)
*   **Failed reviewers:** none (11 reviewer runs).
*   **Isolation caveat:** the EGM plugin was installed but not loaded in this session, so its
    registered reviewer types (with `omitClaudeMd: true`) were unavailable. Reviewers ran as
    fresh general-purpose subagents that read the EGM persona and standard files. They had no
    conversation history but did see the project `CLAUDE.md`.

## Verdict

The feature-level design holds. Every reviewer found it on its root problem, and the code
inventory (exhaustive `match Language` sites, string-keyed fallbacks, catalog counts) was
verified against `main`. **The implementation plan is not ready.** One Blocker remains (the
Open Questions), plus a cluster of Majors where the spec states the code wrong: the footer and
`thread_clean`, reply-draft language, the CLI check, and the translation-eval command. One
pre-existing bug that affects every language was found and confirmed.

Stage 8 (intermediate zoom-out) ruled on which earlier recommendations would cause drift.
Those are listed under **Declined** and are not action items.

## Action items

### 🔴 Blocker

**B1. Resolve Open Questions 1–3 before execution.**
*   OQ1: map Traditional locales (`zh-TW/HK/MO`, `zh-Hant-*`, `zh_TW.UTF-8`) → `Zh` or `En`.
*   OQ2: where the work lands.
*   OQ3: how the release announces Chinese.
*   Also decide `tool:` for zh (see M7).
*   Write the exact expected value per tag into item 5.

Cites: *Open Questions*; *Detailed Implementation Plan*, preamble "Open Question 2 decides
whose", item 5 "the Traditional cases per the chosen answer", item 21.

### 🟡 Major

**M1. Footer: `thread_clean.rs` is missing and the spec misstates it.**
*   `thread_clean.rs:30` imports `footer_prefix`. `is_app_footer` (≈611–618) matches the whole
    line `"{prefix} EmailOps"`, and line 439 uses it.
*   Add the file (Modify).
*   Replace `footer_prefix` with a per-language **whole label line** (brand embedded, e.g.
    `通过 EmailOps 发送`). Plain, HTML and `is_app_footer` all share it.
*   Fix the §4 sentence "recognizes the footer by `FOOTER_URL`".

Cites: §4, "`thread_clean` recognizes the footer by `FOOTER_URL`, which does not change";
item 6.

**M2. Reply drafts follow the thread language, not the AI language.**
*   Restate Goal 3 and CUJ 3: chat and *new* drafts follow the AI language; replies follow the
    answered message (`drafts.rs` `reply_language` → `language_rule`).
*   Use a Chinese thread, or a new draft, in the CUJ.
*   Decide whether `translation.rs` `LANGUAGE_NAMES` `("zh","Chinese")` becomes "Simplified
    Chinese". Replies and explicit translate prompts use that name, not `english_name()`.
*   Add a `zh` arm to `missing_fact_example`.

Cites: Goal 3; CUJ 3, "a reply draft to an English-language thread … Both answers are in
Simplified Chinese"; §3, "Every prompt takes the language through `english_name()`".

**M3. Known pre-existing bug: Memory settings override "Same as UI".**
*   `memory/config.rs` defaults `ai_output_language` to `"English"` (186–189) and writes it on
    save (225).
*   `resolve_ai_language` reads that legacy key before `ui_language`. The startup migration
    then promotes it to `ai_output_language_v2 = "en"`.
*   **Do not fix in this spec** (Stage 8). Record it as a known gap or a prerequisite
    `fix/` PR.
*   Run the CUJ 3 check on a DB without that key.

Cites: §3, "`resolve_ai_language` needs no change".

**M4. The CUJ 3 CLI check cannot run as written.**
*   No CLI command sets `ui_language`; CLI config only writes `cli_` keys.
*   `make cli-run` is not the demo DB.
*   `ChatTrace` has no system-prompt field (confirmed).
*   The demo DB is shared across worktrees.
*   Specify a scratch copy of the demo DB, how the pref is written and reset, and assert on the
    answer text (a Han-ratio check) instead of the prompt.

Cites: Verification Plan, "the trace's system prompt names 'Simplified Chinese'".

**M5. Eval design is missing, and today's checks pass vacuously for `zh`.**
*   Add a Technical Plan "Eval coverage" section.
*   One shared `han_ratio(text)` helper. Define "letters" (`\p{L}`) and use ≥ throughout.
    Apply it per line (≥10 letters) in `draft_cases.rs` and to the whole answer in
    `metrics.rs`.
*   State how it combines with `is_foreign_line`: OR-ed; English set phrases still flag.
*   Make non-`zh` rubrics fail Han-heavy answers.
*   Give the full YAML of `reply_no_signature_zh`, `detect_zh_*` and the translate case, with
    ids.
*   Fix the command: `cd src-tauri && cargo run --features eval --example translation_eval -- --case <exact-id>`.

Cites: Goal 6; items 16–18; Verification Plan, "`--case zh`".

**M6. Commit phasing is wrong.**
*   Adding `Language::Zh` breaks 10 exhaustive matches at once.
*   Make items 4–12 plus `thread_clean.rs` one atomic phase: tests first, then the variant and
    every arm.
*   Drop "Every step keeps `make gates SET=commit` green" for that phase.
*   State which gates are red between the catalog and release-note steps.

Cites: preamble, "Every step keeps `make gates SET=commit` green"; item 4.

**M7. Terminology rules: correct the source and make the decisions explicit.**
*   The rules live in tracked `src/CLAUDE.md:118` (path list `{en,es,fr,de}` → add `zh`), not
    in "memory rules".
*   "Logs" is also pinned English.
*   `tool:` is a Spanish-only rule (fr `outil :`, de `Tool:`). Extending it to zh, and to
    `chat:…kind.tool` (`工具调用：` vs `tool_call:`), is a developer decision.
*   Add a vitest guard scoped to the existing all-locale rules ("Embedding(s)", "Logs") only.
*   Also update `.claude/skills/build-ai-feature/SKILL.md:295` (new strings in en/es/fr/de).

Cites: Problem 4, "the same rule should hold for Chinese"; §7, "`CLAUDE.md` memory rules …
no change".

**M8. The Embedding restore list needs to be exact.**
*   42 values contain 嵌入/向量. Some 向量 are "embedding" (`dashboard.json` `embeddings`,
    `chat.json` `embedding: 向量化`, `notifications.json:19-20`), others are "vector"
    (`chat.json` `vectorSearch`, `vectorFallback`, `auth.json:139`).
*   List every key and its target value.
*   Name the translation and review method for the 307 new keys.

Cites: item 1, "Replace translations of 'Embedding(s)' with the English term".

**M9. Release notes: ship exactly `0.7.0/zh.md`.**
*   `releaseNotes.ts` only shows versions between the last seen and the current one, and no
    user ran Chinese before. `releaseNotes.test.ts` requires the current `package.json`
    version.
*   Drop the four back-fills and the PR's 0.6.17 and 0.6.18 files.
*   If `package.json` bumps before merge, ship that version's note instead.

Cites: item 3; §5, "Add Chinese release notes for 0.6.19, 0.6.20, 0.6.21 and 0.7.0".

**M10. Give every Chinese literal verbatim.**
*   Research arms written against the already-counted `{read}`. `已读 {read} 封` prints
    `已读 12 封邮件 封`.
*   The `list_answer` lead sentences and the failed-batches suffix.
*   `kind_label` for `statement` and `contract`.
*   `empty_answer_hint`, the lens-form confirmation, and both shared-doc mails.

Cites: §4, "and the related lines"; items 9–12.

**M11. `kind_label` is not exhaustive.**
*   `_ => ""` means adding `Zh` compiles and yields empty tags.
*   Correct the "compiler lists them" claim.
*   Switch `attachment_suggestions.rs:1236` and `open_draft.rs:148` tests to `Language::ALL`.
*   Use one table-test pattern for every per-language function (including the string-keyed
    ones): output non-empty and different from English for every `Language::ALL`.

Cites: §4, "Every exhaustive `match` over `Language` gains a `Zh` arm; the compiler lists
them".

**M12. Add a Risks & Mitigations section (H2).**

Cover:
*   Translation drift and the quality model ("agent-translated, community corrections
    welcome"; nobody on the project reads Chinese).
*   Small models ignoring the language instruction.
*   Fonts on Linux.
*   The CJK glyph form.
*   Help lookup returning nothing for Chinese questions: the planner page-intro sibling fetch
    is empty for `zh`, and FTS and nomic miss Chinese queries.
*   The Memory bug (M3).
*   Security: none.

Cites: whole document; feature-spec-standard "Risks & Limits".

**M13. Measure the retrieval gap that decides OQ3.**
*   Add a CLI step: a retrieval-dependent question in Chinese, then in English, with
    `--trace`.
*   Record the result in the decision entry.

Cites: Non-Goals, "Chinese-aware search"; Open Question 3.

**M14. Mixed scripts in dates.**
*   `src/lib/intl.ts` `formattingLocale` makes `zh` plus region `TW` into `zh-TW` (Traditional
    weekday and AM/PM words).
*   Emit `zh-Hans-<region>` for `zh`, with a unit test.

Cites: §2; Open Question 1.

**M15. `<html lang>` needs one listener.**
*   Language also changes in the mount reconcile (`useUiLanguage.ts:45`).
*   Register `i18n.on('languageChanged', …)` once in `initI18n` (`src/i18n/index.ts`).
*   Name the test file.

Cites: item 14, "applied in `main.tsx` … and in `setLanguage`".

**M16. Calibrate unsupported claims.**
*   Drop "The PR author had no Rust toolchain …" or attribute it to the PR description.
*   Turn "in good shape / reads naturally" into "a 30-string sample found no mistranslations".
*   Change "naming the script stops models …" to "is intended to steer".
*   Replace "the AI output is the product" with "cannot meet Goal 3".
*   Remove Alternative C's "pending OQ3" (it is a different question). Give it a standalone
    rationale.
*   Drop the "Rejected by author" attributions.
*   Tie the font caveat to a place that exists whatever OQ3 decides.

Cites: The Problem item 1 and closing paragraph; §1; Alternatives B and C; NFR Fonts.

**M17. Fix verification precision.**
*   Goal 5 versus `scripts/gates.sh:52`: `push` = `rust-test clippy clippy-desktop outdated vitest`.
    tsc and biome belong to `commit`.
*   `make check` is `npm run check`.
*   "No regression" needs a baseline: a smoke run on `main`, with no case going from pass to
    fail.
*   The clipping-check rationale is backwards. The risk is full-width glyphs and line height.
*   CUJ 2: `LANG` does not affect `sys_locale` on macOS. The fallback is the unit tests, and
    CUJ 2 is recorded as unit-verified.

Cites: Goal 5; Verification Plan.

**M18. Fix structure.**
*   Promote Additional Resources and Future Improvements to H2 and make the `---` rules
    consistent.
*   Cite DECISIONS entries by dated heading.
*   Docs claims: quote the sentences instead of line numbers. Give the es/fr/de siblings and
    the exact wording of the "help docs in four languages" note.
*   Check e2e cases behind `claims.toml:814` (`feat-interface-1`).

Cites: *Additional Resources*; item 19.

### 🟢 Nits

*   **N1.** `preferences.rs` has two four-language error strings (145 `ui_language`, 150
    `ai_output_language_v2`).
*   **N2.** `from_pref`:
    *   Keep only `zh`, `zh-*`, `zh_*` (and maybe `chinese`); drop the speculative CJK names.
    *   No special branch is needed.
    *   Update the enum doc, the `PREF_*` doc comments and `ALL: [Language; 5]`.
*   **N3.** Item 11's new placeholder test is redundant with
    `every_language_names_the_document_and_the_sharer`.
*   **N4.** Item 15 needs the `SUPPORTED_LANGUAGES` import. Add a `zh` row to
    `privacyPolicy.test.ts`.
*   **N5.** Item 13: pick one test file. Three exist: `AiSettings.{embedding,scroll,server}.test.tsx`.
*   **N6.** Complete the keyword-gap inventory, as docs only:
    *   `chat/routing.rs`
    *   `chat/mod.rs` stop words
    *   `thread_clean::is_mobile_stub` (发自我的 iPhone)
    *   quote headers
    *   junk lexicons
*   **N7.** Rollback leaves Chinese attachment-rule tags and names as user data.
*   **N8.** Comprehension contradictions:
    *   §2 "no change" vs item 14.
    *   Release-note versions are not named in the FeatureRange.
    *   "Same Han-ratio rule" covers two modes.
*   **N9.** Style: "half Chinese", "most Traditional readers", scare quotes, "about 2,766",
    "No effect" → "Negligible", "lives here", "small helper", Goal 7's mechanism (parity test
    and `releaseNotes.test.ts`).
*   **N10.** Add a one-line pointer for tooling ("see root `CLAUDE.md`") instead of a glossary.
*   **N11.** Map CUJs to Goals: CUJ 4 covers 4 of Goal 4's 7 string families. Align the
    diagram with the §4 tables.
*   **N12.** Future Improvements:
    *   Record the trigram side-table option (Han rows only) as the search path.
    *   Reword the search non-goal around scope.
    *   Record the exhaustive-`Language` refactor of the string-keyed functions.

## Declined (Stage 8 ruling)

| Recommendation | Source | Why declined |
| :--- | :--- | :--- |
| Fix the Memory-settings bug in this spec | critic/design #2 | Pre-existing, affects every language; separate `fix/` PR (kept as M3 known gap) |
| `chinese: 'zh'` legacy-map entry; CJK names in `from_pref` | critic/design #2, plan §1 | Legacy values are migrated once at startup; nothing stored can be Chinese |
| Exhaustive `Language` refactor of string-keyed functions | inventive #1 | Changes signatures for all languages; table test (M11) covers the risk |
| Generate `languages.json` from the Rust enum | inventive #2(b) | Codegen frontend-only contributors cannot run; CUJ 1 + `validate_pref("zh")` test catch drift |
| Help-docs `zh → en` fallback and Chinese `app_help` eval | critic/design #5 | Reopens a deferred subsystem; same root cause as search; recorded as a risk (M12) |
| Extend/guard `tool:` for zh by default | style #9, critic/design #6 | Spanish-only rule; developer decision (B1/M7) |
| Define all tooling and project terms inline | comprehension #3, #6 | Readers have `CLAUDE.md`; a pointer suffices (N10) |
| Normalize stored prefs to `as_code()` | critic nit 12 | Changes stored data for every language |
| Linux `Recommends: fonts-noto-cjk` | inventive nit 4 | 50–100 MB for every Linux user; announcement undecided |
| Simplified/Traditional script probes in evals | critic/design #3, style #3 | New hard detector to back one sentence; reword the claim instead |

## Contested

*   **Style (stage 9) #1:** "features.md line 463 is about dark theme; the sentence is at
    454". This is false. Line 463 on `main` is "Split or full-width inbox layout, and a UI
    available in English, Spanish, French and German." The advice to quote sentences instead
    of line numbers stands (M18).

## Traceability matrix

| Action | Raw findings |
| :--- | :--- |
| B1 | IR #1; codebase #2; comprehension #2; style-9 #6, #11; intermediate #4 |
| M1 | zoom-out nit 5; critic/design #1; IR #2; codebase #1 |
| M2 | zoom-out #1; IR #5; codebase #3, #4; critic/design nit 9 |
| M3 | critic/design #2 (orchestrator-verified); intermediate #1 |
| M4 | IR #8; codebase #5 |
| M5 | critic/design #3; structural #2; IR #4, #9; codebase #6; style-9 #2; comprehension #8; zoom-out nit 8; IR nit 15; intermediate #8 |
| M6 | IR #6; codebase #8 |
| M7 | zoom-out #2; critic/design #6; codebase #9; intermediate #4; comprehension #7 |
| M8 | IR #7; codebase nit 17 |
| M9 | zoom-out #3; intermediate #5; IR nit 17; comprehension #5 |
| M10 | IR #3, #10; codebase #10 |
| M11 | critic/design #4; inventive #1 (as table test); intermediate #2 |
| M12 | structural #1; critic/design #5, #7; zoom-out nit 9; inventive nit 3; style #5 |
| M13 | zoom-out #4 |
| M14 | critic/design #8 |
| M15 | zoom-out nit 7; codebase #7; IR nit 13; comprehension #4 |
| M16 | style #1–#6; structural #3 |
| M17 | comprehension #1; structural nit 5; codebase nit 15, 16; style-9 #3, #4, #5, #12 |
| M18 | structural #4, nit 7, nit 8; style-9 #1; comprehension #10; codebase nit 18 |
| N1–N12 | structural nit 6; codebase nit 11–14; zoom-out nit 6, nit 10; critic/design nit 10, 11, 13, 14; comprehension #4–#11; style #7–#18; style-9 #7–#14; structural nit 9, 10; inventive #3 |
