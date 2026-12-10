# Stage 5 — Initial Zoom Out Review

Target: `docs/superpowers/specs/2026-12-10-chinese-ui-language-design.md` (full file).
Reviewers: `egm-zoom-out` (zoom-out-standard), `egm-inventive-catalyst` (Mode: REVIEW).
GoldfishContext: main snapshot at `9d48212f`, PR #241 catalogs, `docs/DECISIONS.md`.
Isolation note: reviewers ran as general-purpose subagents told to read the EGM personas (the
plugin's registered reviewer types were not loaded in this session), so they did not carry
`omitClaudeMd`.

## Zoom Out (Skeptical Architect)

**Verdict:** passes context sufficiency and stays on the root problem. Inventory verified
against the snapshot: the exhaustive `match Language` sites are exactly the 9 files in
section 4's first table; the string-keyed `_ =>` sites are exactly `cancel.rs` and
`research/{mode,notes,prompts}.rs`; the `AiSettings.tsx` regex, `AiSharedPreferences`,
`errors.test.ts`, `validate_pref` and `get_system_locale` are as described.
No Blockers; 4 Major, 6 Nit.

1. **Major — CUJ 3 / Goal 3 contradict how reply drafts work.** Reply drafts follow the
   language of the message answered (`services/emails/drafts.rs`: `reply_language()` →
   `translation::detect_text_language` → `language_rule()`); only new drafts
   (`build_new_draft_prompt`) use `resolve_ai_language`. A reply to an English thread stays
   English by design. Restate: new drafts and chat follow the AI language, replies follow
   the thread. The reply path names the language via
   `translation::language_name_for_prompt("zh")` = "Chinese", not "Simplified Chinese";
   say so explicitly.
2. **Major — Problem 4 / section 7 misplace the terminology rules and leave the root cause.**
   The rules live in tracked `src/CLAUDE.md:118` (path list `src/locales/{en,es,fr,de}`),
   which must be edited; it also pins "Logs" in English (Spanish `settings.json:276`), which
   the design does not mention. `tool:` is a Spanish-only rule (fr `outil :`, de `Tool:`),
   so extending it to zh is a new decision. `chat:reasoning.trace.kind.tool` (`tool_call:`
   in en/fr/de) is translated by the PR to `工具调用：` and not covered. Structural fix: a
   vitest next to the parity test that fails when a non-English value drops "Embedding" or
   "Logs" where English has them, and checks pinned trace labels — contributors never read
   agent docs.
3. **Major — Back-filling release notes is YAGNI.** `releaseNotes.ts` shows nothing on a
   fresh install and only versions between last-seen and current in the active language; no
   user ran an earlier build in Chinese; `releaseNotes.test.ts` requires only the current
   version. Ship one `zh.md` for the release that adds zh; drop the four back-fills and the
   PR's two old files.
4. **Major — The design does not measure the gap that decides the announcement.** CUJ 3
   uses "summarize today's email", which avoids retrieval. Add a CLI step on the demo DB: a
   retrieval-dependent question in Chinese and the same in English, with `--trace`; record
   the result in the decision entry (feeds Open Question 3).
5. **Nit — Footer.** `thread_clean::is_app_footer` also matches the label line
   (`format!("{} EmailOps", footer_prefix(language))` over `Language::ALL`), so
   `thread_clean` is a third consumer. Simpler: return the whole label line per language
   with the brand embedded, shared by plain, HTML and `thread_clean`.
6. **Nit — `from_pref` CJK names are speculative.** Names exist for legacy stored values;
   no build stored a Chinese name. `zh`, `zh-*`, `zh_*` (and maybe `chinese`) suffice.
7. **Nit — `htmlLangFor` in two places.** One i18next `languageChanged` listener where
   i18n is initialised covers both; item 14 is lower-level than the rest of the plan.
8. **Nit — Han-ratio rule duplicated in two eval modules.** Put one `han_ratio(text)` in a
   shared eval utility; thresholds belong in code.
9. **Nit — Quality model unstated.** Nobody on the project reads Chinese; the parity test
   checks keys, not quality. The decision entry should state: agent-translated, community
   corrections welcome.
10. **Nit — Non-goal list incomplete.** `thread_clean` input heuristics (`is_mobile_stub`,
    quote headers) and junk lexicons have no Chinese; name them in the keyword-lists
    non-goal.

## Inventive Catalyst

1. **Major — False compromise: string-keyed functions keep a silent English fallback.**
   `cancelled_answer` (`cancel.rs:72`), `list_answer` (`research/mode.rs:62-126`),
   `render_match_list` (`research/notes.rs:376`) and the cancelled note
   (`research/prompts.rs:212`) match on `&str` with `_ =>` English — the same silent
   degradation that hid Problem 1. Resolution (inversion): parse to `Language` at the caller
   and match exhaustively without `_`. Liability: a few signature changes; callers and tests
   need a parse step.
2. **Major — Two sources of truth for the language list, kept in sync by hand.**
   `SUPPORTED_LANGUAGES` (`resources.ts:90`) vs `Language::ALL`; nothing ties them, and PR
   #241 broke at exactly that seam. Resolution: (a) a contract test comparing the two in
   order, or (b) generate a `languages.json` from the enum and import it. Liabilities: (a)
   brittle text parse of a TS file; (b) a codegen step frontend-only contributors cannot run.
3. **Nit — Search deferral rests on a false premise.** "Changes indexing for every user" is
   true only for replacing the tokenizer; a `trigram` side table for Han rows, routed by a
   Han check on the query, leaves other users untouched. Reword the non-goal around scope;
   record the side-table option. Liabilities: second index to sync, backfill migration,
   larger index, merged ranking.
4. **Nit — Linux CJK fonts.** Declare a soft dependency (`Recommends: fonts-noto-cjk` or
   rpm equivalent) instead of only a release note. Liability: 50–100 MB pulled for every
   Linux user on default apt; per-distro metadata.

No other false compromise detected.
