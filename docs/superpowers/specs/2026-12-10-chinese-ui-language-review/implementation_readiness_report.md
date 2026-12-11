# Stage 9 — Implementation Readiness Test

Target: `docs/superpowers/specs/2026-12-10-chinese-ui-language-design.md`, DetailedRange lines
413–611. Reviewers (single pass): `egm-implementation-readiness` and `egm-codebase-details`
(implementation-readiness-standard), `egm-style`. GoldfishContext: main snapshot `9d48212f`,
PR #241 catalogs.

Orchestrator verification notes: `docs/site/en/features.md:463` *is* the language sentence
(style finding 1's "line 454" is wrong; its "quote instead of line numbers" advice stands).
`ChatTrace` has no system-prompt field (codebase Major 3 confirmed).

## Implementation Readiness (egm-implementation-readiness)

**Verdict: not ready — 1 Blocker, 9 Major.** Most cited names exist as described
(`Language::ALL`, `from_pref`, `validate_pref`, `get_system_locale`, `footer_prefix`,
`Texts::for_language`, `texts_follow_the_ui_language`, `itip_reply_subject`,
`empty_answer_hint`, `cancelled_answer`, `list_answer`, `render_match_list`, `kind_label`,
`KIND_KEYWORDS`, `every_kind_has_a_tag_in_every_language`, `language_heuristic`,
`make eval-draft-cases`, `translation_eval`, `npm run i18n:check`).

1. **Blocker — Open Questions 1–3 unresolved and the plan depends on them** (preamble "Open
   Question 2 decides whose"; item 5 "the Traditional cases per the chosen answer"; item 21).
   Resolve; put the exact expected value per Traditional tag into item 5.
2. **Major — Item 6 misses `thread_clean.rs`; the build breaks.** `thread_clean.rs:30` imports
   `footer_prefix`; `is_app_footer` (612–618) matches `"{prefix} EmailOps"` over
   `Language::ALL`; line 439 uses it to find `--`. Add the file; build the expected line from
   the new footer helper; regression test there.
3. **Major — Item 10: "封" printed twice; several lines lack text.** `{read}` is already
   `counted(read, …)`, so `已读 {read} 封` → `已读 5 封邮件 封`. Give every arm verbatim against
   the counted value (e.g. `已读 {read}，共 {batches} 批。`, `在已读的 {read} 中，没有会话回答你的问题。`,
   `{conversations}（{email_count}）回答了你的问题。`, ` 有 {failed_batches} 批未能读取。`).
4. **Major — Translation eval filter matches nothing.** `evals/translation.rs:180-181` filters
   by exact id; `--case zh` fails. Give ids, full YAML (`target`, `expect_not_contains`) and
   one command per id.
5. **Major — CUJ 3 reply-draft language contradicts `drafts.rs`** (`reply_language` →
   `language_rule`, detected language of the answered message; `language_name_for_prompt("zh")`
   = "Chinese"; `missing_fact_example` has no Chinese arm). Correct CUJ 3 or add a `drafts.rs`
   item.
6. **Major — "Every step keeps the commit gates green" is false for items 4–12.** Adding
   `Language::Zh` breaks 10 exhaustive matches at once. Define items 4–12 as one atomic phase
   (tests first across files, then variant + all arms).
7. **Major — Item 1 "Embedding" restore list ambiguous.** `向量` sometimes translates
   "embedding" (`dashboard.json` `embeddings`, `chat.json:172` `embedding: 向量化`,
   `notifications.json:19-20`) and sometimes legitimately "vector" (`chat.json:147`,
   `chat.json:173` `vectorSearch`, `auth.json:139`); 42 hits. List exact keys and targets; add
   `chat:…kind.tool` → `tool_call:`; name translation and review method.
8. **Major — CUJ 3 CLI check cannot run as written.** No CLI command sets a preference;
   `make cli-run` defaults to `.emailops-data/`; the demo DB is shared across worktrees. Give
   data dir, how to set the pref on a scratch copy, and reset.
9. **Major — Item 16 script check vs existing `is_foreign_line` undefined** (replace or OR?;
   no minimum length for non-`zh`; "letters" undefined; no signature, no fixture YAML).
10. **Major — Chinese literals left to the implementer.** `statement`/`contract` labels;
    `empty_answer_hint`; lens-form confirmation; both shared-doc mails. Give all verbatim.
11. Nit — `preferences.rs:150` (`ai_output_language_v2` error) also lists four languages.
12. Nit — Item 13: pick one test file; no existing test covers language; say whether the
    legacy map gets `chinese`; import `isSupportedLanguage`.
13. Nit — Item 14: language also changes in the mount effect (line 45) and `initI18n`
    (`i18n/index.ts:45`); one `languageChanged` listener; name the module.
14. Nit — Item 2: `src/lib/privacyPolicy.test.ts` (per-language URL table) not listed.
15. Nit — Item 17: a Chinese answer to an en/es/fr/de rubric passes as "too short"
    (`total < 3`).
16. Nit — Item 19: es/fr/de sentences and note wording not given; `make docs-check` vs
    `maintain-docs` skill — pick one.
17. Nit — Item 3: if `package.json` bumps before merge, more `zh.md` are needed.
18. Nit — `make check` is `npm run check` (biome, tsc, `test:all`, clippy), not "Rust, all
    features".

## Codebase Details (egm-codebase-details)

**Verdict: not ready — 2 Blocker, 8 Major, 8 Nit.** Verified: 20 catalogs; 307 missing keys
match section 5; the 3 extra keys are `attachments:toolbar.downloadedLog`,
`attachments:toolbar.downloadedToast`, `compose:attachFromDraftHint`; 42 values contain 嵌入/向量;
all cited functions, tests, Makefile targets (`check`, `gates`, `eval-draft-cases`, `cli-run`,
`cli-eval`, `docs-check`, `dev-fresh`) and docs lines exist.

1. **Blocker — Item 6 breaks `thread_clean.rs` (not in the file list).** Imports
   `footer_prefix` (line 30); `is_app_footer` matches `"{prefix} EmailOps"` (line 617). Add the
   file; rebuild the matcher as trimmed `"{before} EmailOps {after}"`.
2. **Blocker — Open Question 1 unresolved; items 5 and 21 depend on it** (OQ2/OQ3 likewise).
3. **Major — `translation.rs` names Chinese "Chinese".** Reply drafts and explicit translate
   go through `language_name_for_prompt` / `LANGUAGE_NAMES` (`("zh","Chinese")`), not
   `english_name()`; `missing_fact_example` falls back to `[date]`. Change the entry and list
   the file, or record the gap.
4. **Major — CUJ 3 expects draft behaviour the code lacks** (`drafts.rs:143-176`: replies
   follow the answered message; only new drafts use `resolve_ai_language`, line 576).
5. **Major — CUJ 3 CLI check cannot run.** `ChatTrace`/`LlmCallTrace` carry no system-prompt
   text (*orchestrator confirmed: no `system_prompt` field in `models/mod.rs`*); `make cli-run`
   is not the demo DB (`make cli-demo` is); CLI config only writes `cli_` keys; a raw write
   changes the shared demo DB.
6. **Major — Translation eval command wrong:** exact-id filter; no root `Cargo.toml` (needs
   `cd src-tauri`); case ids unnamed.
7. **Major — Item 14 misses the mount-time reconcile** (`useUiLanguage.ts:45`). Register one
   `i18n.on('languageChanged', …)` in `initI18n` (`src/i18n/index.ts`); name module and test
   file.
8. **Major — Item 4 cannot be a green checkpoint alone**; items 4–12 + `thread_clean.rs` are
   one phase. Say whether vitest is red between items 1–3 and the release notes.
9. **Major — Process files hard-coding four languages not updated:** `src/CLAUDE.md:118`
   (`{en,es,fr,de}`; `tool:` rule Spanish-only) and
   `.claude/skills/build-ai-feature/SKILL.md:295` (new strings in en/es/fr/de).
10. **Major — Unfixed choices and texts:** item 13 test file (three exist:
    `AiSettings.{embedding,scroll,server}.test.tsx`); item 14 test file; Han-ratio helper
    location; research lead sentences (`mode.rs:84-110`) without Chinese; `已读 {read} 封` →
    `已读 12 封邮件 封`.
11. Nit — "exact-match branch before ASCII normalization" unnecessary (lowercase/strip_accent
    leave Han unchanged); also update enum doc comment (`i18n.rs:22-24`), `PREF_*` doc comments
    (151, 160), `ALL: [Language; 5]`.
12. Nit — Two error strings in `preferences.rs` (145, 150).
13. Nit — Item 11's new test is redundant: `every_language_names_the_document_and_the_sharer`
    (`mail_text.rs:72`) already iterates `Language::ALL`.
14. Nit — Item 15 needs the `SUPPORTED_LANGUAGES` import; add a `zh` row to
    `privacyPolicy.test.ts`.
15. Nit — `make check` = `npm run check` (biome, tsc, cargo test + clippy default features,
    vitest).
16. Nit — `LANG=zh_CN.UTF-8` does not affect `sys_locale` on macOS (CFLocale).
17. Nit — List the 42 嵌入/向量 keys so no judgement calls remain.
18. Nit — PR release-note files unverifiable from the snapshot; `claims.toml:814`
    (`feat-interface-1`, `app = true`) may run e2e cases that hard-code four languages.

## Style (egm-style)

No Blockers; 5 Major, 9 Nit. Verified: `form_turn.rs`/`turn.rs` tests iterate
`Language::ALL`; `open_draft.rs:148` lists four; `draft_cases.rs` and
`metrics.rs::language_heuristic` use stop words; `normalize_detected_code` maps `zh`.

1. **Major — Item 19 line number wrong.** `features.md:463` is about dark theme; the language
   sentence is at 454. Quote the sentences instead; name the es/fr/de siblings; give exact
   wording of the "help docs are in four languages" note (claims-tracked file).
2. **Major — Items 16/17 Han-ratio rule imprecise.** Define "letters" (`\p{L}`?), use one
   comparison (≥) both ways, and stop calling per-line and whole-answer "the same rule" —
   one named helper, two call modes.
3. **Major — "No regression in the other languages" has no baseline.** Name a baseline run on
   `main` and a pass criterion (no case moves pass → fail).
4. **Major — Clipping check's stated reason is backwards** ("Chinese strings are shorter").
   Name the real risk (full-width glyphs, line height) or drop the parenthetical.
5. **Major — "where the OS allows it" gives no fallback.** Say: else rely on item 5 unit
   tests and record CUJ 2 as unit-verified; say whether `LANG=zh_CN.UTF-8` reaches
   `sys_locale` on macOS.
6. Nit — "Open Question 2 decides whose" has no antecedent.
7. Nit — Item 13 leaves the test-file location open.
8. Nit — "A small exported helper": drop "small".
9. Nit — Item 20 "The docs phase still says four languages" → make it an instruction.
10. Nit — Item 3 "Chinese UI labels" → "labels from `src/locales/zh/*.json`".
11. Nit — Item 5: list the Traditional tags to test regardless of OQ1's answer.
12. Nit — `tsc` listed twice; drop standalone `npx tsc --noEmit` (prefer Makefile).
13. Nit — Item 1 parenthetical runs on.
14. Nit — Item 9: "cover `Zh` automatically" applies to form_turn/turn only.
