#!/usr/bin/env python3
"""Run `make dev` on the real data dir, only when this branch would not migrate it.

A dev build applies the branch's new migrations to the DB it opens, and the
installed release then refuses that DB until a release ships them. This asks
`emailops-cli doctor --json` for the real data dir (the folder chosen in the
app, else the platform default) and its schema version; doctor opens the DB
read-only and never migrates it. `make dev` starts there only when the DB
already has every migration this branch ships.

Usage: dev_prod.py      (make dev-prod)
"""

from __future__ import annotations  # type hints on the system python3 (3.9) `make` runs

import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCTOR = "cargo run --quiet --manifest-path src-tauri/Cargo.toml --no-default-features --features cli --bin emailops-cli -- doctor --json".split()


def decide(report: dict) -> tuple[bool, str, str]:
    """Whether `make dev` may open the data dir doctor reported: (start, data_dir, message). Pure."""
    if not report.get("ok"):
        return False, "", f"dev-prod: doctor failed: {report['error']['message']}"
    data = report["data"]
    data_dir, schema, latest = data["dataDir"], data["schemaVersion"], data["latestMigration"]
    if schema is None or latest > schema:
        return False, data_dir, (
            f"dev-prod: refusing: this branch ships migrations up to V{latest} and {data_dir} is at "
            f"V{schema or 0}; a dev build would migrate it and the installed release would then refuse it"
        )
    if schema > latest:
        return False, data_dir, (
            f"dev-prod: refusing: {data_dir} is at V{schema}, newer than this branch (V{latest}); "
            "the dev build would refuse to open it: rebase on main"
        )
    return True, data_dir, f"dev-prod: {data_dir} is at V{schema}, like this branch: starting make dev on it"


def main() -> int:
    os.chdir(ROOT)
    # The Makefile exports EMAILOPS_DATA_DIR (the checkout's .emailops-data); without
    # it doctor resolves the real data dir, the way the installed app does.
    env = {k: v for k, v in os.environ.items() if k != "EMAILOPS_DATA_DIR"}
    out = subprocess.run(DOCTOR, env=env, stdout=subprocess.PIPE, text=True).stdout
    try:
        report = json.loads(out)
    except json.JSONDecodeError:
        print(f"dev-prod: doctor printed no JSON report: {out[-500:]!r}", file=sys.stderr)
        return 1
    start, data_dir, message = decide(report)
    if not start:
        print(message, file=sys.stderr)
        return 1
    print(message)
    os.execvp("make", ["make", "dev", f"EMAILOPS_DATA_DIR={data_dir}"])


if __name__ == "__main__":
    sys.exit(main())
