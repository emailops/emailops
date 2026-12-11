"""Linked-worktree detection in scripts/gates.sh and scripts/mutants.sh.

A linked worktree is recognised by git (its git dir differs from the common
dir), not by its path: agent worktrees live under .claude/worktrees/ and
.claude/deskhand-worktrees/ alike. In one, gates.sh builds into the main
checkout's warm target instead of a cold one, and mutants.sh refuses to run.
"""

import os
import shutil
import stat
import subprocess
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]


def _git(cwd: Path, *args: str) -> None:
    subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True)


def _main_checkout(tmp_path: Path) -> Path:
    """A repo holding copies of the scripts, with a built src-tauri/target."""
    main = tmp_path / "main"
    (main / "scripts").mkdir(parents=True)
    for name in ("gates.sh", "mutants.sh"):
        shutil.copy(SCRIPTS / name, main / "scripts" / name)
    (main / ".nvmrc").write_text("22\n")
    _git(main, "init", "-q")
    _git(main, "add", ".")
    _git(main, "-c", "user.name=test", "-c", "user.email=test@example.com", "commit", "-q", "-m", "init")
    (main / "src-tauri" / "target").mkdir(parents=True)
    return main


def _fake_cargo(tmp_path: Path) -> Path:
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    cargo = bin_dir / "cargo"
    cargo.write_text('#!/bin/sh\necho "CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-}"\n')
    cargo.chmod(cargo.stat().st_mode | stat.S_IEXEC)
    return bin_dir


def _env(tmp_path: Path) -> dict:
    env = {**os.environ, "PATH": f"{_fake_cargo(tmp_path)}:{os.environ['PATH']}"}
    env.pop("CARGO_TARGET_DIR", None)
    return env


def _target_dir_seen_by_cargo(checkout: Path, tmp_path: Path) -> str:
    out = tmp_path / "out"
    subprocess.run(
        ["bash", str(checkout / "scripts" / "gates.sh"), "fmt", str(out)],
        env=_env(tmp_path),
        capture_output=True,
        text=True,
        timeout=30,
    )
    return (out / "fmt.txt").read_text().strip()


def test_gates_shares_main_target_with_a_worktree_outside_claude_worktrees(tmp_path):
    main = _main_checkout(tmp_path)
    worktree = tmp_path / "elsewhere" / "task-1"
    _git(main, "worktree", "add", "-q", "--detach", str(worktree))

    seen = _target_dir_seen_by_cargo(worktree, tmp_path)

    assert seen == f"CARGO_TARGET_DIR={(main / 'src-tauri' / 'target').resolve()}"


def test_gates_leaves_cargo_target_dir_unset_in_the_main_checkout(tmp_path):
    main = _main_checkout(tmp_path)

    seen = _target_dir_seen_by_cargo(main, tmp_path)

    assert seen == "CARGO_TARGET_DIR="


def test_mutants_refuses_to_run_in_a_worktree_outside_claude_worktrees(tmp_path):
    main = _main_checkout(tmp_path)
    worktree = tmp_path / "elsewhere" / "task-1"
    _git(main, "worktree", "add", "-q", "--detach", str(worktree))

    result = subprocess.run(
        ["bash", str(worktree / "scripts" / "mutants.sh"), "--list"],
        env=_env(tmp_path),
        capture_output=True,
        text=True,
        timeout=30,
    )

    assert result.returncode == 2
    assert "run from the main checkout" in result.stderr
