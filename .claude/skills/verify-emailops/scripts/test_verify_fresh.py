"""Tests for `verify.sh launch --fresh` mode.

    cd .claude/skills/verify-emailops/scripts && python3 -m unittest test_verify_fresh
"""
from __future__ import annotations

import os
import pathlib
import subprocess
import tempfile
import unittest

VERIFY_SH = pathlib.Path(__file__).resolve().parent / "verify.sh"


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

    def test_fresh_flag_wipes_target_dir_and_skips_demo_db_seeding(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            fresh_dir = tmp_path / "fresh-data"
            fresh_dir.mkdir()
            (fresh_dir / "stale.txt").write_text("old state")
            run_dir = tmp_path / "run-1"

            res = self._run_verify(
                ["launch", "--fresh"],
                {
                    "VERIFY_FRESH_DATA_DIR": str(fresh_dir),
                    "VERIFY_RUN_DIR": str(run_dir),
                    "VERIFY_PORT": "19421",
                    "TAURI_WEBDRIVER_PORT": "19445",
                },
            )
            self.assertEqual(res.returncode, 0, msg=res.stderr + res.stdout)
            self.assertTrue(fresh_dir.exists())
            self.assertFalse((fresh_dir / "stale.txt").exists(), "stale files must be wiped by --fresh")
            self.assertFalse((fresh_dir / "emailops.db").exists(), "--fresh must not pre-seed demo DB")
            self.assertEqual((run_dir / "data_dir").read_text().strip(), str(fresh_dir))
            self.assertIn("dry-run", res.stdout)

    def test_fresh_flag_refuses_production_data_dir(self):
        with tempfile.TemporaryDirectory() as tmp:
            run_dir = pathlib.Path(tmp) / "run-prod"
            res = self._run_verify(
                ["launch", "--fresh"],
                {
                    "VERIFY_FRESH_DATA_DIR": "/Users/test/Library/Application Support/com.emailops.app",
                    "VERIFY_RUN_DIR": str(run_dir),
                    "VERIFY_PORT": "19422",
                    "TAURI_WEBDRIVER_PORT": "19446",
                },
            )
            self.assertNotEqual(res.returncode, 0)
            self.assertIn("production", res.stderr.lower())

    def test_unknown_launch_option_fails_fast(self):
        res = self._run_verify(["launch", "--bogus-flag"])
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("unknown launch option", res.stderr.lower())


if __name__ == "__main__":
    unittest.main()
