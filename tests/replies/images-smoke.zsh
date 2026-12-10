#!/bin/zsh
set -eu
BASE=${0:A:h:h:h}
BUN=$(command -v bun)
if (( $+commands[asdf] )); then BUN=$(asdf which bun); fi
ROOT=$(mktemp -d "${TMPDIR:-/tmp}/inbox-images.XXXXXX")
ROOT=${ROOT:A}
trap 'if [[ ! -e "$ROOT/state/opencode/service.json" ]]; then rm -rf -- "$ROOT"; fi' EXIT
mkdir -p "$ROOT"/{config,data,cache/opencode,state,tmp,vault/projects,vault/.archived}
git -C "$ROOT/vault" init -q
print '{}' > "$ROOT/cache/opencode/models.json"
cd "$ROOT"
env -i HOME="$ROOT" TMPDIR="$ROOT/tmp" PATH="$(dirname "$(which pj)"):$(dirname "$(which node)"):$(dirname "$(which opencode)"):/usr/bin:/bin:$(dirname "$BUN")" \
  XDG_CONFIG_HOME="$ROOT/config" XDG_DATA_HOME="$ROOT/data" XDG_CACHE_HOME="$ROOT/cache" XDG_STATE_HOME="$ROOT/state" \
  INBOX_PROJECT_ROOT="$ROOT/vault" OPENCODE_DISABLE_UPDATE=1 \
  timeout 90 "$BUN" "$BASE/tests/replies/images-isolated.ts"
