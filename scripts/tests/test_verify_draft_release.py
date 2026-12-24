"""verify_draft_release.py against a fake `gh` and a throwaway GPG key."""

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "verify_draft_release.py"
INSTALLERS = {
    "linux": ["EmailOps-linux.AppImage", "EmailOps-linux.deb"],
    "macos": ["EmailOps-CLI-macos.dmg", "EmailOps-macos.dmg"],
    "windows": [
        "EmailOps-windows-cuda-setup.exe",
        "EmailOps-windows-cuda.msi",
        "EmailOps-windows-setup.exe",
        "EmailOps-windows.msi",
    ],
}

pytestmark = pytest.mark.skipif(shutil.which("gpg") is None, reason="gpg not installed")

# `gh release view` prints release.json; `gh release download` copies the
# checksum files into --dir.
FAKE_GH = """#!{python}
import pathlib, shutil, sys
root = pathlib.Path({root!r})
if sys.argv[1:3] == ["release", "view"]:
    print((root / "release.json").read_text())
else:
    out = pathlib.Path(sys.argv[sys.argv.index("--dir") + 1])
    for f in root.glob("*SHA256SUMS*"):
        shutil.copy(f, out)
"""


def _sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class Draft:
    def __init__(self, root: Path, gpg_env: dict, public: Path):
        self.root, self.gpg_env, self.public = root, gpg_env, public
        self.is_draft = True
        self.digests = {n: _sha(n.encode()) for names in INSTALLERS.values() for n in names}
        self.sums = {p: {n: self.digests[n] for n in names} for p, names in INSTALLERS.items()}

    def verify(self, unattached: str | None = None, tamper_after_signing: str | None = None) -> subprocess.CompletedProcess:
        assets = dict(self.digests)
        for platform, entries in self.sums.items():
            f = self.root / f"EmailOps-{platform}-SHA256SUMS"
            f.write_text("".join(f"{sha}  {name}\n" for name, sha in entries.items()))
            subprocess.run(
                ["gpg", "--batch", "--yes", "--armor", "--detach-sign", "--output", f"{f}.asc", str(f)],
                env=self.gpg_env, check=True, capture_output=True,
            )
            if platform == tamper_after_signing:
                f.write_text(f.read_text() + "\n")
            for made in (f, Path(f"{f}.asc")):
                assets[made.name] = _sha(made.read_bytes())
        assets.pop(unattached, None)
        if unattached:
            (self.root / unattached).unlink()
        release = {
            "isDraft": self.is_draft,
            "assets": [{"name": n, "digest": d and f"sha256:{d}"} for n, d in assets.items()],
        }
        (self.root / "release.json").write_text(json.dumps(release))
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        (bin_dir / "gh").write_text(FAKE_GH.format(python=sys.executable, root=str(self.root)))
        (bin_dir / "gh").chmod(0o755)
        env = {
            **os.environ,
            "PATH": f"{bin_dir}:{os.environ['PATH']}",
            "RELEASE_SIGNING_PUBLIC_KEY": str(self.public),
        }
        return subprocess.run([sys.executable, str(SCRIPT), "v9.9.9"], env=env, capture_output=True, text=True, timeout=60)


@pytest.fixture(scope="module")
def key():
    yield from _make_key()


@pytest.fixture(scope="module")
def other_key():
    yield from _make_key()


def _make_key():
    # Short path: GPG's agent socket does not fit in a macOS temp dir.
    home = Path(tempfile.mkdtemp(dir="/tmp", prefix="vdr."))
    env = {**os.environ, "GNUPGHOME": str(home)}
    uid = "Test Release <release@example.test>"
    subprocess.run(
        ["gpg", "--batch", "--pinentry-mode", "loopback", "--passphrase", "", "--quick-gen-key", uid, "ed25519", "sign", "1d"],
        env=env, check=True, capture_output=True,
    )
    public = home / "public.asc"
    public.write_bytes(subprocess.run(["gpg", "--batch", "--armor", "--export", uid], env=env, check=True, capture_output=True).stdout)
    yield env, public
    subprocess.run(["gpgconf", "--kill", "gpg-agent"], env=env, capture_output=True)
    shutil.rmtree(home, ignore_errors=True)


@pytest.fixture
def draft(tmp_path, key):
    return Draft(tmp_path, *key)


def test_a_complete_draft_passes(draft):
    result = draft.verify()
    assert result.returncode == 0, result.stderr


def test_a_checksum_that_differs_from_the_asset_fails(draft):
    draft.sums["windows"]["EmailOps-windows.msi"] = _sha(b"the unsigned installer")
    result = draft.verify()
    assert result.returncode == 1
    assert "EmailOps-windows.msi" in result.stderr


def test_an_installer_missing_from_the_draft_fails(draft):
    del draft.digests["EmailOps-linux.deb"]
    result = draft.verify()
    assert result.returncode == 1
    assert "EmailOps-linux.deb" in result.stderr


def test_an_installer_no_checksum_covers_fails(draft):
    del draft.sums["windows"]["EmailOps-windows-cuda.msi"]
    result = draft.verify()
    assert result.returncode == 1
    assert "EmailOps-windows-cuda.msi" in result.stderr


def test_an_asset_github_has_not_digested_yet_fails(draft):
    draft.digests["EmailOps-macos.dmg"] = None
    result = draft.verify()
    assert result.returncode == 1
    assert "EmailOps-macos.dmg" in result.stderr


def test_a_checksum_file_changed_after_signing_fails(draft):
    result = draft.verify(tamper_after_signing="macos")
    assert result.returncode == 1
    assert "EmailOps-macos-SHA256SUMS" in result.stderr


def test_a_release_already_published_fails(draft):
    draft.is_draft = False
    result = draft.verify()
    assert result.returncode == 1
    assert "not a draft" in result.stderr


def test_an_attached_file_no_checksum_covers_fails(draft):
    draft.digests["EmailOps-linux.rpm"] = _sha(b"rpm")
    result = draft.verify()
    assert result.returncode == 1
    assert "EmailOps-linux.rpm" in result.stderr


def test_an_optional_installer_with_its_checksum_passes(draft):
    draft.digests["EmailOps-linux.rpm"] = draft.sums["linux"]["EmailOps-linux.rpm"] = _sha(b"rpm")
    result = draft.verify()
    assert result.returncode == 0, result.stderr


def test_sums_signed_by_a_key_other_than_the_published_one_fail(draft, other_key):
    draft.public = other_key[1]
    result = draft.verify()
    assert result.returncode == 1
    assert "bad signature" in result.stderr


@pytest.mark.parametrize("missing", ["EmailOps-windows-SHA256SUMS", "EmailOps-windows-SHA256SUMS.asc"])
def test_a_missing_checksum_file_or_signature_fails(draft, missing):
    result = draft.verify(unattached=missing)
    assert result.returncode == 1
    assert "EmailOps-windows-SHA256SUMS: it or its .asc" in result.stderr
