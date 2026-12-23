---
name: analyze-bug-patterns
description: Analyze past bugs fixed over time across git history and local Claude Code session transcripts, identify why defects still slip past tests and gates, and produce a self-contained interactive HTML report with prioritized, structural workflow improvements. Use whenever the user asks to analyze past bugs, audit defect trends or regressions, review previous Claude sessions for quality gaps, or figure out how to stop shipping new features with bugs.
argument-hint: "[--since YYYY-MM-DD] [--out <report.html>]"
allowed-tools: Bash, Read, Write, Grep, Glob
---

# Analyze Past Bugs & Agent Quality Patterns

Diagnose **why** bugs keep reaching `main`, releases, or manual smoke testing — even when TDD, linters, and verification harnesses are active — and produce an evidence-backed, interactive HTML report with structural workflow upgrades.

This skill is **read-only with respect to repository code**: it never edits application files during the analysis. It relies on deterministic Python scripts (`scripts/collect_metrics.py` and `scripts/render_report.py`) so every count, ratio, and chart is reproducible rather than hand-estimated.

## Hard Rules

1. **Deterministic counts vs. heuristic estimates.** Never invent commit counts, PR counts, or test-presence totals by hand: every count comes from `<out>/metrics.json`. Root-cause and session-trigger percentages are reproducible keyword/pattern **heuristic estimates** — label them explicitly as estimates in the report, never as exact ground truth.
2. **Reconcile buckets honestly.** Always separate **escaped product-bug PRs** from **security/audit hardening**, **dependency/CVE bumps**, **CI/tooling fixes**, and **in-branch iteration fixes**. Never inflate defect counts by lumping dependency bumps or test-harness tweaks into product bugs.
3. **Strict privacy.**
   - Never open, query, or copy data from any mail database (`*.db`, `*.sqlite`), `private-evals/`, or application data directories.
   - Never include real email addresses, personal names, email subjects, or contributor names in intermediate notes, the HTML report, or your chat reply. Use roles ("developer", "external user", "independent reviewer").
   - `scripts/render_report.py` enforces a zero-email-address guard on the final HTML and aborts if any unmasked address appears.
4. **Prose rules are a last resort.** Prefer improvements that turn recurring bug classes into **automated architectural tests**, **pre-merge adversarial diff reviews**, **shared hostile-input contract fixtures**, or **e2e reality modes** rather than adding more paragraphs to `CLAUDE.md`.
5. **Check what already exists first.** Before recommending a gate, skill, or workflow change, inspect `CLAUDE.md`, `lefthook.yml`, `scripts/gates.sh`, `.claude/agents/`, and `.claude/skills/` so recommendations build on existing infrastructure and never contradict project constraints.

## Phase 1 — Collect Deterministic Metrics

Choose a scratch directory for intermediate JSON (`<scratch>`, e.g. under `$TMPDIR/bug-analysis`) and a focus window (`--since`, default 90 days ago):

```bash
python3 .claude/skills/analyze-bug-patterns/scripts/collect_metrics.py \
  --repo . \
  --since YYYY-MM-DD \
  --out "<scratch>/metrics.json" \
  --timelines-out "<scratch>/timelines.json" \
  --summary
```

Useful flags:
- `--project-match <substr>`: override which directories under `~/.claude/projects/` are scanned (defaults to the repository's base name, resolving linked worktrees automatically).
- `--exclude-match <csv>`: comma-separated substrings to skip (default: `landingpage,scratchpad,coordination,work-item`).
- `--bucket-overrides <json>`: optional JSON map of PR number or branch name to PR bucket (`product_bug`, `audit_hardening`, `dep_security`, `ci_tooling`) when generic branch patterns misclassify a PR.
- `--skip-sessions`: run git-only analysis when no local Claude Code transcripts exist.

Read the printed summary and inspect `<scratch>/metrics.json`. Verify that all totals reconcile before moving to Phase 2.

## Phase 2 — Qualitative Deep Dive

Numbers alone only tell you *where* bugs landed; reading the evidence tells you *why* they bypassed existing defenses.

1. **Inspect existing defenses.** Skim `CLAUDE.md`, `lefthook.yml`, `scripts/gates.sh`, `.claude/agents/`, and relevant `.claude/skills/` to list which invariants are already enforced automatically (these are your proven "what already works" proof points).
2. **Examine top-churn Feature PRs & escaped Product-Bug PRs.** From `git.prs.top_churn_feat_prs` and `git.prs.recent_product_bug_prs` in `<scratch>/metrics.json`, read their commit subjects (and `git show --stat` / commit bodies where helpful) to see:
   - Which bugs were introduced on a feature branch and caught only after the agent declared "done"?
   - Which bugs escaped to `main`/releases and required follow-up fix PRs?
   - Which files appear repeatedly in `git.top_code_hotspots`?
3. **Read sanitized session timelines.** Open `<scratch>/timelines.json` (email addresses are already masked to `<email>` and system wrappers stripped). For the 4–6 highest-signal feature and bug-fix sessions, trace:
   - What tools/skills ran *before* handoff (TDD, `gate-runner`, `verify-emailops`, EGM, evals)?
   - What caught the bugs *after* handoff (developer live testing, screenshots, external/adversarial code review, GitHub issues, CI)?
   - Did a second independent review catch bugs that author-written tests missed?
4. **Check prior audit/review artifacts (if present).** If the project has recent code-review or workflow-audit reports in its artifacts library, read them for context so this report complements rather than duplicates them.
5. **Group defects into 4–6 structural blind spots.** Go past surface labels ("frontend", "sync") to root mechanisms — for example:
   - Author-bias TDD without post-implementation adversarial diff review
   - Cross-path / sibling-invariant drift ("fixed in path A, missed in sibling path B")
   - Hostile real-world providers/inputs vs. polite in-memory test fakes
   - Async lifecycle, race conditions, cancellation, and undo sequences
   - Synthetic demo/test environment vs. production reality (scale, fresh install, release CSP)
   - Security boundary assumptions (denylists vs. allowlists) and multi-topic branch drift

## Phase 3 — Author Verified Narrative JSON

Write `<scratch>/narrative.json` with this exact structure (plain text strings only — `render_report.py` HTML-escapes all values):

```json
{
  "eyebrow": "Project · Engineering Quality & Defect Retrospective",
  "title": "Why Bugs Still Ship — and How to Upgrade the Agent Workflow",
  "subtitle": "One-sentence scope summary naming commit, PR, and session counts.",
  "verdict_bullets": [
    "Lead finding backed by exact metrics from metrics.json.",
    "Why defects escape despite existing TDD/gates.",
    "Highest-leverage structural fix."
  ],
  "improvements": [
    {
      "priority": "P0",
      "title": "Short imperative title",
      "detail": "Concrete implementation shape (file, gate, or workflow step).",
      "evidence": "Specific PRs, commits, or percentages from metrics.json.",
      "mechanism": "review gate | static gate | contract tests | e2e harness | skill",
      "effort": "Very low | Low | Medium"
    }
  ],
  "blind_spots": [
    {
      "title": "Structural blind spot name",
      "badge": "Impact or share (e.g. 23.8% / 76 fixes)",
      "summary": "One-line root mechanism.",
      "bullets": [
        "Concrete historical evidence (PR/commit/module, privacy-safe)."
      ]
    }
  ],
  "case_studies": [
    {
      "title": "PR #N · Feature name",
      "badge": "5 review bugs",
      "context": "What the agent ran before handoff.",
      "bullets": [
        "What escaped and how it was caught."
      ]
    }
  ],
  "what_works": "One paragraph naming existing gates/tests that visibly suppressed bug classes.",
  "blueprints": [
    {
      "title": "Blueprint A · Short name",
      "summary": "Goal and trigger condition.",
      "items": ["Concrete step or check 1", "Concrete step or check 2"]
    }
  ],
  "next_steps": [
    "(Recommended) Quick-win implementation package...",
    "Full structural package...",
    "Keep as report only."
  ],
  "limits": [
    "Explicit scope, classification heuristics, and counting limits."
  ]
}
```

Before rendering, cross-check every number, PR number, commit hash, and percentage in `<scratch>/narrative.json` against `<scratch>/metrics.json`. Fix any discrepancy immediately.

## Phase 4 — Render & Deliver the Report

Choose the output HTML path:
- If working from a local desk (`.bahia-artifacts/` exists or is specified in session context): `.bahia-artifacts/bug-patterns-analysis-<YYYY-MM-DD>.html`
- Otherwise: the `--out` path requested by the user, or a non-tracked report directory (never commit generated reports into git unless explicitly asked).

Render the self-contained HTML report:

```bash
python3 .claude/skills/analyze-bug-patterns/scripts/render_report.py \
  --metrics "<scratch>/metrics.json" \
  --narrative "<scratch>/narrative.json" \
  --out "<output-report-path>.html"
```

Verify exit code `0` (confirms the zero-email privacy guard passed). Then reply concisely in the user's language with:
1. A clickable `file://` link to the HTML report.
2. The headline verdict (3–4 bullets with exact numbers).
3. The top P0/P1 improvements.
4. Numbered next-step options so the user can choose whether to implement any package.

## Testing the Skill Scripts

Run the unit tests after editing any script in this skill:

```bash
cd .claude/skills/analyze-bug-patterns/scripts && python3 -m unittest -v test_analyze_bug_patterns
```
