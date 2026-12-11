# Stage 8 — Intermediate Zoom Out

Target: full spec. Audited: `zoom_out_report.md`, `comprehension_report.md`,
`critic_report.md`. Reviewer: `egm-zoom-out` (zoom-out-standard), GoldfishContext main
snapshot.

**Verdict:** still on the root problem (make `zh` a real member of the language set on both
sides; docs and search deferred). No earlier finding is applied yet. Applying all of them as
written would drift four ways: fold two pre-existing all-language bugs into this spec; add two
refactors that change en/es/fr/de (against the spec's own Non-Goal); partly reopen the
help/search Non-Goals; bring in a cross-locale terminology policy by default instead of by
decision. Two reviewer conflicts. 0 Blockers, 5 Major, 4 Nit.

1. **Major — Do not fix the Memory-settings bug (Critic/Design #2) in this spec.** Confirmed
   real (`memory/config.rs` default `"English"` written back unconditionally;
   `resolve_ai_language` reads the legacy key before `ui_language`), but it is a `fix/` change
   for every language. Name it as a known gap or prerequisite PR; make the CUJ 3 CLI check run
   on a DB where the key is unset. Drop the `chinese: 'zh'` legacy-map advice (legacy values
   are migrated once at startup) and, for the same reason, the CJK names in `from_pref`.
2. **Major — Do not apply Inventive #1 (exhaustive `Language` refactor of string-keyed
   functions).** It changes signatures and callers for all five languages. One table test does
   the job: iterate `Language::ALL`, call with `as_code()`, assert output differs from English
   (or non-empty for `kind_label`). Keep the refactor as a Future Improvement.
3. **Major — Inventive #2(b) codegen is over-engineering; Critic/Design #5 help fallback is
   scope creep.** If a cross-check is wanted, a Rust test comparing `src/locales/*` directory
   names with `Language::ALL`. Record the help degradation as a known gap under the search
   Non-Goal and in the retrieval measurement; do not build a fallback.
4. **Major — Reviewer conflict on `tool:`.** The rule is Spanish-only (`src/CLAUDE.md`); fr/de
   translate the label. Make it an explicit developer decision (Open Question). Scope any
   vitest guard to existing all-locale rules ("Embedding(s)", "Logs"). The only needed edit to
   `src/CLAUDE.md` is the `{en,es,fr,de}` path list.
5. **Major — Dropping release-note back-fills is right but incomplete.** `package.json` is
   `0.7.0` and `releaseNotes.test.ts` requires the current version for every supported
   language, so ship exactly `0.7.0/zh.md`; drop the other five.
6. Nit — Do not apply Comprehension #3/#6 in bulk (reviewer had no context; readers have
   `CLAUDE.md`). A one-line tooling pointer suffices. Keep Comprehension #1, #2, #4, #5.
7. Nit — Leave out Critic Nit 12 (normalize stored prefs) and Inventive Nit 4 (Linux font
   dependency): both change behaviour for all users.
8. Nit — Skip Simplified/Traditional script probes; reword the claim to "is intended to
   steer"; use one shared Han-ratio helper (per line in drafts, whole answer in shortcuts).
9. Nit — Apply as written: footer / `is_app_footer` (whole label line per language); reply
   drafts follow the thread (wording only); `formattingLocale` → `zh-Hans-<region>`; a Risks
   section with the quality model "agent-translated, corrections welcome"; the retrieval
   measurement for Open Question 3; the `push`-set correction; the completed keyword-gap
   inventory (docs only).

**Do not apply:** Critic/Design #2's fix (separate PR); `chinese: 'zh'` legacy entry;
Inventive #1; Inventive #2(b); help fallback + Chinese `app_help` eval; `tool:` extension or
guard by default; Comprehension #3/#6 in bulk; Critic Nit 12; Inventive Nit 4;
Simplified/Traditional probes; Zoom-out #3 without `0.7.0/zh.md`.
