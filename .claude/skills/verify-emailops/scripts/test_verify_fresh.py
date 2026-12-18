"""Tests for `verify.sh launch --fresh` mode and its safety guards.

    cd .claude/skills/verify-emailops/scripts && python3 -m unittest test_verify_fresh
"""
from __future__ import annotations

import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

VERIFY_SH = pathlib.Path(__file__).resolve().parent / "verify.sh"


class VerifyFreshLaunchTest(unittest.TestCase):
    def setUp(self):
        # Run every test against an isolated temporary repo copy so the real
        # working tree is never written to or mutated by unit tests.
        self._tmp = tempfile.TemporaryDirectory()
        self.fake_repo = pathlib.Path(self._tmp.name).resolve()
        scripts_dir = self.fake_repo / ".claude" / "skills" / "verify-emailops" / "scripts"
        scripts_dir.mkdir(parents=True)
        self.fake_verify_sh = scripts_dir / "verify.sh"
        shutil.copy2(VERIFY_SH, self.fake_verify_sh)

        # Stub ensure_demo_db.sh to record if it is ever called.
        (self.fake_repo / "scripts").mkdir(parents=True)
        self.demo_seed_marker = self.fake_repo / ".demo-seed-called"
        stub = self.fake_repo / "scripts" / "ensure_demo_db.sh"
        stub.write_text(f"#!/usr/bin/env bash\ntouch '{self.demo_seed_marker}'\n", encoding="utf-8")
        stub.chmod(0o755)

    def tearDown(self):
        self._tmp.cleanup()

    def _run_verify(self, args, env_extra=None, dry_run=True):
        env = dict(os.environ)
        env.pop("VERIFY_DATA_DIR", None)
        env.pop("VERIFY_FRESH_DATA_DIR", None)
        env.pop("VERIFY_RUN_DIR", None)
        env.pop("VERIFY_LAUNCH_STOP_AFTER_PREP", None)
        if dry_run:
            env["VERIFY_LAUNCH_DRY_RUN"] = "1"
        else:
            env.pop("VERIFY_LAUNCH_DRY_RUN", None)
        if env_extra:
            env.update(env_extra)
        return subprocess.run(
            ["bash", str(self.fake_verify_sh), *args],
            capture_output=True,
            text=True,
            env=env,
        )

    def test_dry_run_validates_repo_fresh_dir_without_deleting_files(self):
        # Dry run must validate the path without mutating or deleting anything on disk.
        fresh_dir = self.fake_repo / ".emailops-verify-fresh-unit-test"
        fresh_dir.mkdir()
        marker = fresh_dir / "keep-in-dry-run.txt"
        marker.write_text("do not delete during dry run", encoding="utf-8")
        res = self._run_verify(
            ["launch", "--fresh"],
            {
                "VERIFY_FRESH_DATA_DIR": str(fresh_dir),
                "VERIFY_PORT": "19421",
                "TAURI_WEBDRIVER_PORT": "19445",
            },
            dry_run=True,
        )
        self.assertEqual(res.returncode, 0, msg=res.stderr + res.stdout)
        self.assertIn("dry-run: fresh=1", res.stdout)
        self.assertTrue(marker.exists(), "VERIFY_LAUNCH_DRY_RUN=1 must never delete files")

    def test_fresh_flag_wipes_target_dir_and_skips_demo_db_seeding(self):
        # Exercise the real wipe branch inside the isolated fake repo.
        fresh_dir = self.fake_repo / ".emailops-verify-fresh"
        fresh_dir.mkdir()
        stale_db = fresh_dir / "emailops.db"
        stale_db.write_text("stale state", encoding="utf-8")

        res = self._run_verify(
            ["launch", "--fresh"],
            {
                "VERIFY_LAUNCH_STOP_AFTER_PREP": "1",
                "VERIFY_PORT": "19423",
                "TAURI_WEBDRIVER_PORT": "19447",
            },
            dry_run=False,
        )
        self.assertEqual(res.returncode, 0, msg=res.stderr + res.stdout)
        self.assertIn("prep-complete: fresh=1", res.stdout)
        self.assertTrue(fresh_dir.is_dir(), "--fresh must recreate an empty target dir")
        self.assertFalse(stale_db.exists(), "--fresh must wipe previous state from the target dir")
        self.assertFalse(
            self.demo_seed_marker.exists(),
            "--fresh must not invoke scripts/ensure_demo_db.sh",
        )

    def test_fresh_refuses_paths_outside_repo_or_other_data_dirs(self):
        with tempfile.TemporaryDirectory() as external_tmp:
            bad_targets = [
                external_tmp,  # outside repo
                str(self.fake_repo / ".emailops-data"),
                str(self.fake_repo / ".emailops-demo-data"),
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
                    dry_run=True,
                )
                self.assertNotEqual(res.returncode, 0, msg=f"--fresh must refuse {target}")
                self.assertIn("refusing", res.stderr.lower())

    def test_unknown_launch_option_fails_fast(self):
        res = self._run_verify(["launch", "--bogus-flag"])
        self.assertNotEqual(res.returncode, 0)
        self.assertIn("unknown launch option", res.stderr.lower())


if __name__ == "__main__":
    unittest.main()
