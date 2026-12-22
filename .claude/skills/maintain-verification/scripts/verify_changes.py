#!/usr/bin/env python3
"""What changed since the last verified commit, mapped to features and layers.

    verify_changes.py [<since-commit>]

Reads .claude/skills/verify-emailops/verified.json (last verified commit) unless a
commit is given, lists the touched files per feature through features.json, and,
when a *-full run exists, which test layers that feature has today.
"""
import json, pathlib, re, subprocess, sys, collections

REPO = pathlib.Path(__file__).resolve().parents[4]
SKILL = REPO / ".claude/skills/verify-emailops"
manifest = json.loads((SKILL / "features.json").read_text())
SHARED = "Transversal (compartido por todas las funciones)"

def rust_module(path):
    # Only a final `/mod` is dropped: `ai/model_manager` keeps its name.
    return re.sub(r"/mod$", "", re.sub(r"\.rs$", "", path).replace("src-tauri/src/", "")).replace("/", "::")
def feature_of(path):
    if any(path.startswith(pref) for pref in manifest.get("transversal", {}).get("paths", [])):
        return SHARED
    for f in manifest["features"]:
        if any(path.startswith(pref) for pref in f.get("paths", [])): return f["name"]
    # Longest matching prefix wins, as in verify_all.py.
    if path.startswith("src-tauri/src/"):
        mod = rust_module(path)
        prefixes = [(pref, f["name"]) for f in manifest["features"] for pref in f.get("rust", [])]
        hits = [(len(pref), name) for pref, name in prefixes if mod == pref or mod.startswith(pref + "::")]
        if hits: return max(hits, key=lambda h: h[0])[1]
        # A parent module (`models`, `db`) is its children's feature only when they all share one.
        below = {name for pref, name in prefixes if pref.startswith(mod + "::")}
        if below: return below.pop() if len(below) == 1 else SHARED
    if path.startswith("src/"):
        hits = [(len(pref), f["name"]) for f in manifest["features"] for pref in f.get("vitest", []) if path.startswith(pref)]
        if hits: return max(hits, key=lambda h: h[0])[1]
        if path.startswith("src/locales/"): return "Ajustes, idioma y actualizaciones"
    if path.startswith("src-tauri/migrations/"): return "Transversal (migración: revisar paridad de esquema y oráculos SQL)"
    if path.startswith("src-tauri/evals/"): return "Chat con el buzón (evals)"
    return "Transversal / sin mapear"

def main():
    verified = json.loads((SKILL / "verified.json").read_text()) if (SKILL / "verified.json").exists() else {}
    since = sys.argv[1] if len(sys.argv) > 1 else verified.get("commit")
    if not since:
        print("no verified.json and no commit given"); sys.exit(0)
    files = subprocess.run(["git", "diff", "--name-only", f"{since}..HEAD"], cwd=REPO, capture_output=True, text=True).stdout.split()
    staged = subprocess.run(["git", "status", "--short"], cwd=REPO, capture_output=True, text=True).stdout.splitlines()
    files += [l.split()[-1] for l in staged if l.strip()]

    touched = collections.defaultdict(list)
    for fpath in sorted(set(files)): touched[feature_of(fpath)].append(fpath)

    runs = sorted(p for p in (REPO / "src-tauri/reports/verify").glob("*-full") if (p / "results.json").exists())
    layers_by_feature = {}
    if runs:
        for r in json.loads((runs[-1] / "results.json").read_text())["records"]:
            layers_by_feature.setdefault(r["feature"], set()).add(r["type"])

    print(f"since {since}: {len(set(files))} files touched\n")
    for feat, fl in touched.items():
        have = sorted(layers_by_feature.get(feat, []))
        missing = [t for t in ("unit", "integration", "contract", "e2e", "eval") if t not in have]
        print(f"== {feat}")
        for fpath in fl: print(f"   {fpath}")
        if runs: print(f"   layers today: {', '.join(have) or 'none'} | missing: {', '.join(missing) or 'none'}")
        print()

if __name__ == "__main__":
    main()
