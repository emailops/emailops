#!/usr/bin/env python3
"""Generate the winget and Scoop manifests from a published GitHub release.

Like `generate_cask.sh`, it reads GitHub's own sha256 digests from the public
API, so nothing is downloaded and no auth is needed:

    scripts/generate_windows_manifests.py            # latest release
    scripts/generate_windows_manifests.py v0.7.1     # specific tag

Both describe EmailOps-windows-setup.exe, the default (Vulkan) build. Where the
files go next: packaging/windows/README.md.
"""

from __future__ import annotations

import json
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

REPO = "emailops/emailops"
ASSET = "EmailOps-windows-setup.exe"
OUT = Path(__file__).resolve().parent.parent / "packaging" / "windows"
PACKAGE_ID = "EmailOps.EmailOps"
WINGET_SCHEMA = "1.28.0"
DESCRIPTION = "Privacy-first, AI-native email client that runs its AI on your computer"


def fetch_release(tag: str | None) -> dict:
    which = f"tags/{tag}" if tag else "latest"
    request = urllib.request.Request(
        f"https://api.github.com/repos/{REPO}/releases/{which}",
        headers={"Accept": "application/vnd.github+json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response)
    except urllib.error.URLError as error:
        sys.exit(f"ERROR: could not read release {tag or 'latest'} from GitHub: {error}")


def winget_file(kind: str, version: str, body: str) -> str:
    return (
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.{kind}.{WINGET_SCHEMA}.schema.json\n\n"
        f"PackageIdentifier: {PACKAGE_ID}\n"
        f"PackageVersion: {version}\n"
        f"{body}"
        f"ManifestType: {kind}\n"
        f"ManifestVersion: {WINGET_SCHEMA}\n"
    )


def winget_manifests(version: str, sha: str, date: str) -> dict[str, str]:
    # ProductCode is the uninstall key the Tauri installer writes, and its
    # Publisher comes from the app identifier (com.emailops.app).
    installer = f"""InstallerType: nullsoft
Scope: user
UpgradeBehavior: install
ProductCode: EmailOps
ReleaseDate: {date}
AppsAndFeaturesEntries:
- DisplayName: EmailOps
  Publisher: emailops
  ProductCode: EmailOps
Installers:
- Architecture: x64
  InstallerUrl: https://github.com/{REPO}/releases/download/v{version}/{ASSET}
  InstallerSha256: {sha.upper()}
"""
    locale = f"""PackageLocale: en-US
Publisher: EmailOps
PublisherUrl: https://getemailops.com
PublisherSupportUrl: https://github.com/{REPO}/issues
PackageName: EmailOps
PackageUrl: https://github.com/{REPO}
License: Apache-2.0
LicenseUrl: https://github.com/{REPO}/blob/main/LICENSE
ShortDescription: {DESCRIPTION}
Moniker: emailops
Tags:
- ai
- email
- email-client
- gmail
- imap
- local-ai
- outlook
ReleaseNotesUrl: https://github.com/{REPO}/releases/tag/v{version}
"""
    return {
        f"{PACKAGE_ID}.yaml": winget_file("version", version, "DefaultLocale: en-US\n"),
        f"{PACKAGE_ID}.installer.yaml": winget_file("installer", version, installer),
        f"{PACKAGE_ID}.locale.en-US.yaml": winget_file("defaultLocale", version, locale),
    }


def scoop_manifest(version: str, sha: str) -> str:
    # `#/dl.7z` makes Scoop unpack the installer instead of running it.
    url = f"https://github.com/{REPO}/releases/download/v{{}}/{ASSET}#/dl.7z"
    manifest = {
        "version": version,
        "description": DESCRIPTION,
        "homepage": "https://getemailops.com",
        "license": "Apache-2.0",
        "architecture": {"64bit": {"url": url.format(version), "hash": sha}},
        "post_install": 'Remove-Item "$dir\\`$PLUGINSDIR", "$dir\\uninstall.exe" -Force -Recurse -ErrorAction Ignore',
        "shortcuts": [["emailops.exe", "EmailOps"]],
        "checkver": {"github": f"https://github.com/{REPO}"},
        "autoupdate": {"architecture": {"64bit": {"url": url.format("$version")}}},
    }
    return json.dumps(manifest, indent=4) + "\n"


def write_manifests(release: dict, out: Path) -> str:
    tag = release["tag_name"]
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        sys.exit(f"ERROR: {tag} is not a vX.Y.Z release tag.")
    if release.get("draft") or release.get("prerelease"):
        sys.exit(f"ERROR: {tag} is a draft or a pre-release; publish it first.")
    digest = next((a.get("digest") or "" for a in release["assets"] if a["name"] == ASSET), "")
    if not digest.startswith("sha256:"):
        sys.exit(f"ERROR: {ASSET} not found on {tag}, or GitHub has not computed its digest yet.")
    version, sha = tag.removeprefix("v"), digest.removeprefix("sha256:")

    winget = winget_manifests(version, sha, release["published_at"][:10])
    files = {f"winget/{name}": text for name, text in winget.items()}
    files["scoop/emailops.json"] = scoop_manifest(version, sha)
    for name, text in files.items():
        (out / name).parent.mkdir(parents=True, exist_ok=True)
        (out / name).write_text(text)
    return version


if __name__ == "__main__":
    written = write_manifests(fetch_release(sys.argv[1] if len(sys.argv) > 1 else None), OUT)
    print(f"Wrote {OUT}/winget and {OUT}/scoop (version {written})")
