#!/usr/bin/env bash
# Prepare a fresh checkout for gates, tests and the app. Idempotent: each step
# checks first and leaves what is already there alone.
#
#   node_modules  symlink to the main checkout's when package-lock.json is the
#                 same (no install, no disk); otherwise `npm ci` under the
#                 .nvmrc Node.
#   bundled GGUF  clone of the main checkout's copy (APFS clone on macOS: no
#                 extra disk), then fetch_bundled_models.sh, which downloads
#                 and verifies it only when it is still missing.
#   build target  scripts/build_target.sh link (lefthook's post-checkout job,
#                 re-run here in case the hook did not fire).
#
# Usage: scripts/worktree_setup.sh      (make worktree-setup)
set -euo pipefail

cd "$(dirname "$0")/.."
MAIN="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")"
MODEL="src-tauri/resources/models/nomic-embed-text-v1.5-q4_k_m.gguf"

if [[ -e node_modules ]]; then
  echo "[worktree-setup] node_modules already present"
elif [[ -d "$MAIN/node_modules" ]] && cmp -s package-lock.json "$MAIN/package-lock.json"; then
  ln -s "$MAIN/node_modules" node_modules
  echo "[worktree-setup] node_modules -> $MAIN/node_modules"
else
  if ! node_bin="$(bash scripts/gates.sh node-bin)"; then
    echo "[worktree-setup] no Node $(tr -d ' \n' < .nvmrc) found (PATH, nvm or fnm) for npm ci" >&2
    exit 1
  fi
  PATH="$node_bin:$PATH" npm ci
fi

if [[ ! -f "$MODEL" && -f "$MAIN/$MODEL" ]]; then
  mkdir -p "$(dirname "$MODEL")"
  if [[ "$(uname)" == Darwin ]]; then cp -c "$MAIN/$MODEL" "$MODEL"; else cp "$MAIN/$MODEL" "$MODEL"; fi
  echo "[worktree-setup] cloned $MODEL from $MAIN"
fi
bash scripts/fetch_bundled_models.sh

bash scripts/build_target.sh link
