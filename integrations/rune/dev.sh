#!/bin/sh
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
CHECKOUT=$(CDPATH= cd -- "$HERE/../.." && pwd)
if [ "$#" -eq 0 ]; then
    # Give each worktree a stable, private service, cache and bundle. Use a
    # disposable vault even if the caller's shell points at Agent Home.
    INSTANCE=$(printf '%s' "$CHECKOUT" | shasum -a 256 | cut -c 1-16)
    exec "$CHECKOUT/scripts/dev-instance" up "dev-shell-$INSTANCE"
fi
# With Rune arguments, never fall back to a live cargo run (for example
# --scene by itself opens a window). Ask Rune's own CLI parser to enforce it.
export ASYNC_INBOX_HEADLESS_ONLY=1
cd "$HERE"
exec rustup run 1.99.1 cargo run --locked -- "$@"
