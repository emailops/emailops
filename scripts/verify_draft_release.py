"""Check a draft GitHub release before it is published.

    make verify-draft TAG=vX.Y.Z

Passes only when the release is still a draft, carries every installer, and the
GPG-signed EmailOps-<platform>-SHA256SUMS list each of them with the sha256
digest GitHub computed for the uploaded file. Only the checksum files are
downloaded. Every problem is reported, not just the first.

RELEASE_SIGNING_PUBLIC_KEY overrides the key (default: docs/release-signing-key.asc).
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
INSTALLERS = {
    "linux": {"EmailOps-linux.AppImage", "EmailOps-linux.deb"},
    "macos": {"EmailOps-CLI-macos.dmg", "EmailOps-macos.dmg"},
    "windows": {
        "EmailOps-windows-cuda-setup.exe",
        "EmailOps-windows-cuda.msi",
        "EmailOps-windows-setup.exe",
        "EmailOps-windows.msi",
    },
}


def parse_sums(text):
    """{file name: sha256} from `sha256sum` output, text or binary mode."""
    sums = {}
    for line in text.splitlines():
        if line.strip():
            sha, name = line.split(maxsplit=1)
            sums[name.lstrip("*")] = sha
    return sums


def checksum_problems(platform, sums, digests):
    """What is wrong with one platform's sums, given the release's digests."""
    problems = []
    for name in sorted(INSTALLERS[platform] | set(sums)):
        if name not in digests:
            problems.append(f"{name}: not attached to the release")
        elif not digests[name]:
            problems.append(f"{name}: GitHub has no digest for it yet; retry in a minute")
        elif name not in sums:
            problems.append(f"{name}: missing from EmailOps-{platform}-SHA256SUMS")
        elif sums[name] != digests[name]:
            problems.append(f"{name}: checksum {sums[name]} but the attached file is {digests[name]}")
    return problems


def signature_error(sums_file, public_key):
    """gpg's message when the .asc is not a good signature by public_key, else None."""
    # Under /tmp: GPG's agent socket does not fit in a macOS temp dir. The
    # keyring holds only the published key, so no other key can pass.
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="vdr.") as home:
        gpg = ["gpg", "--batch", "--homedir", home]
        for args in (["--import", str(public_key)], ["--verify", f"{sums_file}.asc", str(sums_file)]):
            result = subprocess.run([*gpg, *args], capture_output=True, text=True)
            if result.returncode != 0:
                return result.stderr.strip()
    return None


def verify(tag, public_key):
    view = subprocess.run(
        ["gh", "release", "view", tag, "--json", "isDraft,assets"], check=True, stdout=subprocess.PIPE, text=True
    )
    release = json.loads(view.stdout)
    digests = {a["name"]: (a.get("digest") or "").replace("sha256:", "", 1) for a in release["assets"]}
    problems = [] if release["isDraft"] else [f"{tag} is not a draft: it is already published"]

    covered = set()
    with tempfile.TemporaryDirectory() as tmp:
        if any("SHA256SUMS" in name for name in digests):
            subprocess.run(
                ["gh", "release", "download", tag, "--dir", tmp, "--pattern", "*SHA256SUMS*"], check=True
            )
        for platform in INSTALLERS:
            sums_file = Path(tmp) / f"EmailOps-{platform}-SHA256SUMS"
            sums = {}
            if not sums_file.exists() or not Path(f"{sums_file}.asc").exists():
                problems.append(f"{sums_file.name}: it or its .asc is not attached to the release")
            else:
                error = signature_error(sums_file, public_key)
                if error:
                    problems.append(f"{sums_file.name}: bad signature: {error}")
                sums = parse_sums(sums_file.read_text())
            problems += checksum_problems(platform, sums, digests)
            covered |= INSTALLERS[platform] | set(sums) | {sums_file.name, f"{sums_file.name}.asc"}
    problems += [f"{name}: attached, but no checksum covers it" for name in sorted(set(digests) - covered)]
    return problems


def main():
    if len(sys.argv) != 2:
        sys.exit("usage: verify_draft_release.py vX.Y.Z")
    for tool in ("gh", "gpg"):
        if not shutil.which(tool):
            sys.exit(f"{tool} not found (brew install {'gnupg' if tool == 'gpg' else tool})")
    public_key = os.environ.get("RELEASE_SIGNING_PUBLIC_KEY") or ROOT / "docs" / "release-signing-key.asc"
    problems = verify(sys.argv[1], public_key)
    for problem in problems:
        print(f"ERROR: {problem}", file=sys.stderr)
    if problems:
        sys.exit(1)
    count = sum(len(names) for names in INSTALLERS.values())
    print(f"{sys.argv[1]}: draft with all {count} installers; checksums and signatures match")


if __name__ == "__main__":
    main()
