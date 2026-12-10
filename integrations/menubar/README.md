# Unstuck menu-bar item

The native Rune app owns an AppKit status item. Its 18×18 pt monochrome
templates use original geometry drawn for this repository and are covered by the
repository license. Idle (`inbox-tray.svg`) uses an open rectangle and a short
slot; waiting (`inbox-tray-waiting.svg`) adds a square marker. Unavailable uses
the idle template at 40% opacity. A monospaced-digit count follows the icon:

| State | Count |
|---|---|
| Zero | Bare tray |
| Unread blockers | `!N`, takes priority |
| Other unread items | `N` |
| Partial sources, positive known counts | `!N+` or `N+` (lower bound) |
| Partial sources, zero known counts | `?` (not caught up) |
| Startup / unavailable / malformed counts / timeout | `?` |

Last good counts remain only in the tooltip/accessibility description when
unavailable; stale values are never presented as current counts.

## Build, test, install

From the checkout:

```sh
bash integrations/menubar/test.sh
python3 integrations/rune/package.py --agent-home /absolute/path/to/agent-home
```

Install `Unstuck.app` as described in the [Rune packaging
guide](../rune/RUNTIME.md). Closing the window leaves the icon available.
**Quit Unstuck** uses the app’s normal draft-protected quit path and removes the icon.
`integrations/rune/install_login.py` registers a one-shot launch at the next
login and moves the identified older `Async Inbox.app` to Trash. If the
native login job already exists, it keeps its label and points to `Unstuck.app`
at the next login.

The app and child stderr/stdout are not logged. Errors shown in the UI are
fixed messages, never command output. Build configuration pins the actual
absolute Bun executable (not an asdf shim) and the checkout path. To use
another Bun executable, pass `--bun` to `package.py`. Rebuild/reinstall after
removing a pinned runtime version or moving the checkout.

## Counts contract

The app owns one reusable child, started lazily at the first poll:

```text
<pinned-bun> <absolute-checkout>/src/menubar/worker.ts
```

Every 10 seconds (2 seconds timer tolerance), on launch, wake, and Refresh, the
app writes exactly one newline to its stdin. The worker holds one aggregate
inbox and reuses its authenticated SDK clients and SSH transport.

Exactly one response line is allowed:

```json
{"status":"ok","counts":{"blockers":0,"others":0}}
```

or `{"status":"partial","counts":{"blockers":0,"others":2}}`,
or `{"status":"unavailable"}`. Counts are nonnegative integers. Partial source
coverage is labeled as a lower bound, never a complete low/zero total. No source errors or
credentials appear in the protocol.

There is a dedicated serial counts queue and a poll-in-flight guard.
Source reads have a 12-second deadline; the worker
has a 15-second request deadline, and the app has a 16-second response deadline.
These nested bounds allow cold local discovery and source cleanup to finish.
Malformed output, EOF, unavailable, or
timeout invalidates the worker. The next scheduled/manual poll starts one fresh
worker; there is no immediate restart loop.

The worker's private process group contains its SSH child. Quit closes stdin,
unsubscribes, and closes the transport. Cleanup waits 700 ms for graceful exit,
then sends group SIGTERM and, after up to 200 ms, SIGKILL; direct-child reaping
gets a final 200 ms bound. This also handles a hung worker without leaking SSH.
Worker stdin EOF, SIGINT, and SIGTERM use the same bounded cleanup. No additional
daemon, LaunchAgent, control socket, or shell interpolation is used.

`src/menubar/counts.ts` remains the backward-compatible one-shot CLI emitting
`{"blockers":0,"others":0}` or a nonzero exit.

## Clicking

Primary click opens the native Inbox even when counts are unavailable.
Right-click offers **Open Unstuck**, **Refresh**, and **Quit Unstuck**.

## Verification

Automated tests cover all count states, invalid payloads, stale/recovery,
template image decoding and sizing, process timeout, persistent worker reuse,
EOF/timeout/crash recovery, process-group descendant cleanup, and installer atomic,
idempotent writes and symlink protection. Installer tests only exercise pure
helpers in temporary directories under this integration; they do not install
or call launchctl. A visual sample is generated at `build/render-check.png`.

The Bun worker protocol tests run with `bun test tests/remote/counts-worker.test.ts`.

Human checks after explicit installation:

1. Inspect bare tray, `!N`, `N`, `?` in light/dark mode and VoiceOver. The
   native window and menu item share a single app. Render tests cannot verify the real menu bar's tint,
   padding, or VoiceOver navigation.
2. Stop the count service: `?` appears within roughly 17 seconds. Restore:
   next poll recovers. No stale count is shown as current.
3. On the next login, verify one native app and one status item. Close the
   window and reopen from the menu. Quit should remove the icon, and reopen
   should restore it once.
