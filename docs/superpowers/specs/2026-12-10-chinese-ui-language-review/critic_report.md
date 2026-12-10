# Stage 7 — Critic Review

Target: `docs/superpowers/specs/2026-12-10-chinese-ui-language-design.md`, FeatureRange lines
1–412. Reviewers (single pass, uninterrupted mode): `egm-design` and `egm-structural`
(feature-spec-standard), `egm-style`. GoldfishContext: main snapshot `9d48212f`, PR #241
catalogs, `docs/DECISIONS.md`.

## Design (egm-design, feature-spec-standard)

0 Blockers, 8 Major, 6 Nit. Verified true: `validate_pref` rejection and write-before-switch
order; catalog numbers (307 / 3 / 2,766 / 3,070) and per-file breakdown; ~45 values translate
"Embeddings"; `chat:reasoning.trace.tool` = `工具：`; the `AiSettings.tsx` regex; the font
stack; the string-keyed function list is complete.

1. **Major — Footer change breaks footer stripping; the spec says it does not.**
   `thread_clean::is_app_footer` (~line 611) matches `FOOTER_URL` *or* a whole line equal to
   `format!("{} EmailOps", footer_prefix(language))` over `Language::ALL`. Replacing
   `footer_prefix` changes it; a Chinese line never matches the old shape. Tests
   `a_model_never_reads_the_app_footer` / `the_app_footer_is_not_what_the_sender_wrote` would
   catch it, but the plan omits the change. Add `is_app_footer` to §4; match the trimmed
   `"{before} EmailOps {after}"` line.
2. **Major — Saving Memory settings silently overrides "Same as UI" (pre-existing bug).**
   *Verified by the orchestrator:* `services/memory/config.rs` loads `ai_output_language` with
   default `"English"` (lines 186–189) and `save_config` writes it back (line 225);
   `MemorySettings.tsx:127` saves the whole config. `resolve_ai_language` reads the legacy key
   before `ui_language`, and the startup migration promotes it to
   `ai_output_language_v2 = "en"`. A `zh` user who ever saves Memory settings never gets
   Chinese AI output; affects every language today. Fix (stop writing the legacy key / empty
   default) with a regression test, or record as a known gap; add `chinese: 'zh'` to the
   legacy-name map in `AiSettings.tsx`.
3. **Major — Goal 6 has no design; current language checks pass vacuously for `zh`.**
   `metrics.rs::language_heuristic` skips unknown languages (pass); `draft_cases.rs`
   `STOP_WORDS`/`SET_PHRASES` know only en/es/fr/de; whitespace tokenization cannot score
   Chinese. Add an eval section: script-aware check (Han ratio plus Simplified-only /
   Traditional-only probes), `zh` greetings/closings (您好, 此致), case files and threads.
4. **Major — `kind_label` is not exhaustive.** It matches `(kind, language)` with `_ => ""`;
   adding `Zh` compiles and yields empty tags ("Acme · "). Its test and the `open_draft.rs`
   test hard-code four languages. Correct the claim; switch tests to `Language::ALL`; make the
   match exhaustive or assert non-empty labels for all languages.
5. **Major — Help lookup degrades more than §6 says.** The planner's page-intro fetch
   `get_help_chunk_siblings(&[(p,0)], ui_lang)` returns nothing for `zh`; Chinese queries get
   no FTS hit on Latin guides; vectors rely on English-centric nomic. Chinese help questions
   will often retrieve nothing, against the 2026-09-17 decision. Add a help fallback language
   (`zh` → `en`) for sibling fetches, a public `app_help` eval case in Chinese, and list the
   risk.
6. **Major — Repo rules and published docs still say four languages.** `src/CLAUDE.md:118` is
   tracked (not memory) and scopes `src/locales/{en,es,fr,de}`; guides claim "English,
   Spanish, French and German" (catalogued in `claims.toml`; the help RAG would tell users
   Chinese is unavailable). Update both; add a vitest guard for "Embedding(s)" and
   `chat:reasoning.trace.tool`.
7. **Major — No Risks & Mitigations; translation quality and ownership unaddressed.** No
   Chinese reviewer named for 307 keys, notes and future strings; contributor may not stay;
   small catalog models may ignore "Reply in Simplified Chinese" over English sources;
   recurring fifth-language cost. Alternative C's rejection is not a concrete trade-off.
8. **Major — Dates mix scripts for Traditional-region users.** `src/lib/intl.ts`
   `formattingLocale` returns `${language}-${region}` (2026-11-16 decision), so `zh` + `TW`
   gives `zh-TW` and Traditional weekday/AM-PM words next to a Simplified UI. Produce
   `zh-Hans-<region>` for `zh`, with a unit test.
9. Nit — Translation prompts use "Chinese" (`translation.rs` `LANGUAGE_NAMES`), and a
   Traditional email is detected as `zh` so no translation is offered to a `Zh` user.
10. Nit — Keyword-gap inventory incomplete: `services/chat/routing.rs` keywords,
    `services/chat/mod.rs` stop words (~583), `thread_clean::is_mobile_stub` (发自我的 iPhone).
11. Nit — Locale forms missing: bare `zh`, `zh-MY`, `zh_TW.UTF-8`, `zh_CN.GB2312`,
    `zh-Hant-TW`; pin each with a table test.
12. Nit — `validate_pref` stores raw tags (`zh-TW`, `中文`) the frontend then ignores;
    normalize to `as_code()` on write (pre-existing).
13. Nit — Rollback leaves Chinese attachment-rule tags/names as user data; mention it.
14. Nit — CUJ 1's glyph expectation has no check; drop it or name how `verify-emailops`
    asserts the attribute.

## Structural (egm-structural, feature-spec-standard)

No Blockers; 4 Major, 6 Nit.

1. **Major — No Risks & Mitigations section.** Required by the standard. Risks are spread
   over Non-Goals (tokenizer, retry nets), NFR Rollback, NFR Fonts and Open Question 1; some
   have no mitigation (translation drift on every string change, Japanese glyph forms, model
   answering in Traditional script — asserted, not verified). Security not addressed, not
   even as "none". Add an H2 with risk / impact / mitigation-or-accepted-gap per entry.
2. **Major — Goal 6 (evals) has no design section.** Technical Plan §1–7 never covers evals:
   which suites, which persona/mailbox, how "pass" is judged for Chinese. Add an H3 "Eval
   coverage" and an acceptance line.
3. **Major — Alternatives rationales attribute rejections to a person without a link**, and
   Alternative C's rejection is conditional on Open Question 3 (release messaging, not
   merging). State the trade-off directly; give C a standalone rationale.
4. **Major — Additional Resources and Future Improvements are H3 under NFR.** Promote to H2;
   use `---` rules consistently or not at all.
5. Nit — Goal 5's `push` set is wrong: `scripts/gates.sh:52` defines `push` as
   `rust-test clippy clippy-desktop outdated vitest`; `tsc`/biome are `commit`.
6. Nit — `preferences.rs` has two error texts listing four languages (line 145 `ui_language`,
   line 150 `ai_output_language_v2`); section 3 should mention the second.
7. Nit — Inconsistent references: DECISIONS entries without dated headings (2026-09-29
   "Suggested attachment rules tag the document kind in the UI language"; 2026-10-05
   "Bundled, translated release notes after an update…"; 2026-09-14 "Chat routing is a
   retrieval hint, never a capability gate"); PR #241 without URL.
8. Nit — Cross-reference styles differ ("section 4" vs "Technical Plan, section 6").
9. Nit — CUJs not mapped to Goals: CUJ 4 covers 4 of Goal 4's 7 string families; Goals 5–6
   have no CUJ/acceptance.
10. Nit — Diagram and section 4 tables do not line up (forms, string-keyed category absent).

## Style (egm-style)

No Blockers; 6 Major, 12 Nit. Most of the spec is dry, specific and checkable; the per-catalog
breakdown adds up (307 missing, 3 extra).

1. **Major — Unsourced claim about the contributor** (The Problem, item 1: "The PR author had
   no Rust toolchain and never ran the app"). DROP, or CALIBRATE to "The PR description
   states …".
2. **Major — Quality verdict beyond evidence** (closing paragraph: "in good shape", "reads
   naturally" on a 30-of-2,766 sample, while item 4 reports terminology errors). CALIBRATE:
   "A 30-string sample found no mistranslations; …"; drop "in good shape".
3. **Major — Untested model-behaviour claim** (section 1: "naming the script stops models
   from answering in Traditional characters"). CALIBRATE to "is intended to steer"; add a
   Simplified-vs-Traditional script check to the Chinese eval cases.
4. **Major — Alternative C is "rejected" and "pending" at once**; Open Question 3 is about
   announcement, not declining. Say "Rejected by author" with a reason.
5. **Major — Font caveat assumes a release note** that Open Question 3 may not produce. Tie
   it to OQ3 or name a place that exists either way (Display language setting, known
   limitations).
6. **Major — Slogan as reason** (Alternative B: "the AI output is the product"). Replace with
   "it cannot meet Goal 3".
7. Nit — "half Chinese" heading → "AI output and backend-written text stay in English".
8. Nit — "falls back to English or does not compile" mixes today and after-change states.
9. Nit — "should hold for Chinese" → "This spec extends the rule to Chinese".
10. Nit — OQ1 "most Traditional readers" unsourced.
11. Nit — OQ1 scare quotes around "wrong" script.
12. Nit — "DECISIONS.md, 2026-09-14 and later" open-ended citation.
13. Nit — Goal 7 cites a doc count as the mechanism; the parity test and
    `releaseNotes.test.ts` are the mechanisms.
14. Nit — Alternative A guesses user perception ("broken translation"); drop.
15. Nit — Alternative C "mostly … three languages": name es/fr/de, drop "mostly".
16. Nit — "No effect on the AI path" then describes a small one → "Negligible".
17. Nit — "about 2,766" next to an exact count.
18. Nit — "lives here" → "is implemented here".
