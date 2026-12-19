#!/usr/bin/env python3
"""Deterministic collector for git bug-fix history and Claude Code session logs.

Outputs privacy-masked JSON metrics and sanitized session timelines so the
analysis agent never has to hand-count commits, PRs, test coverage, or
session patterns. Python 3.9+ standard library only.
"""
from __future__ import annotations

import argparse
import datetime
import json
import pathlib
import re
import subprocess
import sys
from collections import Counter, defaultdict
from typing import Any, Dict, List, Optional, Sequence, Tuple

EMAIL_RE = re.compile(r"[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}")

ROOT_CAUSE_PATTERNS: List[Tuple[str, str]] = [
    (
        "Security / Privacy / CSP",
        r"\b(csp|sanitiz\w*|security|rustsec|cve-\d+|advisory|advisories|minimatch|glob|ammonia|lettre|"
        r"app.?lock|main.?password|credential|keychain|detail out of|leak|injection|escape|scheme|"
        r"confirmation|remote content|tracking pixels?|csp.*hash|sha-?256|pin.*release)\b",
    ),
    (
        "Provider & Protocol Quirks",
        r"\b(imap|gmail|outlook|icloud|workmail|graph|exchange|rrule|rdate|ics|caldav|timezone|"
        r"iana|capability|nil|internaldate|429|throttle|rate.?limit|mistral|scaleway|anthropic|"
        r"openai|ollama|lm studio|temperature|kwargs|404|probe|loopback|smtp|tls|starttls|mime|"
        r"cid:|html entit|quoted|charset|plain text|unterminated)\b",
    ),
    (
        "State / Lifecycle / Race / Undo",
        r"\b(stale|race|undo|restore|readdress|keep .* hidden|switch|switching|mount|unmount|"
        r"cache|cached|refusal|cancel|cancelled|reset|during a sync|sync-progress|re-push|"
        r"duplicate|dedup|re-extract|in one run|after startup|without reopening|already in trash)\b",
    ),
    (
        "UI / Layout / WebKit / Theme",
        r"\b(webkit|css|scroll|height|width|px|resize|drag|click outside|focus|caret|flicker|"
        r"remount|dark|theme|chrome|colour|color|wrap|narrow|visible|hidden|banner|dialog|modal|"
        r"sidebar|dock|toolbar|bar|chart|tooltip|wheel|iframe|hover|compact|density|select|"
        r"dropdown|clipboard|paste|indent|margin|pasted)\b",
    ),
    (
        "Cross-Path / Invariant Drift",
        r"\b(all accounts|archive|filtered|filter|fallback|spam and trash|exclude|include|scope|"
        r"allowlist|cross-account|multi|backup|schema|migration|not found|preview only|shortcuts|"
        r"own list|realign|fts|index)\b",
    ),
    (
        "AI / LLM / Prompt / Context",
        r"\b(cot|chain of thought|reasoning|circuit breaker|prompt|token|context|chat|tool|"
        r"planner|brief|template|instructions|language|chinese|locale|translate|eval|gemma|qwen|"
        r"llama|classify|classification|extractor|summarize|summary|search results|oldest-first|"
        r"streaming)\b",
    ),
    (
        "Build / CI / Platform",
        r"\b(windows|linux|macos|ubuntu|msi|dmg|cask|sign|signing|libp11|python 3\.9|bash 3\.2|"
        r"worktree|target|vite|demo db|mtime|vitest|clippy|outdated|ci|workflow|gitignored|"
        r"bundle|installer|aarch64|x86_64|intel|metal|cuda|vulkan|gpu)\b",
    ),
]

VERIFY_PATTERNS: Dict[str, re.Pattern] = {
    "verify_skill": re.compile(r"verify-emailops|verify\.sh|make verify", re.I),
    "review_pr_skill": re.compile(r"review-pr", re.I),
    "fix_ai_bug_skill": re.compile(r"fix-ai-bug", re.I),
    "build_ai_feature_skill": re.compile(r"build-ai-feature", re.I),
    "tdd_skill": re.compile(r"test-driven-development", re.I),
    "egm_review": re.compile(r"egm:", re.I),
    "gate_runner": re.compile(r"gate-runner|make gates|scripts/gates\.sh", re.I),
    "privacy_reviewer": re.compile(r"privacy-reviewer", re.I),
    "cli_usage": re.compile(r"make cli-|emailops-cli", re.I),
    "eval_run": re.compile(r"make eval-|cli-eval|_eval\b", re.I),
    "cargo_test": re.compile(r"cargo test|make test", re.I),
    "vitest": re.compile(r"vitest|npm test", re.I),
    "dev_prod": re.compile(r"dev-prod|contra pro|db de pro", re.I),
    "release_build": re.compile(r"build-mac|verify-mac|make verify-release|tauri build", re.I),
}

NOISE_PREFIXES = (
    "<task-notification>",
    "<local-command",
    "<command-name>",
    "This session is being continued from a previous conversation",
    "[Request interrupted by user",
    "<bash-input>",
    "<bash-stdout>",
)


def load_private_strings(repo: Optional[pathlib.Path]) -> List[str]:
    """Load clone-local `.git/info/private-strings` entries if present."""
    if repo is None:
        return []
    try:
        common = _run_git(repo, ["rev-parse", "--path-format=absolute", "--git-common-dir"]).strip()
    except subprocess.CalledProcessError:
        return []
    pfile = pathlib.Path(common) / "info" / "private-strings"
    if not pfile.is_file():
        return []
    entries: List[str] = []
    for raw in pfile.read_text(encoding="utf-8", errors="replace").splitlines():
        line = raw.strip()
        if line and not line.startswith("#"):
            entries.append(line)
    return entries


def mask_pii(text: str, private_strings: Sequence[str] = ()) -> str:
    """Mask email addresses and clone-local private strings, and normalize whitespace."""
    cleaned = EMAIL_RE.sub("<email>", text)
    for secret in private_strings:
        if secret:
            cleaned = re.sub(re.escape(secret), "<redacted>", cleaned, flags=re.I)
    return re.sub(r"\s+", " ", cleaned).strip()


def classify_commit_type(subject: str) -> str:
    s = subject.strip()
    if (
        s.startswith("Merge pull request #")
        or s.startswith("Merge branch ")
        or s.startswith("Merge remote-tracking")
    ):
        return "merge"
    if re.match(r"^revert\b", s, re.I):
        return "revert"
    m = re.match(r"^([a-zA-Z]+)(\([^)]*\))?!?:", s)
    if m:
        t = m.group(1).lower()
        if t in ("fix", "bugfix", "hotfix"):
            return "fix"
        if t in ("feat", "feature"):
            return "feat"
        if t in ("test", "tests"):
            return "test"
        if t in ("docs", "doc"):
            return "docs"
        return t
    if re.search(r"\b(fix|fixes|fixed|bug|hotfix|crash|panic|regression)\b", s, re.I):
        return "fix_untyped"
    return "other"


def diff_has_test(files: Sequence[str], diff_text: str) -> bool:
    if any(re.search(r"(\.test\.|_test\.rs|/tests/|evals/|test_[^/]+\.py)", f) for f in files):
        return True
    added = "\n".join(
        line[1:]
        for line in diff_text.splitlines()
        if line.startswith("+") and not line.startswith("+++")
    )
    return bool(re.search(r"#\[(?:tokio::)?test\]|\b(?:it|test|describe)\s*\(|def test_", added))


VALID_PR_BUCKETS = ("product_bug", "audit_hardening", "dep_security", "ci_tooling")


def validate_bucket_overrides(overrides: Dict[str, str]) -> Dict[str, str]:
    if not isinstance(overrides, dict):
        raise ValueError("bucket overrides JSON must be an object mapping PR/branch -> bucket")
    bad = {k: v for k, v in overrides.items() if v not in VALID_PR_BUCKETS}
    if bad:
        raise ValueError(
            f"Invalid bucket override(s): {bad}. Allowed values: {', '.join(VALID_PR_BUCKETS)}"
        )
    return overrides


def classify_fix_pr(
    branch: str,
    subjects: Sequence[str],
    overrides: Optional[Dict[str, str]] = None,
    pr_num: Optional[int] = None,
) -> str:
    if overrides:
        validate_bucket_overrides(overrides)
        if pr_num is not None and str(pr_num) in overrides:
            return overrides[str(pr_num)]
        if branch in overrides:
            return overrides[branch]
    br = branch.lower()
    joined = (branch + " " + " ".join(subjects)).lower()
    if re.search(r"(audit|hardening|\bsec-|security-fix|ai-drift)", br):
        return "audit_hardening"
    if re.search(
        r"(rustsec|cve-|advisory|advisories|dependabot|bump-|dependency-bumps)",
        joined,
    ):
        return "dep_security"
    if re.search(
        r"(?:^|/)(?:scripts-|ci-|test-)|\b(?:verify-sweep|docs-claims|model-memory|worktree-setup|gates|mutants)\b",
        br,
    ):
        return "ci_tooling"
    return "product_bug"


def classify_root_cause(subject: str, body: str) -> str:
    text = (subject + " " + body).lower()
    for name, pat in ROOT_CAUSE_PATTERNS:
        if re.search(pat, text, re.I):
            return name
    return "Domain Logic Edge Cases"


def _run_git(repo: pathlib.Path, args: Sequence[str]) -> str:
    res = subprocess.run(
        ["git", "-C", str(repo), *args],
        capture_output=True,
        text=True,
        check=True,
    )
    return res.stdout


def _is_code_file(path: str) -> bool:
    if path.endswith((".md", ".lock", ".json", ".toml", ".txt", ".yaml", ".yml")):
        return False
    if path.startswith(("docs/", ".github/")):
        return False
    return "/" in path or path.endswith((".rs", ".ts", ".tsx", ".js", ".mjs", ".py", ".go", ".css"))


def collect_git_metrics(
    repo: pathlib.Path,
    since: str,
    bucket_overrides: Optional[Dict[str, str]] = None,
) -> Dict[str, Any]:
    sep = "<<<COMMIT_SEP>>>"
    fsep = "<<<FIELD_SEP>>>"
    fmt = f"{sep}%H{fsep}%P{fsep}%ai{fsep}%s{fsep}%b{fsep}"
    raw_all = _run_git(repo, ["log", "HEAD", "--no-renames", f"--format={fmt}", "--numstat"])
    raw_fp = _run_git(repo, ["log", "HEAD", "--first-parent", "--format=%H\t%P\t%ai\t%s"])
    head_short = _run_git(repo, ["rev-parse", "--short=8", "HEAD"]).strip()

    commits: List[Dict[str, Any]] = []
    for block in raw_all.split(sep):
        block = block.strip()
        if not block:
            continue
        parts = block.split(fsep)
        if len(parts) < 5:
            continue
        h, parents, dt, subj, body = parts[:5]
        rest = parts[5] if len(parts) > 5 else ""
        files: List[str] = []
        for line in rest.splitlines():
            m = re.match(r"^(?:\d+|-)\t(?:\d+|-)\t(.+)$", line.strip())
            if m:
                files.append(m.group(1))
        ct = classify_commit_type(subj)
        commits.append({
            "hash": h,
            "parents": parents.split() if parents.strip() else [],
            "date": dt[:10],
            "month": dt[:7],
            "subject": subj.strip(),
            "body": body.strip(),
            "files": files,
            "type": ct,
        })

    by_month: Dict[str, Counter] = defaultdict(Counter)
    fix_commits: List[Dict[str, Any]] = []
    type_counts: Counter = Counter()
    for c in commits:
        ct = c["type"]
        type_counts[ct] += 1
        by_month[c["month"]][ct] += 1
        if ct in ("fix", "fix_untyped", "revert"):
            fix_commits.append(c)

    non_merge = sum(v for k, v in type_counts.items() if k != "merge")
    feat_total = type_counts.get("feat", 0)
    fix_total = len(fix_commits)

    monthly_rows = []
    for m in sorted(by_month.keys()):
        d = by_month[m]
        nm = sum(v for k, v in d.items() if k != "merge")
        fx = d.get("fix", 0) + d.get("fix_untyped", 0) + d.get("revert", 0)
        ft = d.get("feat", 0)
        monthly_rows.append({
            "month": m,
            "non_merge": nm,
            "feat": ft,
            "fix": fx,
            "other": nm - ft - fx,
            "fix_pct": round(100.0 * fx / max(nm, 1), 1),
            "fix_per_feat": round(fx / max(ft, 1), 2) if ft else 0.0,
        })

    # PR merge lineage
    commits_by_hash = {c["hash"]: c for c in commits}
    commit_to_pr: Dict[str, int] = {}
    prs: List[Dict[str, Any]] = []
    for line in raw_fp.splitlines():
        if not line.strip():
            continue
        h, parents, dt, subj = line.split("\t", 3)
        plist = parents.split()
        m_pr = re.match(r"^Merge pull request #(\d+) from [^/]+/(.*)$", subj)
        if len(plist) >= 2 and m_pr:
            pr_num = int(m_pr.group(1))
            branch = m_pr.group(2)
            try:
                shas = _run_git(repo, ["rev-list", f"{plist[0]}..{plist[1]}"]).splitlines()
            except subprocess.CalledProcessError:
                shas = []
            pcs = [commits_by_hash[s] for s in reversed(shas) if s in commits_by_hash]
            if not pcs:
                continue
            n_feat = sum(1 for c in pcs if c["type"] == "feat")
            n_fix = sum(1 for c in pcs if c["type"] in ("fix", "fix_untyped", "revert"))
            is_fix = branch.startswith(("fix/", "hotfix/")) or (n_fix > 0 and n_feat == 0)
            kind = "fix_pr" if is_fix else ("feat_pr" if n_feat > 0 else "other")
            prs.append({
                "pr": pr_num,
                "date": dt[:10],
                "branch": branch,
                "kind": kind,
                "n_commits": len(pcs),
                "n_feat": n_feat,
                "n_fix": n_fix,
                "subjects": [c["subject"] for c in pcs],
            })
            for s in shas:
                commit_to_pr[s] = pr_num

    feat_prs = [p for p in prs if p["kind"] == "feat_pr"]
    feat_prs_with_fixes = [p for p in feat_prs if p["n_fix"] > 0]
    fix_prs = [p for p in prs if p["kind"] == "fix_pr"]

    win_feat_with_fixes = [p for p in feat_prs_with_fixes if p["date"] >= since]
    win_fix_prs = [p for p in fix_prs if p["date"] >= since]
    win_breakdown: Dict[str, Dict[str, int]] = {
        k: {"prs": 0, "fixes": 0}
        for k in ("product_bug", "audit_hardening", "dep_security", "ci_tooling")
    }
    for p in win_fix_prs:
        bucket = classify_fix_pr(p["branch"], p["subjects"], overrides=bucket_overrides, pr_num=p["pr"])
        win_breakdown[bucket]["prs"] += 1
        win_breakdown[bucket]["fixes"] += p["n_fix"]

    # Window fix-commit test presence & root causes
    window_fixes = [c for c in fix_commits if c["date"] >= since]
    with_test = 0
    no_test = 0
    rc_counts: Counter = Counter()
    all_file_fixes: Counter = Counter()
    win_file_fixes: Counter = Counter()

    for c in fix_commits:
        for f in c["files"]:
            if _is_code_file(f):
                all_file_fixes[f] += 1
                if c["date"] >= since:
                    win_file_fixes[f] += 1

    for c in window_fixes:
        try:
            diff = _run_git(repo, ["show", "--unified=0", "--no-color", c["hash"]])
        except subprocess.CalledProcessError:
            diff = ""
        if diff_has_test(c["files"], diff):
            with_test += 1
        else:
            no_test += 1
        rc = classify_root_cause(c["subject"], c["body"])
        rc_counts[rc] += 1

    win_rc_rows = [
        {"name": name, "count": cnt, "pct": round(100.0 * cnt / max(len(window_fixes), 1), 1)}
        for name, cnt in rc_counts.most_common()
    ]

    top_hotspots = [
        {"file": f, "window_fixes": cnt, "all_time_fixes": all_file_fixes[f]}
        for f, cnt in win_file_fixes.most_common(15)
    ]

    # Release-by-release stats (last 12 semver tags)
    release_rows: List[Dict[str, Any]] = []
    try:
        raw_tags = _run_git(
            repo, ["tag", "--sort=creatordate", "--format=%(refname:short)\t%(creatordate:short)"]
        ).splitlines()
        tags = [t.split("\t") for t in raw_tags if re.match(r"^v\d+\.", t)]
        tags = tags[-13:]
        prev_tag: Optional[str] = None
        for tag, tdt in tags:
            if prev_tag:
                subjs = _run_git(repo, ["log", "--no-merges", "--format=%s", f"{prev_tag}..{tag}"]).splitlines()
                nf = sum(1 for s in subjs if classify_commit_type(s) == "feat")
                nx = sum(1 for s in subjs if classify_commit_type(s) in ("fix", "fix_untyped", "revert"))
                release_rows.append({
                    "release": tag, "date": tdt, "commits": len(subjs), "feat": nf, "fix": nx,
                    "fix_pct": round(100.0 * nx / max(len(subjs), 1), 1),
                })
            prev_tag = tag
        if prev_tag:
            subjs = _run_git(repo, ["log", "--no-merges", "--format=%s", f"{prev_tag}..HEAD"]).splitlines()
            if subjs:
                nf = sum(1 for s in subjs if classify_commit_type(s) == "feat")
                nx = sum(1 for s in subjs if classify_commit_type(s) in ("fix", "fix_untyped", "revert"))
                release_rows.append({
                    "release": "HEAD*", "date": commits[0]["date"] if commits else "",
                    "commits": len(subjs), "feat": nf, "fix": nx,
                    "fix_pct": round(100.0 * nx / max(len(subjs), 1), 1),
                })
    except subprocess.CalledProcessError:
        pass

    return {
        "head": head_short,
        "date_first": commits[-1]["date"] if commits else "",
        "date_last": commits[0]["date"] if commits else "",
        "summary": {
            "total_commits": len(commits),
            "non_merge_commits": non_merge,
            "feat_commits": feat_total,
            "fix_commits": fix_total,
            "fix_pct": round(100.0 * fix_total / max(non_merge, 1), 1),
            "fix_per_feat": round(fix_total / max(feat_total, 1), 2) if feat_total else 0.0,
            "window_fix_commits": len(window_fixes),
        },
        "monthly": monthly_rows,
        "releases": release_rows,
        "prs": {
            "total_merged_prs": len(prs),
            "feat_prs_total": len(feat_prs),
            "feat_prs_with_in_branch_fixes": len(feat_prs_with_fixes),
            "in_branch_fix_commits": sum(p["n_fix"] for p in feat_prs_with_fixes),
            "dedicated_fix_prs": len(fix_prs),
            "dedicated_fix_commits": sum(p["n_fix"] for p in fix_prs),
            "window_feat_prs_with_fixes": len(win_feat_with_fixes),
            "window_in_branch_fixes": sum(p["n_fix"] for p in win_feat_with_fixes),
            "window_dedicated_fix_prs": len(win_fix_prs),
            "window_dedicated_fix_breakdown": win_breakdown,
            "top_churn_feat_prs": sorted(win_feat_with_fixes, key=lambda x: -x["n_fix"])[:12],
            "recent_product_bug_prs": [
                p
                for p in win_fix_prs
                if classify_fix_pr(p["branch"], p["subjects"], overrides=bucket_overrides, pr_num=p["pr"])
                == "product_bug"
            ][:20],
        },
        "window_tests": {
            "with_test": with_test,
            "no_test": no_test,
            "pct_with_test": round(100.0 * with_test / max(with_test + no_test, 1), 1),
        },
        "window_root_causes": win_rc_rows,
        "top_code_hotspots": top_hotspots,
    }


def _extract_content_text(content: Any) -> str:
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts: List[str] = []
        for item in content:
            if isinstance(item, dict):
                if item.get("type") == "text":
                    parts.append(str(item.get("text", "")))
                elif item.get("type") == "image":
                    parts.append("[IMAGE]")
        return " ".join(parts)
    return ""


def collect_session_metrics(
    projects_dir: pathlib.Path,
    project_match: str,
    since: str,
    exclude_patterns: Sequence[str] = ("landingpage", "scratchpad", "coordination", "work-item"),
    private_strings: Sequence[str] = (),
) -> Dict[str, Any]:
    if not projects_dir.exists() or not projects_dir.is_dir():
        return {"available": False, "reason": f"projects dir not found: {projects_dir}"}

    match_lower = project_match.lower()
    excl_lower = [e.lower() for e in exclude_patterns if e]
    proj_dirs = [
        d
        for d in sorted(projects_dir.iterdir())
        if d.is_dir()
        and match_lower in d.name.lower()
        and not any(ex in d.name.lower() for ex in excl_lower)
    ]

    total_sessions = 0
    window_sessions = 0
    edit_sessions = 0
    signal_counts: Counter = Counter()
    edit_signal_counts: Counter = Counter()
    ts_tdd_counts: Counter = Counter()
    skill_counts: Counter = Counter()
    subagent_counts: Counter = Counter()
    trigger_counts: Counter = Counter()
    feat_sessions: List[Dict[str, Any]] = []
    timelines: List[Dict[str, Any]] = []

    for pdir in proj_dirs:
        for jf in sorted(pdir.glob("*.jsonl")):
            try:
                lines = jf.read_text(errors="replace").splitlines()
            except OSError:
                continue
            if len(lines) < 4:
                continue

            first_ts: Optional[str] = None
            last_ts: Optional[str] = None
            compactions = 0
            signals = set()
            ts_edits: List[str] = []
            had_code_edit = False
            events_seq: List[Tuple[str, str, str]] = []
            verify_runs = 0
            egm_runs = 0

            for line in lines:
                try:
                    obj = json.loads(line)
                except json.JSONDecodeError:
                    continue
                ts = obj.get("timestamp")
                if ts:
                    if not first_ts:
                        first_ts = ts
                    last_ts = ts
                if obj.get("isCompactSummary"):
                    compactions += 1

                otype = obj.get("type")
                msg = obj.get("message") or {}
                role = msg.get("role")
                content = msg.get("content")

                if otype == "user" and role == "user" and not obj.get("isMeta"):
                    if isinstance(content, list) and all(
                        isinstance(x, dict) and x.get("type") == "tool_result" for x in content
                    ):
                        continue
                    raw_txt = _extract_content_text(content).strip()
                    if not raw_txt:
                        continue
                    if raw_txt.startswith(NOISE_PREFIXES):
                        m_cmd = re.search(r"<command-name>(/?[^<]+)</command-name>", raw_txt)
                        if m_cmd:
                            skill_counts[m_cmd.group(1)] += 1
                        continue
                    events_seq.append(("USER", (ts or "")[:16], mask_pii(raw_txt, private_strings)[:240]))

                elif otype == "assistant" and role == "assistant" and isinstance(content, list):
                    for block in content:
                        if not isinstance(block, dict) or block.get("type") != "tool_use":
                            continue
                        tn = str(block.get("name", ""))
                        ti = block.get("input") or {}
                        if tn == "Skill":
                            sk = str(ti.get("skill", ""))
                            if sk:
                                skill_counts[sk] += 1
                            if "verify-emailops" in sk:
                                signals.add("verify_skill")
                                verify_runs += 1
                                events_seq.append(("VERIFY", (ts or "")[:16], sk))
                        elif tn in ("Agent", "Task"):
                            st = str(ti.get("subagent_type", "unknown"))
                            subagent_counts[st] += 1
                            desc = st + " " + str(ti.get("description", ""))
                            for k, pat in VERIFY_PATTERNS.items():
                                if pat.search(desc):
                                    signals.add(k)
                            if "egm:" in st.lower():
                                egm_runs += 1
                        elif tn in ("Edit", "Write", "MultiEdit"):
                            fp = str(ti.get("file_path", ""))
                            if fp:
                                had_code_edit = True
                                if fp.endswith((".ts", ".tsx")):
                                    is_t = bool(re.search(r"(\.test\.|/tests/)", fp))
                                    ts_edits.append("test" if is_t else "prod")
                        elif tn == "Bash":
                            cmd = str(ti.get("command", ""))
                            for k, pat in VERIFY_PATTERNS.items():
                                if pat.search(cmd):
                                    signals.add(k)
                            if "verify.sh launch" in cmd or "make verify" in cmd:
                                verify_runs += 1
                                events_seq.append(("VERIFY", (ts or "")[:16], "verify"))
                            if "git commit" in cmd:
                                m = re.search(r'-m\s+["\']([^"\'\n]+)', cmd)
                                cmsg = m.group(1) if m else ""
                                if not cmsg:
                                    m2 = re.search(r"EOF\s*\n([^\n]+)", cmd)
                                    if m2:
                                        cmsg = m2.group(1).strip()
                                if cmsg:
                                    events_seq.append(("COMMIT", (ts or "")[:16], mask_pii(cmsg, private_strings)[:140]))

            user_events = [e for e in events_seq if e[0] == "USER"]
            if not user_events:
                continue
            total_sessions += 1
            if not first_ts or first_ts[:10] < since:
                continue
            window_sessions += 1

            for s in signals:
                signal_counts[s] += 1
            if had_code_edit:
                edit_sessions += 1
                for s in signals:
                    edit_signal_counts[s] += 1
                if ts_edits:
                    has_t = "test" in ts_edits
                    has_p = "prod" in ts_edits
                    if has_p and not has_t:
                        ts_tdd_counts["prod_only_no_test"] += 1
                    elif has_p and has_t:
                        if ts_edits.index("test") < ts_edits.index("prod"):
                            ts_tdd_counts["test_first"] += 1
                        else:
                            ts_tdd_counts["prod_first_test_after"] += 1

            # Trace fix triggers
            last_user = ""
            last_verify = False
            saw_feat = False
            n_feat = 0
            n_fix = 0
            for kind, _ts, txt in events_seq:
                if kind == "USER":
                    last_user = txt
                    last_verify = False
                elif kind == "VERIFY":
                    last_verify = True
                elif kind == "COMMIT":
                    ct = classify_commit_type(txt)
                    if ct == "feat":
                        saw_feat = True
                        n_feat += 1
                    elif ct in ("fix", "revert"):
                        n_fix += 1
                        if re.search(r"(review-\d+\.md|adversarial|revisi[oó]n en profundidad)", last_user, re.I):
                            trig = "adversarial_review"
                        elif re.search(r"(github\.com/.+/issues/|issue #?\d+|feedback|el usuario|reporto)", last_user, re.I):
                            trig = "user_issue_or_feedback"
                        elif re.search(r"(fallo el ci|ci fail|github actions|clippy|vitest)", last_user, re.I):
                            trig = "ci_failure"
                        elif "[IMAGE]" in last_user or "[Image #" in last_user:
                            trig = "dev_screenshot_testing"
                        elif re.search(
                            r"(no funciona|sigue sin|no veo|no se ve|no sale|no me deja|no se abre|"
                            r"no deber[ií]a|falla|error|arregla|al hacer click|al filtrar|al editar)",
                            last_user,
                            re.I,
                        ):
                            trig = "dev_manual_testing"
                        elif last_verify:
                            trig = "verify_emailops_caught"
                        elif saw_feat:
                            trig = "in_branch_self_or_gate"
                        else:
                            trig = "dedicated_fix_or_other"
                        trigger_counts[trig] += 1

            if n_feat > 0:
                feat_sessions.append({
                    "project": pdir.name,
                    "session": jf.stem[:8],
                    "start": first_ts[:10],
                    "end": (last_ts or "")[:10],
                    "n_feat": n_feat,
                    "n_fix": n_fix,
                    "compactions": compactions,
                    "egm": egm_runs > 0,
                    "verify": verify_runs > 0,
                })
            if n_fix >= 2 or (n_feat > 0 and n_fix > 0):
                timelines.append({
                    "project": pdir.name,
                    "session": jf.stem[:8],
                    "start": first_ts[:10],
                    "end": (last_ts or "")[:10],
                    "n_feat": n_feat,
                    "n_fix": n_fix,
                    "compactions": compactions,
                    "signals": sorted(signals),
                    "events": [
                        {"kind": k, "ts": t, "text": x}
                        for k, t, x in events_seq
                        if k in ("USER", "COMMIT")
                    ][:40],
                })

    def _ratio(subset: Sequence[Dict[str, Any]]) -> Dict[str, Any]:
        f = sum(x["n_feat"] for x in subset)
        x = sum(x["n_fix"] for x in subset)
        return {"sessions": len(subset), "feat": f, "fix": x, "fix_per_feat": round(x / max(f, 1), 2) if f else 0.0}

    return {
        "available": True,
        "project_dirs_count": len(proj_dirs),
        "total_sessions": total_sessions,
        "window_sessions": window_sessions,
        "edit_sessions": edit_sessions,
        "signals_window": dict(signal_counts),
        "signals_edit_sessions": dict(edit_signal_counts),
        "ts_tdd_ordering": dict(ts_tdd_counts),
        "top_skills": dict(skill_counts.most_common(15)),
        "top_subagents": dict(subagent_counts.most_common(15)),
        "fix_triggers": dict(trigger_counts),
        "traced_fix_commits": sum(trigger_counts.values()),
        "feature_comparisons": {
            "with_egm": _ratio([s for s in feat_sessions if s["egm"]]),
            "without_egm": _ratio([s for s in feat_sessions if not s["egm"]]),
            "with_verify": _ratio([s for s in feat_sessions if s["verify"]]),
            "without_verify": _ratio([s for s in feat_sessions if not s["verify"]]),
            "compactions_0": _ratio([s for s in feat_sessions if s["compactions"] == 0]),
            "compactions_1_2": _ratio([s for s in feat_sessions if 1 <= s["compactions"] <= 2]),
            "compactions_3_plus": _ratio([s for s in feat_sessions if s["compactions"] >= 3]),
        },
        "notable_timelines": sorted(timelines, key=lambda x: (-x["n_fix"], x["end"]))[:20],
    }


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="Collect deterministic bug & Claude session metrics.")
    parser.add_argument("--repo", default=".", help="Path to git repository (default: .)")
    parser.add_argument(
        "--since",
        default=(datetime.date.today() - datetime.timedelta(days=90)).isoformat(),
        help="Focus window start date YYYY-MM-DD (default: 90 days ago)",
    )
    parser.add_argument(
        "--projects-dir",
        default=str(pathlib.Path.home() / ".claude" / "projects"),
        help="Claude Code projects directory (default: ~/.claude/projects)",
    )
    parser.add_argument("--project-match", default="", help="Substring to match Claude project dirs")
    parser.add_argument(
        "--exclude-match",
        default="landingpage,scratchpad,coordination,work-item",
        help="Comma-separated exclusions",
    )
    parser.add_argument(
        "--bucket-overrides",
        default="",
        help="Optional JSON file mapping PR number or branch name -> bucket (product_bug|audit_hardening|dep_security|ci_tooling)",
    )
    parser.add_argument("--skip-sessions", action="store_true", help="Skip Claude Code session scanning")
    parser.add_argument("--out", required=True, help="Output JSON path for metrics")
    parser.add_argument("--timelines-out", default="", help="Optional separate JSON path for sanitized timelines")
    parser.add_argument("--summary", action="store_true", help="Print a compact text summary to stdout")
    args = parser.parse_args(argv)

    repo = pathlib.Path(args.repo).resolve()
    repo_name = repo.name
    # If invoked inside a linked worktree, infer base project name from common git dir
    try:
        common = pathlib.Path(_run_git(repo, ["rev-parse", "--path-format=absolute", "--git-common-dir"]).strip())
        if common.name == ".git":
            repo_name = common.parent.name
    except subprocess.CalledProcessError:
        pass

    overrides: Dict[str, str] = {}
    if args.bucket_overrides:
        raw_overrides = json.loads(pathlib.Path(args.bucket_overrides).read_text(encoding="utf-8"))
        try:
            overrides = validate_bucket_overrides(raw_overrides)
        except ValueError as exc:
            parser.error(str(exc))

    private_strings = load_private_strings(repo)
    project_match = args.project_match or re.sub(r"v\d+$", "", repo_name) or repo_name
    git_metrics = collect_git_metrics(repo, since=args.since, bucket_overrides=overrides)

    if args.skip_sessions:
        session_metrics: Dict[str, Any] = {"available": False, "reason": "skipped via --skip-sessions"}
    else:
        excludes = [x.strip() for x in args.exclude_match.split(",") if x.strip()]
        session_metrics = collect_session_metrics(
            pathlib.Path(args.projects_dir),
            project_match=project_match,
            since=args.since,
            exclude_patterns=excludes,
            private_strings=private_strings,
        )

    timelines = session_metrics.pop("notable_timelines", []) if session_metrics.get("available") else []

    payload = {
        "meta": {
            "repo_name": repo_name,
            "head": git_metrics["head"],
            "window_since": args.since,
            "date_first": git_metrics["date_first"],
            "date_last": git_metrics["date_last"],
            "generated_at": datetime.datetime.now().isoformat(timespec="seconds"),
        },
        "git": git_metrics,
        "sessions": session_metrics,
    }

    out_path = pathlib.Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")

    if args.timelines_out:
        tpath = pathlib.Path(args.timelines_out)
        tpath.parent.mkdir(parents=True, exist_ok=True)
        tpath.write_text(json.dumps(timelines, indent=2) + "\n", encoding="utf-8")

    if args.summary:
        gs = git_metrics["summary"]
        prs = git_metrics["prs"]
        wt = git_metrics["window_tests"]
        print(f"Repo: {repo_name} @ {git_metrics['head']} ({git_metrics['date_first']} -> {git_metrics['date_last']})")
        print(
            f"All-time: {gs['non_merge_commits']} non-merge commits | "
            f"{gs['fix_commits']} fixes ({gs['fix_pct']}%) | {gs['feat_commits']} feats | "
            f"fix/feat={gs['fix_per_feat']}"
        )
        print(
            f"Window (>= {args.since}): {gs['window_fix_commits']} fixes | "
            f"regression test rate={wt['pct_with_test']}% ({wt['with_test']}/{wt['with_test']+wt['no_test']})"
        )
        bd = prs["window_dedicated_fix_breakdown"]
        print(
            f"Window PRs: {prs['window_feat_prs_with_fixes']} feat PRs w/ {prs['window_in_branch_fixes']} in-branch fixes | "
            f"dedicated fix PRs={prs['window_dedicated_fix_prs']} "
            f"(product_bug={bd['product_bug']['prs']}, audit={bd['audit_hardening']['prs']}, "
            f"deps={bd['dep_security']['prs']}, ci={bd['ci_tooling']['prs']})"
        )
        if session_metrics.get("available"):
            print(
                f"Sessions (>= {args.since}): {session_metrics['window_sessions']} main sessions "
                f"({session_metrics['edit_sessions']} with edits), "
                f"{session_metrics['traced_fix_commits']} traced fix commits"
            )
    return 0


if __name__ == "__main__":
    sys.exit(main())
