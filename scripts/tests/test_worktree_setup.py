"""scripts/worktree_setup.sh: prepare a fresh linked worktree in one idempotent run.

A new worktree has no node_modules, no bundled embedding GGUF and maybe no
build-target link. The script reuses what the main checkout already has
(node_modules when the lockfile matches, an APFS clone of the GGUF) and only
installs or downloads what it cannot reuse.
"""

import os
import shutil
import stat
import subprocess
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parents[1]
MODEL = Path("src-tauri/resources/models/nomic-embed-text-v1.5-q4_k_m.gguf")


def _git(cwd: Path, *args: str) -> None:
    subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True)


def _main_checkout(tmp_path: Path) -> Path:
    """A repo with copies of the scripts, an installed node_modules and the GGUF."""
    main = tmp_path / "main"
    (main / "scripts").mkdir(parents=True)
    for name in ("worktree_setup.sh", "gates.sh", "build_target.sh", "fetch_bundled_models.sh"):
        shutil.copy(SCRIPTS / name, main / "scripts" / name)
    (main / ".nvmrc").write_text("22\n")
    (main / "package-lock.json").write_text('{"lockfileVersion": 3}\n')
    _git(main, "init", "-q")
    _git(main, "add", ".")
    _git(main, "-c", "user.name=test", "-c", "user.email=test@example.com", "commit", "-q", "-m", "init")
    (main / "node_modules").mkdir()
    (main / MODEL).parent.mkdir(parents=True)
    (main / MODEL).write_bytes(b"gguf weights")
    return main


def _worktree(main: Path, tmp_path: Path) -> Path:
    worktree = tmp_path / "worktrees" / "task-1"
    _git(main, "worktree", "add", "-q", "--detach", str(worktree))
    return worktree


def _fake_tools(tmp_path: Path) -> Path:
    """A Node 22 and an npm that records its arguments instead of installing."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir(exist_ok=True)
    for name, body in {
        "node": 'echo "v22.0.0"',
        "npm": f'echo "$*" >> "{tmp_path}/npm.log"',
    }.items():
        tool = bin_dir / name
        tool.write_text(f"#!/bin/sh\n{body}\n")
        tool.chmod(tool.stat().st_mode | stat.S_IEXEC)
    return bin_dir


def _setup(worktree: Path, tmp_path: Path) -> subprocess.CompletedProcess:
    env = {
        **os.environ,
        "PATH": f"{_fake_tools(tmp_path)}:{os.environ['PATH']}",
        # No Build volume: build_target.sh link is a no-op.
        "BUILD_VOLUME": str(tmp_path / "no-build-volume"),
        # The GGUF must come from the main checkout, never the network.
        "BUNDLED_MODEL_URL": "http://127.0.0.1:9/unreachable.gguf",
    }
    return subprocess.run(
        ["bash", str(worktree / "scripts" / "worktree_setup.sh")],
        env=env,
        capture_output=True,
        text=True,
        timeout=60,
    )


def test_links_the_main_node_modules_when_the_lockfile_matches(tmp_path):
    main = _main_checkout(tmp_path)
    worktree = _worktree(main, tmp_path)

    result = _setup(worktree, tmp_path)

    assert result.returncode == 0, result.stderr
    assert (worktree / "node_modules").resolve() == (main / "node_modules").resolve()
    assert not (tmp_path / "npm.log").exists()


def test_installs_with_npm_ci_when_the_branch_changed_the_lockfile(tmp_path):
    main = _main_checkout(tmp_path)
    worktree = _worktree(main, tmp_path)
    (worktree / "package-lock.json").write_text('{"lockfileVersion": 3, "changed": true}\n')

    result = _setup(worktree, tmp_path)

    assert result.returncode == 0, result.stderr
    assert not (worktree / "node_modules").is_symlink()
    assert (tmp_path / "npm.log").read_text() == "ci\n"


def test_clones_the_bundled_model_from_the_main_checkout(tmp_path):
    main = _main_checkout(tmp_path)
    worktree = _worktree(main, tmp_path)

    result = _setup(worktree, tmp_path)

    assert result.returncode == 0, result.stderr
    assert not (worktree / MODEL).is_symlink()
    assert (worktree / MODEL).read_bytes() == b"gguf weights"


def test_a_second_run_changes_nothing(tmp_path):
    main = _main_checkout(tmp_path)
    worktree = _worktree(main, tmp_path)
    _setup(worktree, tmp_path)

    result = _setup(worktree, tmp_path)

    assert result.returncode == 0, result.stderr
    assert (worktree / "node_modules").resolve() == (main / "node_modules").resolve()
    assert not (tmp_path / "npm.log").exists()
    assert (worktree / MODEL).read_bytes() == b"gguf weights"
