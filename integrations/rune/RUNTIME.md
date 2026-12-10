# Native runtime

The sidekick uses paired dependencies:
`opencode-rune` at `440003f2e584c0ec102660383bc36085def5411e` and Rune at
`ec8729ef2605a4ad771a85b986cc357e63b79d62`. Browser and terminal are in the
normal build. Keep all Rune dependencies and the nine Rune patches in
`Cargo.toml` on the revision named by the pinned opencode-rune manifest.
The host and the surfaces exchange Rune types, so the two pins move together.

The browser engine uses the official [stable release index 27](https://anoma.ly/release/opencode-rune/history/browser-engine/stable/27.json),
which publishes engine `156.0.26-40` for this pin. Run Cargo from
`integrations/rune` so it reads `.cargo/config.toml`, as the test gate, scene
renderer, and packager do. The config sets the index at build time instead of
following the moving stable URL. The pinned crate still verifies the engine's
macOS Developer ID team (`5NZ4Q7NXJ4`).

Review upstream weekly and advance the pair when needed, in a separate
change. Update the engine index to the matching published release and review
the regenerated `Cargo.lock` with that change; all build and test
commands use the lockfile. In a fresh checkout, install the bridge's Bun
dependencies with `bun install --frozen-lockfile`. Run `scripts/test-gate --force`
and `scripts/scenes --check`, then smoke-test terminal input, browser startup with
a fresh engine directory, and bundle signing in a disposable dev instance.
The engine is a separately distributed, publisher-verified download; a
successful Rust build alone cannot verify first installation.

The project-scoped Rust toolchain is 1.99.1; the global default is not changed.
The terminal dependency uses the pinned Ghostty VT build. Its build script
reuses the revision- and architecture-keyed machine cache when available.

Upstream references:
- [opencode-rune manifest](https://github.com/anomalyco/opencode-rune/blob/440003f2e584c0ec102660383bc36085def5411e/Cargo.toml)
- [Hello example](https://github.com/anomalyco/rune/tree/ec8729ef2605a4ad771a85b986cc357e63b79d62/examples/hello)
- [Rune app and headless API](https://github.com/anomalyco/rune/blob/ec8729ef2605a4ad771a85b986cc357e63b79d62/crates/rune/README.md)

## Shared-desktop verification (macOS)

From the repository root:

```sh
(cd integrations/rune && rustup run 1.99.1 cargo build --release --locked)
scripts/covered-window observe --seconds 2
scripts/covered-window launch
scripts/covered-window acceptance
scripts/covered-window rehearsal --state hidden  # or visible, stopped
```

The driver creates a disposable private service and signed dev bundle. It checks the frontmost PID and the actual AX focused window before, during and after each run. A focus change invalidates the run; the driver never tries to restore focus. The launch check uses a windowless instance. Acceptance maps a transparent, click-through window behind other windows and compares PNGs read from Rune's live renderer through its private inspect socket. These are offscreen pixels, not evidence that the display presented a frame.

For extra native navigation, pass `acceptance --steps steps.json --result /path/to/new-summary.json`. Example: `[{"click":"projects-tab","present":["inbox-tab"]},{"click":"inbox-tab","present":["queue-scroll"]}]`. For a sidekick check, select the disposable card first: `[{"click":"first-fixture-row","present":["open-session"]},{"click":"open-session","present":["sidekick-terminal-body"]},{"click":"sidekick-expand","absent":["sidekick-queue"]},{"click":"sidekick-close","absent":["sidekick-content"]}]`. Only fixture selection and the fixed Inbox, Projects and sidekick controls are allowed. Add `--owner-probe-seconds 15` only when someone is already typing in their own scratch editor and can confirm the character arrived there. No global input is synthesized. The release rehearsal uses a disposable AppKit canary, never the installed Inbox.

## Run and inspect

```sh
sh dev.sh  # Start a private background instance for this worktree.
sh check-fixtures.sh
```

`check-fixtures.sh` runs Rust tests and renders synthetic fixture scenes to
`screenshots/`, with matching element trees. Headless runs and named scene runs
never start the bridge. These screenshots contain fixture data only.

The live window initializes a bridge in `ui::start(state, waker)`. `ui::poll`
drains responses at frame boundaries. `Backend` starts Bun and handles pipe IO
off the UI thread, waking Rune on incoming data and after ten seconds idle.
Dropping the backend closes its request channel and stdin, allows two seconds for
bridge EOF cleanup, then escalates to TERM and finally force kill if needed,
reaping the child before returning.
No transport retry is performed.

On macOS the app requests `.SF NS` / `.SF NS Mono`. Rune resolves these with
CoreText's system-font API and loads SFNS files already on the Mac; no Apple fonts
are bundled. The sidekick terminal uses Menlo by default. To choose another
installed font, set the `family` in
`$XDG_CONFIG_HOME/opencode/async-inbox-terminal.json` (default config directory:
`~/.config`). The unified draggable toolbar reserves the traffic-light region:
native button origin `(15,15)`, 86-point leading inset before the tray glyph.
Both native close and application quit ask `ui::may_close`; a false result defers
closing so the unsaved-changes dialog can run. `rune::single_instance` forwards
unbundled repeated launches; Launch Services handles installed-bundle activation.

The bridge protocol is one JSON object per line:

```json
{"id":"1","method":"snapshot","params":{}}
{"id":"1","ok":true,"result":{}}
{"id":"1","ok":false,"error":{"code":"example","message":"Example","outcome":"unknown","retryable":false}}
```

Rust assigns `u64` request IDs, serialized as decimal strings. `Response` contains
`id`, `result: Option<Value>`, `error: Option<String>` and
`error_detail: Option<Value>`. The last field preserves the bridge's structured
mutation outcome. Broken pipes and invalid responses produce errors, never
successful mutation acknowledgments.

## Headless scenes

From the repository root, render review PNGs and matching accessibility trees
instead of capturing a live window:

```sh
scripts/scenes --list
scripts/scenes --check
scripts/scenes queue reader --theme dark --size 1080x760 --size 1440x900 --out ./scenes-out
scripts/scenes fixture-checklist --theme light --size 1080x760 --scale 2
```

By default this renders `queue`, `reader`, `projects`, and `composer` in both
themes at 1080×760 and 1440×900 points. Files are named
`<scene>-<theme>-<WxH>.png` and `.json` under `./scenes-out`. At the default scale
of 2, divide image pixels by 2 to measure in points. `--theme` sets Rune's
appearance for the render. `--check` runs a second render and reports differences
by SHA-256 in either file type. After a default build, use
`integrations/rune/target/debug/opencode-inbox --list-scenes` for raw Rune names.

To preview a disposable dev instance, use
`scripts/scenes queue reader --snapshot "$(scripts/dev-instance snapshot <task>)"`,
replacing `<task>` with the dev instance's name. This reads its `queue-v2-*.json`
file (the native `SavedQueue` cache, with `at` and `snapshot`). For a reproducible
comparison, copy the file first:

```sh
out=$(mktemp -d "${TMPDIR:-/tmp}/inbox-scenes.XXXXXX")
cp "$(scripts/dev-instance snapshot example)" "$out/queue-v2.json"
scripts/scenes queue reader composer --snapshot "$out/queue-v2.json" --check --out "$out"
```

The renderer reads only the supplied queue file and pins the clock to its `at`
time, controlling relative ages and snooze visibility. The reader prefers the
first visible message with a thread and shows only posts and reply previews
present in the snapshot. The composer focuses the first visible message that
has a reply editor; other queues show the first row or the empty view. Saved
drafts, full service history and the separate Projects catalog are unavailable
in this mode. Snapshot outputs can include private message content in both
formats; keep them local.

## Package

```sh
python3 package.py --agent-home /absolute/path/to/agent-home
```

This creates `build/Unstuck.app`, ad-hoc signs it and verifies its
signature. The bundle launches the release-profile Mach-O directly through
Launch Services. `--skip-build` packages an already-built release binary.
The app uses the C2 tray icon; its idle and waiting templates are bundled for the menu bar.

The generated launcher pins:
- the real absolute Bun executable path, checked against version **1.3.6**;
- the real checkout directory containing `bridge.ts` and its dependencies;
- the Agent Home directory used as the child process's working directory.

Opening a session in an external Rex window is optional and uses `rex` and
`opencode` on the app's helper PATH. The embedded session terminal does not
require Rex.

To use an existing native Projects service, pass `--native-route-file` with a
physical absolute route JSON path (see the [route fields](../native-registry/README.md)).
The bundle then requires this route at startup and refuses to fall back to the
legacy workspace if the route is invalid or missing.

The checkout must remain in place. The bundle does not copy source dependencies
or install Bun. The bundle supplies these values and a predictable helper-tool
PATH through `LSEnvironment`; `Contents/MacOS/launch` sets the same values for
direct shell launches. Closing the live window retains the renderer and queue.
The same native process owns the menu-bar item. Closing the window keeps the
item available; Quit exits the process and removes the item. The optional
login job launches this bundle once, hidden, through Launch Services.

### Measuring time to content on macOS

For a timing run, create a private empty file and pass its absolute path as
`ASYNC_INBOX_PRESENT_TIMINGS` in the app’s Launch Services configuration.
Rune appends a Unix timestamp in nanoseconds when Metal reports presentation
of a frame whose queue contains laid-out message rows. Normal launches do not
attach the probe. It does not record IDs, labels, screenshots or replies.

To split menu input from app work, also pre-create the private sibling file
with extension `.action` (e.g. `inbox.log` → `inbox.action`). It receives a
timestamp as the native menu callback begins, immediately before the Rune
window-open request. Match one input, one callback and one presented frame
per trial. A missing mark is unverified; never substitute window visibility.
To distinguish queued content from a drawable without a presentation time,
pre-create `.drawables` alongside `.action`. Each line contains its sequence
number, callback time, whether the drawn tree contained queue rows (`1`/`0`),
and Metal's display time (`0` means none reported). The primary timing file
still records only positively timed queue frames.

Use a dedicated test desktop for display timing. Compare the start of the open action with the first subsequently presented queue frame. Measure the first reveal, reopen after closing, and launch after Quit separately. Launch Services completion does not prove that the queue appeared.

On a shared Mac, use the covered-window driver instead. It reads a rendered frame without requiring a display presentation timestamp.

Installation is explicit:

```sh
python3 package.py --agent-home /absolute/path/to/agent-home --skip-build --install
```

The default destination is `~/Applications/Unstuck.app`. An existing
destination is refused, not overwritten. The copy is made with `ditto` and its
signature is verified; a plain copy drops the launcher's signature.
Agents do not install: the integrator runs [`scripts/release`](../../scripts/README.md#existing-release-installations).

`--bundle-id`, `--name`, `--output` and repeatable `--env KEY=VALUE` package a
dev instance with its own identity; `scripts/dev-instance` uses them. For live
sidekick review, run `scripts/dev-instance up sidekick-review --seed` from the
review worktree. This builds and signs a separate bundle in
`integrations/rune/build/dev/sidekick-review/` and launches it in place with a
disposable vault, service, and browser directories. Use
`scripts/dev-instance down sidekick-review` to remove it after review.

After installing and checking the
native status item, run `python3 install_login.py` to enable hidden startup at
the next login and retire the identified legacy tray app and its LaunchAgent.

### Upgrade from Async Inbox Native

The release script recognizes the old signed native bundle, replaces it at
`Unstuck.app`, and retargets the existing login job for the standard
`~/Applications` installation. Rollback restores the original bundle path and
login target. The bundle ID, settings keys, and per-instance data paths are unchanged.

For a manual upgrade, quit Async Inbox Native and move
`~/Applications/Async Inbox Native.app` out of Applications before installing
`Unstuck.app`. Keep the old bundle elsewhere for rollback. If login launch was
enabled, run `python3 install_login.py` after installing the renamed app to
point the same job at the new path for the next login. If you did not use
login launch, this step is optional.

### Browser profile

Web tabs use CEF's persistent context within the Inbox instance's
`sidekick-browser-profile` data directory. The profile path follows the
instance, so it survives app replacement and stays separate from the engine
install directory. Inbox refuses `OPENCODE_BROWSER_PROFILE` when it points
at a different directory. Local HTML stays in the isolated
`oc-preview://` context with a grant for a copy of the selected file.

On macOS, the browser header says **Temporary profile** when the current
engine is using a throwaway profile. Site data from that run will not survive
engine shutdown. Inbox checks the PID on its existing engine socket and looks
for that PID's locked throwaway profile. An old sibling directory alone does
not trigger the notice. Inbox also restricts the engine's
`opencode-cookie-key` marker to mode `0600`, without reading its contents or
following symlinks.

The Keychain item used by the engine is **OpenCode Browser Safe Storage**
(account **OpenCode Browser**). For engine updates, compare the designated
requirement from `codesign -d -r- "/path/to/OpenCode Browser Engine.app"`
with the item's access control before testing sign-in persistence. The pinned
engine (`156.0.26-40`) reports:

```text
identifier "co.anomaly.opencode.browser-engine" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ and certificate leaf[subject.OU] = "5NZ4Q7NXJ4"
```

Browser origin rules still apply. In particular, a new Plannotator loopback
port gives it a new localStorage origin; `localhost` and `127.0.0.1` also
remain distinct. Cookies retain their normal host, path and expiry scope.
