"""generate_windows_manifests.py: the winget and Scoop manifests of a release."""

import importlib.util
import json
import urllib.error
from pathlib import Path

import pytest
import yaml

SCRIPT = Path(__file__).resolve().parent.parent / "generate_windows_manifests.py"
spec = importlib.util.spec_from_file_location("generate_windows_manifests", SCRIPT)
gen = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gen)

SHA = "ab" * 32
URL = "https://github.com/emailops/emailops/releases/download/v9.9.9/EmailOps-windows-setup.exe"


def _release(**changes) -> dict:
    return {
        "tag_name": "v9.9.9",
        "published_at": "2026-12-11T11:28:35Z",
        "draft": False,
        "prerelease": False,
        "assets": [
            {"name": "EmailOps-windows-cuda-setup.exe", "digest": "sha256:" + "cd" * 32},
            {"name": "EmailOps-windows-setup.exe", "digest": f"sha256:{SHA}"},
        ],
        **changes,
    }


def test_winget_manifests_describe_the_default_installer(tmp_path):
    gen.write_manifests(_release(), tmp_path)
    files = {p.name: yaml.safe_load(p.read_text()) for p in (tmp_path / "winget").iterdir()}
    assert sorted(files) == [
        "EmailOps.EmailOps.installer.yaml",
        "EmailOps.EmailOps.locale.en-US.yaml",
        "EmailOps.EmailOps.yaml",
    ]
    assert {m["PackageVersion"] for m in files.values()} == {"9.9.9"}
    assert len({m["ManifestVersion"] for m in files.values()}) == 1
    installer = files["EmailOps.EmailOps.installer.yaml"]
    assert installer["Installers"] == [
        {"Architecture": "x64", "InstallerUrl": URL, "InstallerSha256": SHA.upper()}
    ]
    assert installer["Scope"] == "user"
    assert installer["InstallerType"] == "nullsoft"
    # Without a `publisher`, Tauri registers the second part of the identifier.
    config = json.loads((SCRIPT.parent.parent / "src-tauri" / "tauri.conf.json").read_text())
    product = config["productName"]
    publisher = config["bundle"].get("publisher") or config["identifier"].split(".")[1]
    assert installer["ProductCode"] == product
    assert installer["AppsAndFeaturesEntries"] == [
        {"DisplayName": product, "Publisher": publisher, "ProductCode": product}
    ]


def test_scoop_manifest_extracts_the_installer_and_updates_itself(tmp_path):
    gen.write_manifests(_release(), tmp_path)
    scoop = json.loads((tmp_path / "scoop" / "emailops.json").read_text())
    assert scoop["version"] == "9.9.9"
    assert scoop["architecture"]["64bit"] == {"url": f"{URL}#/dl.7z", "hash": SHA}
    template = scoop["autoupdate"]["architecture"]["64bit"]["url"]
    assert template.replace("$version", "9.9.9") == f"{URL}#/dl.7z"


@pytest.mark.parametrize(
    "release",
    [
        _release(assets=[]),
        _release(assets=[{"name": "EmailOps-windows-setup.exe", "digest": None}]),
        _release(draft=True),
        _release(prerelease=True),
        _release(tag_name="9.9.9"),
        _release(tag_name="v9.9.9-rc1"),
    ],
)
def test_refuses_a_release_that_cannot_be_installed_from(tmp_path, release):
    with pytest.raises(SystemExit):
        gen.write_manifests(release, tmp_path)
    assert list(tmp_path.iterdir()) == []


@pytest.mark.parametrize(
    "failure",
    [
        urllib.error.HTTPError("https://api.github.com", 404, "Not Found", None, None),
        urllib.error.URLError("no network"),
    ],
)
def test_a_release_that_cannot_be_read_ends_with_a_clear_error(monkeypatch, failure):
    def fail(*_args, **_kwargs):
        raise failure

    monkeypatch.setattr(gen.urllib.request, "urlopen", fail)
    with pytest.raises(SystemExit, match="ERROR: could not read release v9.9.9"):
        gen.fetch_release("v9.9.9")
