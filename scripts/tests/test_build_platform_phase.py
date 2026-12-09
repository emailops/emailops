"""PHASE guards in scripts/build_platform.sh.

The compile/bundle split exists only for the signed Windows release build; a
wrong combination must stop before any download or compile starts.
"""

import os
import subprocess
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "build_platform.sh"


def _run(platform: str, **env: str) -> subprocess.CompletedProcess:
    full_env = {k: v for k, v in os.environ.items() if k not in {"PHASE", "SIGNED_BIN_DIR", "DYNAMIC_BACKENDS"}}
    full_env.update(env)
    return subprocess.run(
        ["bash", str(SCRIPT), platform],
        env=full_env,
        capture_output=True,
        text=True,
        timeout=30,
    )


@pytest.mark.parametrize("phase", ["compile", "bundle"])
def test_split_phases_are_windows_only(phase):
    result = _run("linux", PHASE=phase, DYNAMIC_BACKENDS="1")
    assert result.returncode == 2
    assert "only used for the signed Windows build" in result.stderr


@pytest.mark.parametrize("phase", ["compile", "bundle"])
def test_split_phases_need_dynamic_backends(phase):
    result = _run("windows", PHASE=phase)
    assert result.returncode == 2
    assert "needs DYNAMIC_BACKENDS=1" in result.stderr


def test_bundle_needs_the_signed_exe(tmp_path):
    result = _run("windows", PHASE="bundle", DYNAMIC_BACKENDS="1", SIGNED_BIN_DIR=str(tmp_path))
    assert result.returncode == 2
    assert "SIGNED_BIN_DIR" in result.stderr


def test_unknown_phase_is_rejected():
    result = _run("windows", PHASE="sign")
    assert result.returncode == 2
    assert "unknown PHASE" in result.stderr


@pytest.mark.parametrize("script_name", ["verify_platform.sh", "dist_platform.sh"])
def test_windows_scripts_honor_cargo_target_dir_only_in_ci(script_name):
    script = SCRIPT.parent / script_name
    base_env = {k: v for k, v in os.environ.items() if k not in {"CI", "CARGO_TARGET_DIR"}}

    # In CI, a caller-supplied CARGO_TARGET_DIR (e.g. D:/ct) must be used.
    ci_res = subprocess.run(
        ["bash", str(script), "windows"],
        env={**base_env, "CI": "true", "CARGO_TARGET_DIR": "/nonexistent-ci-ct"},
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert ci_res.returncode != 0
    assert "/nonexistent-ci-ct" in (ci_res.stdout + ci_res.stderr)

    # Outside CI, an ambient long CARGO_TARGET_DIR must be overridden back to
    # C:/ct so local Windows builds never regress into MSVC C1041.
    local_res = subprocess.run(
        ["bash", str(script), "windows"],
        env={**base_env, "CARGO_TARGET_DIR": "/some/very/long/ambient/target"},
        capture_output=True,
        text=True,
        timeout=30,
    )
    assert local_res.returncode != 0
    combined = local_res.stdout + local_res.stderr
    assert "/some/very/long/ambient/target" not in combined
    assert "C:/ct" in combined


def test_build_platform_matches_ci_only_cargo_target_dir_rule():
    # build_platform.sh downloads the model before printing TARGET_DIR, so run
    # its Windows CARGO_TARGET_DIR block directly under bash to test both paths.
    text = SCRIPT.read_text()
    start = text.index('if [ "$PLATFORM" = "windows" ]; then')
    end = text.index("\nTARGET_DIR=", start)
    snippet = text[start:end] + '\nTARGET_DIR="${CARGO_TARGET_DIR:-src-tauri/target}"\necho "$TARGET_DIR"\n'
    base_env = {k: v for k, v in os.environ.items() if k not in {"CI", "CARGO_TARGET_DIR"}}

    ci_out = subprocess.check_output(
        ["bash", "-c", f'PLATFORM=windows\n{snippet}'],
        env={**base_env, "CI": "true", "CARGO_TARGET_DIR": "D:/ct"},
        text=True,
    ).strip()
    assert ci_out == "D:/ct"

    local_out = subprocess.check_output(
        ["bash", "-c", f'PLATFORM=windows\n{snippet}'],
        env={**base_env, "CARGO_TARGET_DIR": "C:/some/very/long/ambient/target"},
        text=True,
    ).strip()
    assert local_out == "C:/ct"

