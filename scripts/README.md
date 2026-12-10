# Setup and releases

## First run

Install Python 3.10+, [OpenCode V2](https://opencode.ai/docs/) (the plugin
dependencies are pinned to 2.4.3), and [Bun](https://bun.sh/) **1.3.6**.
Use a checkout you can keep in place. Provide an existing workspace directory:
Inbox works without project attribution; to use the Projects tab, configure
a supported [project backend](../integrations/native-registry/README.md).

To build the Mac app you also need macOS 14+, the Xcode command-line tools
(including the macOS SDK, Git and codesign), and Rust 1.99.1.
Cargo and Bun may need network access for the first build. The optional
browser engine downloads separately at runtime.

1. From the checkout, choose a fresh staging directory and build the app.
   Substitute your existing workspace path. If Bun is outside PATH, add `--bun /path/to/bun`.

   ```sh
   rustup toolchain install 1.99.1
   stage=$(mktemp -d)
   scripts/setup --agent-home "$HOME/Agent Home" --app-output "$stage"
   codesign --verify --deep --strict "$stage/Unstuck.app"
   ```

2. Merge the printed `plugins` entry into your existing OpenCode server config
   (`opencode.json` or `opencode.jsonc` under
   `${XDG_CONFIG_HOME:-$HOME/.config}/opencode/` for all sessions). Preserve
   existing config and plugin entries. OpenCode watches its config. From an
   OpenCode session rooted in the workspace, run `opencode api get /api/plugin`
   and check that `opencode-async-inbox` is active with this checkout's path.
3. Open the staged app: `open "$stage/Unstuck.app"`. You can move
   the bundle into Applications yourself. Keep the checkout and configured
   tools in place: this locally built, ad-hoc-signed bundle uses their paths.

For the server plugin alone, omit `--app-output` in step 1 and skip the
codesign and launch commands. See the [native runtime
guide](../integrations/rune/RUNTIME.md) for headless scenes and desktop checks.

## Existing release installations

`scripts/release` is for maintainers who already have a signed app and a
separate release checkout. Keep your JSON profile outside the repository at
`${XDG_CONFIG_HOME:-$HOME/.config}/async-inbox/release.json`. Set
`ASYNC_INBOX_RELEASE_CONFIG` to override that path. Example with optional SSH
deployment:

```json
{
  "release_checkout": "/absolute/path/to/release-checkout",
  "app_dest": "/absolute/path/to/Applications",
  "agent_home": "/absolute/path/to/agent-home",
  "state_dir": "/absolute/path/to/release-records",
  "bun": "/absolute/path/to/bun",
  "opencode": "/absolute/path/to/opencode",
  "remote": {
    "host": "example-host",
    "checkout": "projects/async-inbox-release",
    "bun": ".local/bin/bun",
    "opencode": "/absolute/path/to/opencode"
  }
}
```

Keep the same release profile when upgrading from `Async Inbox Native.app`.
The release replaces that signed bundle with `Unstuck.app` and keeps the
signed backup under its original name. For a standard `~/Applications`
installation it also retargets the existing login job for the next login.
Rollback restores both paths. If both app names already exist in the
destination, resolve the duplicate before releasing. For an unmanaged
installation, see [manual upgrade](../integrations/rune/RUNTIME.md#upgrade-from-async-inbox-native).

For a local-only release, omit `remote` or pass
`--remote-host none`. The remote checkout and a relative remote Bun path are
relative to the SSH user's home. If your installed app uses a native route,
include its absolute JSON path as the optional `native_route_file` field.
Use the same profile when rolling back.

- **Validate only:** `scripts/release --check-config` validates the profile and
  checks local paths and the checkout root. It does not contact the remote,
  run a build, reload OpenCode, or write a release record.
- **Rehearse:** `scripts/release --dry-run --release-checkout COPY --app-dest COPY_APPS --state-dir COPY_STATE BRANCH`
  merges, builds and writes to the specified disposable copies, requires an old
  signed bundle in `COPY_APPS`, and skips SSH, reload, and launch. This is a
  write operation on disposable copies.
- **Release:** `scripts/release BRANCH [BRANCH ...]` runs the existing deployment
  sequence against the profile's destinations. Keep the emitted record path
  for `scripts/release rollback RECORD`.

For an optional remote development instance, set
`ASYNC_INBOX_DEV_REMOTE_HOST` before using `scripts/dev-instance up --remote`.
That development helper expects Homebrew OpenCode and the pinned asdf Bun on
the remote; it is separate from the release profile.
