"""Tests for `verify.sh launch --fresh` mode and its safety guards.

    cd .claude/skills/verify-emailops/scripts && python3 -m unittest test_verify_fresh
"""
from __future__ import annotations

import os
import pathlib
import subprocess
import tempfile
import unittest

VERIFY_SH = pathlib.Path(__file__).resolve().parent / "verify.sh"
REPO = VERIFY_SH.parents[4]


class VerifyFreshLaunchTest(unittest.TestCase):
    def _run_verify(self, args, env_extra=None):
        env = dict(os.environ)
        env.pop("VERIFY_DATA_DIR", None)
        env.pop("VERIFY_FRESH_DATA_DIR", None)
        env.pop("VERIFY_RUN_DIR", None)
        env["VERIFY_LAUNCH_DRY_RUN"] = "1"
        if env_extra:
            env.update(env_extra)
        return subprocess.run(
            ["bash", str(VERIFY_SH), *args],
            capture_output=True,
            text=True,
            env=env,
        )

    def test_dry_run_validates_repo_fresh_dir_without_deleting_files(self):
        # Dry run must validate the path without mutating or deleting anything on disk.
        fresh_dir = REPO / ".emailops-verify-fresh-unit-test"
        fresh_dir.mkdir(exist_ok=True)
        marker = fresh_dir / "keep-in-dry-run.txt"
        marker.write_text("do not delete during dry run")
        try:
            res = self._run_verify(
                ["launch", "--fresh"],
                {
                    "VERIFY_FRESH_DATA_DIR": str(fresh_dir),
                    "VERIFY_PORT": "19421",
                    "TAURI_WEBDRIVER_PORT": "19445",
                },
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr + res.stdout)
            self.assertIn("dry-run: fresh=1", res.stdout)
            self.assertTrue(marker.exists(), "VERIFY_LAUNCH_DRY_RUN=1 must never delete files")
        finally:
            if marker.exists():
                marker.unlink()
            if fresh_dir.exists():
                fresh_dir.rmdir()

    def test_fresh_refuses_paths_outside_repo_or_other_data_dirs(self):
        with tempfile.TemporaryDirectory() as tmp:
            bad_targets = [
                tmp,  # outside repo
                str(REPO / ".emailops-data"),
                str(REPO / ".emailops-demo-data"),
                "/Users/test/Library/Application Support/com.emailops.app",
            ]
            for target in bad_targets:
                res = self._run_verify(
                    ["launch", "--fresh"],
                    {
                        "VERIFY_FRESH_DATA_DIR": target,
                        "VERIFY_PORT": "19422",
                        "TAURI_WEBDRIVER_PORT": "19446",
                    },
                )
                self.assertNotEqual(res.returncode, 0, msg=f"--fresh must refuse {target}")
                self.assertIn("refusing", res.stderr.lower())

    def test_unknown_launch_option_fails_fast(self):
        res = self._run_verify(["launch", "--bogus-flag"])
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("unknown launch option", res.stderr.lower())


if __name__ == "__main__":
    unittest.main()
