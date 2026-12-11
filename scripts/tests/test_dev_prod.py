"""scripts/dev_prod.py: `make dev` on the real data dir only when this branch would not migrate it.

A dev build applies the branch's new migrations to the DB it opens, and the
installed release then refuses that DB. The script reads the real data dir and
its schema version from `emailops-cli doctor --json` (a read-only open) and
starts `make dev` there only when this branch ships no migration the DB lacks.
"""

import json
import os
import pathlib
import stat
import subprocess
import sys

SCRIPTS = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(SCRIPTS))
from dev_prod import decide  # noqa: E402

DATA_DIR = "/Users/someone/Library/Application Support/com.emailops.app"


def envelope(schema_version, latest_migration):
    return {
        "ok": True,
        "data": {"dataDir": DATA_DIR, "schemaVersion": schema_version, "latestMigration": latest_migration},
        "error": None,
    }


def test_starts_when_the_db_has_every_migration_this_branch_ships():
    start, data_dir, _ = decide(envelope(49, 49))

    assert start
    assert data_dir == DATA_DIR


def test_refuses_when_this_branch_would_migrate_the_db():
    start, _, message = decide(envelope(49, 50))

    assert not start
    assert "V50" in message and "would migrate" in message


def test_refuses_when_the_db_is_newer_than_this_branch():
    start, _, message = decide(envelope(50, 49))

    assert not start
    assert "newer than this branch" in message


def test_refuses_a_db_with_no_recorded_migration():
    start, _, message = decide(envelope(None, 49))

    assert not start
    assert "would migrate" in message


def test_refuses_when_doctor_failed():
    failed = {"ok": False, "data": None, "error": {"code": "not_found", "message": "no database at /x/emailops.db"}}

    start, _, message = decide(failed)

    assert not start
    assert "no database at /x/emailops.db" in message


def _fake_tools(tmp_path, report):
    """A cargo that prints `report` as doctor would, and a make that records its arguments."""
    (tmp_path / "doctor.json").write_text(json.dumps(report))
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for name, body in {
        "cargo": f'echo "${{EMAILOPS_DATA_DIR-unset}}" > "{tmp_path}/cargo-env.log"\ncat "{tmp_path}/doctor.json"',
        "make": f'echo "$@" > "{tmp_path}/make.log"',
    }.items():
        tool = bin_dir / name
        tool.write_text(f"#!/bin/sh\n{body}\n")
        tool.chmod(tool.stat().st_mode | stat.S_IEXEC)
    return bin_dir


def _run(tmp_path, report):
    env = {
        **os.environ,
        "PATH": f"{_fake_tools(tmp_path, report)}:{os.environ['PATH']}",
        # What the Makefile's bare `export` hands every recipe.
        "EMAILOPS_DATA_DIR": "/repo/.emailops-data",
    }
    return subprocess.run(
        [sys.executable, str(SCRIPTS / "dev_prod.py")], env=env, capture_output=True, text=True, timeout=30
    )


def test_runs_doctor_on_the_real_data_dir_and_make_dev_on_what_it_reports(tmp_path):
    result = _run(tmp_path, envelope(49, 49))

    assert result.returncode == 0, result.stderr
    assert (tmp_path / "cargo-env.log").read_text().strip() == "unset"
    assert (tmp_path / "make.log").read_text().strip() == f"dev EMAILOPS_DATA_DIR={DATA_DIR}"


def test_does_not_start_make_dev_when_the_branch_would_migrate(tmp_path):
    result = _run(tmp_path, envelope(49, 50))

    assert result.returncode == 1
    assert not (tmp_path / "make.log").exists()
    assert "would migrate" in result.stderr
