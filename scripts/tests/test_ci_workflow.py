"""Performance and safety invariants of .github/workflows/ci.yml.

Guards the optimizations that keep PR CI fast without sacrificing safety:
- Every GitHub Action stays pinned to a 40-character commit SHA.
- In-flight PR runs cancel superseded commits in a per-PR group, while non-PR
  runs (`main`, `workflow_dispatch`) get unique `github.run_id` groups so
  back-to-back merges neither cancel each other nor serialize.
- Independent Linux test and bundle jobs start in parallel instead of
  serializing behind lint jobs.
- Windows `bundle` aligns `CARGO_TARGET_DIR` (`<drive>/ct`) with
  `Swatinem/rust-cache` (`workspaces` clamping to `<drive>:\\ct`) so Cargo
  actually reuses cached dependency artifacts instead of cold-compiling.
- `bundle` uploads installable PR artifacts, so it must never substitute a
  placeholder GGUF or override release optimization.
- `security` uses a SHA-256-verified prebuilt `cargo-audit` binary instead of
  compiling it from source on every run.
- `lint-backend` runs `cargo fmt` before slow steps and drops the redundant
  plain `cargo check --no-default-features` already covered by `clippy --tests`.
- `test` runs `--features desktop` in a single compile+test pass (covering the
  `command_future_budget` guard without compiling the crate twice).
"""

import ntpath
import re
from pathlib import Path

import yaml

WORKFLOW = Path(__file__).resolve().parents[2] / ".github" / "workflows" / "ci.yml"
SHA_RE = re.compile(r"^[^@]+@[0-9a-f]{40}$")


def _workflow() -> dict:
    return yaml.safe_load(WORKFLOW.read_text())


def _jobs() -> dict:
    return _workflow()["jobs"]


def _step_runs(job: dict) -> list[str]:
    return [step.get("run", "") for step in job.get("steps", []) if "run" in step]


def test_every_action_is_pinned_to_a_commit_sha():
    unpinned = [
        (job_name, step["uses"])
        for job_name, job in _jobs().items()
        for step in job.get("steps", [])
        if "uses" in step and not SHA_RE.match(step["uses"])
    ]
    assert unpinned == []


def test_pr_runs_cancel_superseded_commits_without_cancelling_or_queuing_main():
    conc = _workflow().get("concurrency")
    assert isinstance(conc, dict), "ci.yml must define top-level concurrency"

    group = str(conc.get("group", ""))
    assert "github.event_name == 'pull_request'" in group, (
        "concurrency.group must branch on pull_request so non-PR runs do not share a group"
    )
    assert "github.event.pull_request.number" in group, "PR runs must group by pull_request.number"
    assert "github.run_id" in group, (
        "non-PR runs must use github.run_id so back-to-back pushes to main never cancel or queue"
    )

    cancel = str(conc.get("cancel-in-progress", "")).strip()
    assert cancel == "${{ github.event_name == 'pull_request' }}", (
        f"cancel-in-progress must be strictly scoped to pull_request, got: {cancel!r}"
    )


def test_test_and_bundle_do_not_serialize_behind_lint():
    jobs = _jobs()
    assert not jobs["test"].get("needs"), "test job should start immediately instead of waiting on lint"
    assert not jobs["bundle"].get("needs"), "bundle job should start immediately instead of waiting on test"


def test_bundle_windows_caches_its_short_cargo_target_dir():
    steps = _jobs()["bundle"]["steps"]
    env_idx = next(
        (
            i
            for i, s in enumerate(steps)
            if "CARGO_TARGET_DIR=" in s.get("run", "") and "GITHUB_ENV" in s.get("run", "")
        ),
        None,
    )
    cache_idx = next(
        (i for i, s in enumerate(steps) if s.get("uses", "").startswith("Swatinem/rust-cache@")),
        None,
    )
    assert env_idx is not None, "bundle must export CARGO_TARGET_DIR to GITHUB_ENV before rust-cache for Windows"
    assert cache_idx is not None
    assert env_idx < cache_idx, "CARGO_TARGET_DIR must be exported BEFORE Swatinem/rust-cache runs"

    workspaces = str(steps[cache_idx].get("with", {}).get("workspaces", ""))
    match = re.search(r"src-tauri\s*->\s*([^\s'\"]+)", workspaces)
    assert match is not None, f"expected 'src-tauri -> <relative>' in workspaces, got: {workspaces!r}"
    rel_target = match.group(1)
    # Match Swatinem/rust-cache's `path.join(root, target)` semantics on Windows
    # (walking up past the drive root clamps at `<drive>:\\ct`).
    resolved = ntpath.normpath(ntpath.join(r"D:\a\emailops\emailops\src-tauri", rel_target))
    assert resolved == r"D:\ct", (
        f"Swatinem/rust-cache target {rel_target!r} resolved to {resolved!r}, expected D:\\ct"
    )


def test_bundle_ships_real_model_and_release_optimization():
    bundle = _jobs()["bundle"]
    assert "CARGO_PROFILE_RELEASE_OPT_LEVEL" not in bundle.get("env", {}), (
        "bundle uploads installable PR artifacts and must keep normal release optimization"
    )
    for step in bundle.get("steps", []):
        assert "CARGO_PROFILE_RELEASE_OPT_LEVEL" not in step.get("env", {})
        assert "nomic-embed-text-v1.5-q4_k_m.gguf" not in step.get("run", ""), (
            "bundle must never pack a placeholder GGUF into uploaded installers"
        )


def test_security_audit_uses_verified_prebuilt_binary_not_cargo_install():
    steps = _jobs()["security"]["steps"]
    runs = "\n".join(_step_runs(_jobs()["security"]))
    assert "cargo install" not in runs, "security job must not compile cargo-audit from source"
    assert "sha256sum --check" in runs, "prebuilt cargo-audit tarball must be SHA-256 verified"
    assert not any(s.get("uses", "").startswith("dtolnay/rust-toolchain@") for s in steps)


def test_lint_backend_fails_fast_on_fmt_and_skips_redundant_plain_check():
    steps = _jobs()["lint-backend"]["steps"]
    fmt_idx = next((i for i, s in enumerate(steps) if "cargo fmt" in s.get("run", "")), None)
    apt_idx = next((i for i, s in enumerate(steps) if "apt-get" in s.get("run", "")), None)
    assert fmt_idx is not None and apt_idx is not None
    assert fmt_idx < apt_idx, "cargo fmt should run before apt-get so formatting errors fail fast"

    plain_check = [
        s.get("run", "")
        for s in steps
        if re.search(r"cargo check\b.*--no-default-features\s*$", s.get("run", "").strip())
    ]
    assert plain_check == [], "plain cargo check --no-default-features is redundant with clippy --tests"


def test_linux_tests_cover_desktop_in_a_single_cargo_test_pass():
    cargo_test_steps = [
        s.get("run", "") for s in _jobs()["test"]["steps"] if "cargo test" in s.get("run", "")
    ]
    assert len(cargo_test_steps) == 1, "Linux test job should compile and run tests in a single cargo test pass"
    assert "--features desktop" in cargo_test_steps[0], (
        "Single cargo test pass must include --features desktop to exercise command_future_budget and commands/"
    )


def test_linux_jobs_cache_apt_archives():
    jobs = _jobs()
    for job_name in ("lint-backend", "test", "compile-llamacpp", "bundle"):
        steps = jobs[job_name]["steps"]
        cache_idx = next(
            (
                i
                for i, s in enumerate(steps)
                if s.get("uses", "").startswith("actions/cache@")
                and "apt-cache" in str(s.get("with", {}).get("path", ""))
            ),
            None,
        )
        apt_idx = next(
            (i for i, s in enumerate(steps) if "apt-get" in s.get("run", "")),
            None,
        )
        assert cache_idx is not None, f"{job_name} must cache ~/apt-cache with actions/cache"
        assert apt_idx is not None
        assert cache_idx < apt_idx, f"{job_name} must restore ~/apt-cache before apt-get runs"
        apt_run = steps[apt_idx]["run"]
        assert "Dir::Cache::archives=" in apt_run, f"{job_name} must point apt-get archives at ~/apt-cache"
        assert "APT::Keep-Downloaded-Packages=true" in apt_run, (
            f"{job_name} must keep downloaded .deb packages so actions/cache saves them"
        )
