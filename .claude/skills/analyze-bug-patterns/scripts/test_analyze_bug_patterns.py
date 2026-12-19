"""Unit tests for the analyze-bug-patterns skill scripts.

    cd .claude/skills/analyze-bug-patterns/scripts && python3 -m unittest test_analyze_bug_patterns
"""
from __future__ import annotations

import json
import os
import pathlib
import subprocess
import tempfile
import unittest

import collect_metrics
import render_report


class CommitClassificationTest(unittest.TestCase):
    def test_classifies_conventional_and_merge_commits(self):
        self.assertEqual(collect_metrics.classify_commit_type("feat: add lens chart"), "feat")
        self.assertEqual(collect_metrics.classify_commit_type("feat(ui): compact rows"), "feat")
        self.assertEqual(collect_metrics.classify_commit_type("fix: keep deleted row hidden"), "fix")
        self.assertEqual(collect_metrics.classify_commit_type("fix(chat)!: scope lens tool"), "fix")
        self.assertEqual(collect_metrics.classify_commit_type("Revert \"feat: broken\""), "revert")
        self.assertEqual(
            collect_metrics.classify_commit_type("Merge pull request #409 from org/branch"),
            "merge",
        )
        self.assertEqual(collect_metrics.classify_commit_type("docs: update readme"), "docs")
        self.assertEqual(collect_metrics.classify_commit_type("test: cover retry"), "test")

    def test_detects_regression_test_in_diff_or_files(self):
        self.assertTrue(
            collect_metrics.diff_has_test(["src/lib/foo.test.ts"], "")
        )
        self.assertTrue(
            collect_metrics.diff_has_test(["src-tauri/src/sync/imap.rs"], "+#[tokio::test]\n+async fn foo() {}")
        )
        self.assertTrue(
            collect_metrics.diff_has_test(["src-tauri/evals/chat/cases/case1.yaml"], "+id: case1")
        )
        self.assertFalse(
            collect_metrics.diff_has_test(["src-tauri/src/sync/imap.rs"], "+let x = 1;\n-#[test]")
        )

    def test_classifies_dedicated_fix_pr_buckets(self):
        self.assertEqual(
            collect_metrics.classify_fix_pr("fix/audit-wave-4-hardening", ["fix: harden ipc"]),
            "audit_hardening",
        )
        self.assertEqual(
            collect_metrics.classify_fix_pr("worktree-task-258", ["fix: bump lettre (RUSTSEC-2026-0665)"]),
            "dep_security",
        )
        self.assertEqual(
            collect_metrics.classify_fix_pr("fix/scripts-macos-bash32-python39", ["fix: bash 3.2"]),
            "ci_tooling",
        )
        self.assertEqual(
            collect_metrics.classify_fix_pr("fix/gmail-draft-half-typed-address", ["fix: skip bad address"]),
            "product_bug",
        )
        # Task-worktree branches and substring matches like latest-/attest- must remain product_bug.
        self.assertEqual(
            collect_metrics.classify_fix_pr("worktree-task-273", ["fix: suppress CoT and verify allowlist"]),
            "product_bug",
        )
        self.assertEqual(
            collect_metrics.classify_fix_pr("fix/latest-email-order", ["fix: sort newest first"]),
            "product_bug",
        )
        self.assertEqual(
            collect_metrics.classify_fix_pr("fix/attest-sender", ["fix: verify sender header"]),
            "product_bug",
        )
        self.assertEqual(
            collect_metrics.classify_fix_pr("fix/test-runner-flake", ["fix: stabilize test runner"]),
            "ci_tooling",
        )
        self.assertEqual(
            collect_metrics.classify_fix_pr(
                "custom-branch",
                ["fix: something"],
                overrides={"99": "audit_hardening"},
                pr_num=99,
            ),
            "audit_hardening",
        )
        with self.assertRaises(ValueError):
            collect_metrics.classify_fix_pr(
                "custom-branch",
                ["fix: something"],
                overrides={"99": "not_a_real_bucket"},
                pr_num=99,
            )

    def test_classifies_root_cause_buckets(self):
        self.assertEqual(
            collect_metrics.classify_root_cause("fix: sanitize pasted html", ""),
            "Security / Privacy / CSP",
        )
        self.assertEqual(
            collect_metrics.classify_root_cause("fix: block tracking pixels", ""),
            "Security / Privacy / CSP",
        )
        self.assertEqual(
            collect_metrics.classify_root_cause("fix: handle IMAP INTERNALDATE NIL", ""),
            "Provider & Protocol Quirks",
        )
        self.assertEqual(
            collect_metrics.classify_root_cause("fix: keep compact account rows at 24 px in WebKit", ""),
            "UI / Layout / WebKit / Theme",
        )
        self.assertEqual(
            collect_metrics.classify_root_cause("fix: include archive folders in All Accounts", ""),
            "Cross-Path / Invariant Drift",
        )
        self.assertEqual(
            collect_metrics.classify_root_cause("fix: suppress CoT in extractors", ""),
            "AI / LLM / Prompt / Context",
        )
        self.assertEqual(
            collect_metrics.classify_root_cause("fix: keep deleted message hidden after undo", ""),
            "State / Lifecycle / Race / Undo",
        )


class GitCollectionTest(unittest.TestCase):
    def _init_repo(self, root: pathlib.Path) -> None:
        base_env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        base_env.update({
            "GIT_AUTHOR_NAME": "Dev",
            "GIT_AUTHOR_EMAIL": "dev@example.test",
            "GIT_COMMITTER_NAME": "Dev",
            "GIT_COMMITTER_EMAIL": "dev@example.test",
        })

        def git(*args: str, date: str = "2026-11-10T10:00:00+00:00") -> None:
            e = dict(base_env)
            e["GIT_AUTHOR_DATE"] = date
            e["GIT_COMMITTER_DATE"] = date
            subprocess.run(["git", "-C", str(root), *args], check=True, env=e, capture_output=True)

        git("init", "-b", "main")
        (root / "src").mkdir()
        (root / "src" / "app.ts").write_text("export const a = 1;\n")
        git("add", "src/app.ts")
        git("commit", "-m", "feat: initial app", date="2026-11-01T10:00:00+00:00")

        # Feature branch with an in-branch fix
        git("checkout", "-b", "feature/charts")
        (root / "src" / "chart.ts").write_text("export const c = 1;\n")
        git("add", "src/chart.ts")
        git("commit", "-m", "feat: add chart", date="2026-11-05T10:00:00+00:00")
        (root / "src" / "chart.test.ts").write_text("test('chart', () => {});\n")
        (root / "src" / "chart.ts").write_text("export const c = 2;\n")
        git("add", "src/chart.ts", "src/chart.test.ts")
        git("commit", "-m", "fix: keep chart bars visible", date="2026-11-06T10:00:00+00:00")
        git("checkout", "main")
        git("merge", "--no-ff", "feature/charts", "-m", "Merge pull request #10 from org/feature/charts",
            date="2026-11-06T12:00:00+00:00")

        # Dedicated escaped bug fix PR without tests
        git("checkout", "-b", "fix/imap-nil")
        (root / "src" / "imap.rs").write_text("fn parse() {}\n")
        git("add", "src/imap.rs")
        git("commit", "-m", "fix: handle IMAP NIL date", date="2026-11-12T10:00:00+00:00")
        git("checkout", "main")
        git("merge", "--no-ff", "fix/imap-nil", "-m", "Merge pull request #11 from org/fix/imap-nil",
            date="2026-11-12T12:00:00+00:00")

    def test_collects_git_metrics_end_to_end(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = pathlib.Path(tmp)
            self._init_repo(repo)
            m = collect_metrics.collect_git_metrics(repo, since="2026-11-01")
            self.assertEqual(m["summary"]["non_merge_commits"], 4)
            self.assertEqual(m["summary"]["feat_commits"], 2)
            self.assertEqual(m["summary"]["fix_commits"], 2)
            self.assertEqual(m["prs"]["total_merged_prs"], 2)
            self.assertEqual(m["prs"]["feat_prs_with_in_branch_fixes"], 1)
            self.assertEqual(m["prs"]["dedicated_fix_prs"], 1)
            self.assertEqual(m["prs"]["window_dedicated_fix_breakdown"]["product_bug"]["prs"], 1)
            self.assertEqual(m["window_tests"]["with_test"], 1)
            self.assertEqual(m["window_tests"]["no_test"], 1)


class SessionCollectionTest(unittest.TestCase):
    def test_masks_emails_filters_noise_and_traces_fix_triggers(self):
        with tempfile.TemporaryDirectory() as tmp:
            pdir = pathlib.Path(tmp) / "-Users-dev-repo-myproj"
            pdir.mkdir()
            records = [
                {
                    "type": "user",
                    "timestamp": "2026-12-10T10:00:00Z",
                    "message": {"role": "user", "content": "Build feature X for alice@secret.example"},
                },
                {
                    "type": "user",
                    "timestamp": "2026-12-10T10:01:00Z",
                    "message": {"role": "user", "content": "<task-notification>bg done</task-notification>"},
                },
                {
                    "type": "assistant",
                    "timestamp": "2026-12-10T10:02:00Z",
                    "message": {
                        "role": "assistant",
                        "content": [
                            {"type": "tool_use", "name": "Edit", "input": {"file_path": "src/foo.test.ts"}},
                            {"type": "tool_use", "name": "Edit", "input": {"file_path": "src/foo.ts"}},
                            {"type": "tool_use", "name": "Bash", "input": {"command": 'git commit -m "feat: add foo"'}},
                        ],
                    },
                },
                {
                    "type": "user",
                    "timestamp": "2026-12-10T10:15:00Z",
                    "message": {
                        "role": "user",
                        "content": [
                            {"type": "text", "text": "no funciona en pro"},
                            {"type": "image", "source": {}},
                        ],
                    },
                },
                {
                    "type": "assistant",
                    "timestamp": "2026-12-10T10:20:00Z",
                    "message": {
                        "role": "assistant",
                        "content": [
                            {"type": "tool_use", "name": "Bash", "input": {"command": 'git commit -m "fix: show foo"'}},
                        ],
                    },
                },
            ]
            (pdir / "sess1.jsonl").write_text("\n".join(json.dumps(r) for r in records) + "\n")
            sm = collect_metrics.collect_session_metrics(
                pathlib.Path(tmp),
                project_match="myproj",
                since="2026-12-01",
                private_strings=["SecretCustomerName"],
            )
            self.assertEqual(sm["window_sessions"], 1)
            self.assertEqual(sm["ts_tdd_ordering"]["test_first"], 1)
            self.assertEqual(sm["fix_triggers"]["dev_screenshot_testing"], 1)
            # Ensure real email was masked everywhere in timelines
            serialized = json.dumps(sm)
            self.assertNotIn("alice@secret.example", serialized)
            self.assertIn("<email>", serialized)
            self.assertEqual(
                collect_metrics.mask_pii("Contact SecretCustomerName today", ["SecretCustomerName"]),
                "Contact <redacted> today",
            )

    def test_excludes_coordination_and_work_item_dirs_by_default(self):
        with tempfile.TemporaryDirectory() as tmp:
            for dname in ("-Users-dev-myproj", "-Users-dev-bahia-coordination-myproj", "-Users-dev-work-item-fill-myproj"):
                d = pathlib.Path(tmp) / dname
                d.mkdir()
                lines = [
                    json.dumps({"type": "user", "timestamp": "2026-12-10T10:00:00Z", "message": {"role": "user", "content": "hi"}})
                ] * 5
                (d / "s.jsonl").write_text("\n".join(lines) + "\n")
            sm = collect_metrics.collect_session_metrics(pathlib.Path(tmp), project_match="myproj", since="2026-12-01")
            self.assertEqual(sm["project_dirs_count"], 1)
            self.assertEqual(sm["window_sessions"], 1)


class RenderReportTest(unittest.TestCase):
    def _sample_metrics(self):
        return {
            "meta": {"repo_name": "SampleRepo", "head": "abc12345", "window_since": "2026-10-01",
                     "date_first": "2026-06-01", "date_last": "2026-12-18"},
            "git": {
                "summary": {"total_commits": 100, "non_merge_commits": 90, "feat_commits": 30,
                            "fix_commits": 36, "fix_pct": 40.0, "fix_per_feat": 1.2},
                "monthly": [
                    {"month": "2026-10", "non_merge": 30, "feat": 10, "fix": 12, "other": 8, "fix_pct": 40.0, "fix_per_feat": 1.2},
                    {"month": "2026-11", "non_merge": 30, "feat": 10, "fix": 12, "other": 8, "fix_pct": 40.0, "fix_per_feat": 1.2},
                    {"month": "2026-12", "non_merge": 30, "feat": 10, "fix": 12, "other": 8, "fix_pct": 40.0, "fix_per_feat": 1.2},
                ],
                "prs": {
                    "total_merged_prs": 20, "feat_prs_total": 8, "feat_prs_with_in_branch_fixes": 5,
                    "in_branch_fix_commits": 12, "dedicated_fix_prs": 10, "dedicated_fix_commits": 20,
                    "window_feat_prs_with_fixes": 5, "window_in_branch_fixes": 12,
                    "window_dedicated_fix_prs": 10,
                    "window_dedicated_fix_breakdown": {
                        "product_bug": {"prs": 6, "fixes": 12},
                        "audit_hardening": {"prs": 2, "fixes": 5},
                        "dep_security": {"prs": 1, "fixes": 2},
                        "ci_tooling": {"prs": 1, "fixes": 1},
                    },
                },
                "window_tests": {"with_test": 31, "no_test": 5, "pct_with_test": 86.1},
                "window_root_causes": [
                    {"name": "Provider & Protocol Quirks", "count": 15, "pct": 41.7},
                    {"name": "UI / Layout / WebKit / Theme", "count": 11, "pct": 30.6},
                ],
                "top_code_hotspots": [
                    {"file": "src/sync.rs", "window_fixes": 8, "all_time_fixes": 12},
                ],
            },
            "sessions": {
                "available": True, "project_dirs_count": 3, "total_sessions": 20, "window_sessions": 15,
                "edit_sessions": 12, "ts_tdd_ordering": {"test_first": 9, "prod_first_test_after": 2, "prod_only_no_test": 1},
                "fix_triggers": {"in_branch_self_or_gate": 8, "dev_manual_testing": 4, "dev_screenshot_testing": 2},
                "traced_fix_commits": 14,
            },
        }

    def _sample_narrative(self):
        return {
            "title": "SampleRepo · Bug & Agent Quality Analysis",
            "subtitle": "Analysis of past bugs and Claude sessions.",
            "verdict_bullets": ["Bug rate stayed flat despite TDD."],
            "improvements": [
                {"priority": "P0", "title": "Add adversarial diff review", "detail": "Fresh context review.",
                 "evidence": "Caught 5 bugs per PR.", "mechanism": "review gate", "effort": "Low"}
            ],
            "blind_spots": [
                {"title": "Author-Bias TDD", "badge": "High", "summary": "Same author writes code and tests.",
                 "bullets": ["PR #10 needed 5 fixes after review."]}
            ],
            "case_studies": [
                {"title": "PR #10 · Charts", "badge": "5 bugs", "context": "Ran TDD + gates.",
                 "bullets": ["Missed edge case on empty data."]}
            ],
            "what_works": "Deterministic tests drove regressions to zero.",
            "next_steps": ["Implement P0 review gate."],
            "limits": ["Keyword bucketing is approximate."],
        }

    def test_renders_self_contained_html_with_charts_and_escapes_html(self):
        html = render_report.render_html(self._sample_metrics(), self._sample_narrative())
        self.assertIn("<!DOCTYPE html>", html)
        self.assertIn("SampleRepo · Bug &amp; Agent Quality Analysis", html)
        self.assertIn("src/sync.rs", html)
        self.assertIn("c-monthly", html)
        self.assertIn("c-rc", html)
        self.assertIn("c-triggers", html)

    def test_rejects_unmasked_email_addresses_in_output(self):
        narr = self._sample_narrative()
        narr["verdict_bullets"] = ["Leak: realperson@company.org reported a crash."]
        with self.assertRaises(ValueError):
            render_report.render_html(self._sample_metrics(), narr)

    def test_rejects_clone_local_private_strings_in_output(self):
        narr = self._sample_narrative()
        narr["verdict_bullets"] = ["Leak: TopSecretClientName reported a crash."]
        with self.assertRaises(ValueError):
            render_report.render_html(self._sample_metrics(), narr, private_strings=["topsecretclientname"])


if __name__ == "__main__":
    unittest.main()
