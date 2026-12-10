#!/bin/zsh
set -euo pipefail

if [[ $# -ne 2 ]]; then
  print -u2 "Usage: zsh tests/cards/goal-service-capture.zsh SERVICE_ROWS_JSON ARTIFACT_DIR"
  exit 2
fi

ROOT=${0:A:h}/../..
ROWS=${1:A}
OUT=${2:A}
RUNE=$ROOT/integrations/rune
[[ -f $ROWS ]] || { print -u2 "Missing safe service-row export: $ROWS"; exit 1 }
mkdir -p "$OUT"

# Named scenes never start the bridge. The only service data is the exported
# JSON file; State::snapshot applies the same id/source adaptation as live.
(
  cd "$RUNE"
  rustup run 1.99.1 cargo build --locked
)
for name in b-root-pause c-root-complete d-legacy; do
  ASYNC_INBOX_GOAL_ROWS=$ROWS ASYNC_INBOX_GOAL_ROW=$name \
    "$RUNE/target/debug/opencode-inbox" \
    --scene fixture-goal-service-rows --size 1080x760 --scale 1 --settle \
    --snap "$OUT/$name.png" --tree "$OUT/$name.json"
done
