# Stage 6 — Comprehension Test

Target: `docs/superpowers/specs/2026-12-10-chinese-ui-language-design.md`.
FeatureRange 1–412, DetailedRange 413–611. Reviewer: `egm-comprehension`, no standard, no
GoldfishContext (document read alone).

## What this proposes

The spec takes community PR #241 and makes Simplified Chinese (`zh`) a fully supported fifth
language. Today the PR only adds about 2,766 React UI strings in 20 files, and the language
cannot even be selected. The plan keeps the contributor's translation commits and rebases
them onto `main`, fills the 307 keys added since, removes 3 obsolete ones, and fixes two rule
breaks ("Embeddings" stays English; the trace label stays `tool:`). On the backend it adds
`Language::Zh` to the Rust enum so the compiler forces a Chinese arm into every exhaustive
match (notifications, outgoing footer, iTIP reply subjects, chat fallbacks, forms, shared-doc
mail, attachment-tag labels); string-keyed functions that fall back to English also get
`"zh"` arms. The AI settings regex is fixed so `zh` can be the AI output language, AI prompts
say "Simplified Chinese", the HTML `lang` becomes `zh-Hans`, a Chinese OS locale maps to `zh`
at first launch, Chinese draft and translation eval cases are added, and release/docs process
files are updated. Help docs, website, Traditional Chinese and CJK-aware search stay out of
scope.

## How the existing system works, per this document

The frontend's language list is `SUPPORTED_LANGUAGES`; a parity test enforces identical keys
and placeholders. The backend list is the `Language` enum (`En, Es, Fr, De`); `from_pref`
parses preferences, and `validate_pref` rejects an unparseable `ui_language`. Because
`setLanguage` writes the preference before switching i18next, an unparseable code blocks the
switch. The AI language comes from `ai_output_language_v2` → `ai_output_language` →
`ui_language` → English; prompts name it through `english_name()`. Backend text is chosen per
language by exhaustive enum matches or string matches with an English `_ =>` fallback. The
help lookup serves a section in the UI language when one exists, else the hit in its own
language. Search uses FTS5 `porter unicode61` plus a mostly-English embedding model.

Every section could be paraphrased; no Blocker.

## Findings

1. **Major — Goal 5 vs Verification Plan disagree on the `push` set.** Goal 5 lists `tsc` and
   biome under `push`; the Verification Plan lists them under `commit` and adds
   `cargo-outdated` to `push`.
2. **Major — Item 5 depends on unanswered Open Question 1 with no default.** Its tests are
   "the Traditional cases per the chosen answer"; TDD cannot start. State a provisional
   default or mark item 5 blocked. (Item 4 already tests `from_pref("zh-TW")` → `Zh`.)
3. **Major — Workflow tooling assumed, not introduced.** `chat --trace`, `make cli-run`,
   `make cli-eval`, `make eval-draft-cases`, `make docs-check`, the `release`,
   `maintain-docs` and `verify-emailops` skills, the `privacy-reviewer` subagent, lefthook
   guards, `npm run i18n:check`, "`CLAUDE.md` memory rules". One line each or a pointer.
4. **Nit — Section 2 says `useUiLanguage` and `main.tsx` need no change; item 14 changes
   both.**
5. **Nit — Release-note versions.** The FeatureRange never says the PR's two notes are
   0.6.17/0.6.18; item 3 is marked "(Create)" but includes the PR's existing files.
6. **Nit — Undefined project terms:** lens-form confirmation, EO Docs, `thread_clean` /
   `FOOTER_URL`, KV-prefix cache key, research mode, form-fill fallback, suggested attachment
   rules, "stored sibling", `normalize_detected_code`, stop-word detector, `expect_language`
   (existing field or new?), `claims.toml`.
7. **Nit — Rules cited without source:** the "Embeddings" rule, the Spanish `tool:` rule,
   "DECISIONS.md, 2026-09-14 and later".
8. **Nit — "Same Han-ratio rule" is two rules** (per-line with reverse check vs whole-answer);
   the reverse check's effect on existing non-Chinese draft cases is not discussed.
9. **Nit — Vague phrases:** "check uniqueness" (of what), "and the related lines", rows
   "translated from the English arm" without proposed text.
10. **Nit — Fragile line numbers** in item 19; quote the sentences instead.
11. **Nit — Alternative C** assumes the reader knows agents translate; "three" = the three
    non-English languages.
