#!/bin/sh
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$HERE"
rustup run 1.99.1 cargo test --locked
rustup run 1.99.1 cargo build --locked
OUT=${1:-screenshots}
mkdir -p "$OUT"
render() {
    name=$1 scene=$2 size=$3
    shift 3
    ./target/debug/opencode-inbox --scene "$scene" --size "$size" --scale 1 --settle \
        --snap "$OUT/$name.png" --tree "$OUT/$name.json" "$@"
}
render decision fixture 1080x760
for scene in snooze empty projects projects-empty-tasks checklist selected sending sent failed send-failed offline hidden sessions timeline; do
    render "$scene" "fixture-$scene" 1080x760
done
mkdir -p "$OUT/tray"
for scene in tray tray-always tray-reject tray-settled; do
    for theme in light dark; do
        ./target/debug/opencode-inbox --scene "fixture-$scene" --theme "$theme" \
            --size 1080x760 --scale 2 --settle \
            --snap "$OUT/tray/$scene-$theme.png" --tree "$OUT/tray/$scene-$theme.json"
    done
done
render tray/tray-always-focused fixture-tray-always 1080x760 --script tests/focus-approval-reader.json --at .15
render compact fixture 560x640
render medium fixture 900x720
render wide fixture 1440x900
render focused-toolbar fixture 1080x760 --script tests/focus-toolbar.json --at .15
for item in list:fixture:row-verify choice:fixture:choice-0 send:fixture-selected:card-primary snooze:fixture-snooze:snooze-1; do
    name=${item%%:*}
    rest=${item#*:}
    script="$OUT/focus-$name.script.json"
    printf '[{"t":0.05,"focus_key":"%s"}]\n' "${rest#*:}" > "$script"
    render "focus-$name" "${rest%%:*}" 1080x760 --script "$script" --at .15
done
