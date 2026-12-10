#!/bin/bash
set -euo pipefail
HERE="$(cd -- "$(dirname -- "$0")" && pwd -P)"
mkdir -p "$HERE/build"
/usr/bin/xcrun swiftc -framework AppKit "$HERE/Core.swift" "$HERE/ProcessRunner.swift" \
  "$HERE/tests/main.swift" -o "$HERE/build/tests"
"$HERE/build/tests" "$HERE/inbox-tray.svg"
/usr/bin/xcrun swiftc -framework AppKit "$HERE/Core.swift" "$HERE/ProcessRunner.swift" \
  "$HERE/StatusItem.swift" "$HERE/tests/glyphs.swift" -o "$HERE/build/glyph-tests"
"$HERE/build/glyph-tests" "$HERE"
/usr/bin/python3 -B "$HERE/tests/test_installer.py"
