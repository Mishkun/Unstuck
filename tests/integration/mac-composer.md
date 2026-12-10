# Installed macOS reply composer acceptance

Run the private service and fixture checks without opening the desktop app:

```sh
bun tests/integration/mac_composer.ts --service-only
```

Physical drag and Quick Look require an interactive desktop. Run this mode only in a dedicated macOS virtual machine with no human using its desktop. On a shared Mac, use the covered-window checks in [the native runtime guide](../../integrations/rune/RUNTIME.md). In the VM, install the updated native bundle and quit its resident Inbox before running:

```sh
INBOX_DEDICATED_TEST_VM=1 bun tests/integration/mac_composer.ts \
  --app "$HOME/Applications/Async Inbox Native.app" \
  --out /absolute/path/to/new-evidence-directory
```

Requirements: macOS with Command Line Tools, Bun 1.3.6, OpenCode 2.4.3, the
matching plugin/bridge checkout with its dependencies, and an unlocked 2× main
display with room for a 1080×760 pt window. The runner needs Accessibility,
event-posting and Screen Recording permission. Keep the resident Inbox
closed inside the VM. The driver checks the hypervisor flag before starting its desktop fixture.

The runner verifies the existing bundle signature, records the installed
executable's SHA-256, and launches that executable directly. The signed app,
Launch Services configuration and login job are untouched. It starts a local
OpenCode service with fresh HOME/XDG directories, a disposable workspace and
one loopback fake vision model. The desktop gets a clean environment with
explicit bridge checkout and project root. Private discovery and the service
PID are checked before use, desktop SDK autostart is blocked, and the app and
service can connect only to their respective private loopback endpoint. The
tray's separate Rex/counts integration is disabled for this run.

For each theme the driver types a sentence and drops two generated files at
distinct mid-sentence offsets. It maps those offsets through the actual AX text
range and moves the caret away before each drop. An AppKit `NSDraggingSource`
advertises a file URL and WindowServer routes the physical drag events; the
driver checks exact file bytes and anchor positions in the service draft.
It opens the first inline token's native Quick Look panel, closes it with
Escape, clicks × to remove the token, undoes the edit, checks the enabled
**Send** button, and sends with Cmd+Enter.
The recipient transcript and the fake model request must contain the ordered
markers and original PNG bytes, and the Inbox must show an admitted receipt.
An edited retired FYI is suppressed by its original identity in both list and
history; a normal post with the same original wording remains in both. The
driver then edits that same visible post to “Build comparison is ready.” before
opening the app, and checks its identity in the native queue and reopened
history.

Between themes and on completion the driver requests ordinary macOS Quit for
its exact fixture PID and waits for exit. If Quit is refused or remains pending,
the runner stops and reports the fixture path and process IDs. Resolve any
unsaved-changes dialog yourself; the runner leaves the native process, private
drafts, service and loopback recipient intact. The service and recipient stop
normally after the app has quit.

`--out` must be a new directory. Its `light/` and `dark/` PNGs capture the native
window by ID (2160×1520, with the Quick Look panel captured separately at its
own size). Sequence names include before drop, drag held, token rest/hover,
Quick Look, Escape, remove/Undo, and the receipt. `steps.json` records progress
and failures; a failed desktop run also keeps the fixture PID's AX tree when
available. Neither mode returns authentication details or captures the desktop.
