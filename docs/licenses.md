# Licenses and redistribution

[LICENSE](../LICENSE) covers original Agent Home code under MIT.
[NOTICE](../NOTICE) identifies upstream material and where to find its terms.
Copyright and trademark rights in third-party material stay with their owners.

## Source checkout

| Component | What this repository contains | License and provenance |
| --- | --- | --- |
| OpenCode goal fork | Derived code and prompts in `integrations/goal-fork/` | OpenCode v2.4.6, commit [`9f37636`][goal]. The [upstream MIT license and copyright](../integrations/goal-fork/LICENSE) are included verbatim. See the [fork README](../integrations/goal-fork/README.md) for what changed. |
| JavaScript packages | Manifests and lockfiles; package sources and native packages are pulled during dependency installation | Published metadata for the declared versions lists MIT for the OpenCode packages, beautiful-mermaid, Effect, Zod and the Bun type definitions; TypeScript is Apache-2.0. Transitive packages retain their own terms. |
| App and menu bar artwork | C2 artwork in `integrations/rune/assets/` and its menu bar templates in `integrations/menubar/` | The Unstuck tray uses the OpenCode icon palette. See [LICENSE](../LICENSE) for the repository artwork. |
| Optional integrations | Code that calls installed software, such as Rex, and the optional Projects client | This repository does not redistribute Rex, Apple frameworks or the native Projects writer. The optional writer's dependency terms are separate; see DoltLite below. |

## Building the native app

The native build resolves dependencies from [Cargo.toml](../integrations/rune/Cargo.toml)
and [Cargo.lock](../integrations/rune/Cargo.lock).

- **Rune** at [`ec8729e`][rune] uses [MIT][rune-license] for its own code.
  Follow its [third-party notices][rune-notices] and each vendored package's grant.
  The manifest also replaces nine registry crates with Rune's forks, including
  Naga, wgpu-hal, winit, sctk-adwaita, Parley and four AccessKit crates. The
  license files and metadata in those pinned vendor directories apply to the
  replacements.
- **OpenCode (Rune)** at [`440003f`][opencode-rune] uses [MIT][opencode-rune-license]
  for its own code. It supplies the browser pane and terminal surface. Its
  [third-party notices][opencode-rune-notices] cover additional components,
  including MPL-2.0 Rust crates. Check the actual target and feature graph
  before using that inventory for redistribution.
- **Ghostty VT** is built or obtained from the upstream build cache and
  statically linked. The default pin is Ghostty v1.4.0, commit
  [`83fb95624b`][ghostty], with an [MIT license][ghostty-license].
  The upstream terminal build can fetch Ghostty source and a Zig toolchain
  on a cold build. A local library override can change what is linked.
- **Fonts and icons.** macOS system fonts and configured local fonts are
  accessed on the host. Rune also enables embedded native Inter fallback
  fonts (SIL OFL 1.1; [font license][inter]). Rune's upstream asset tree
  includes IBM Plex Mono under [OFL 1.1][plex] and feature-dependent assets
  such as KaTeX fonts. The upstream OpenCode (Rune) desktop app has its own
  Inter, OpenMono, CommitMono and Nerd Fonts icon assets; its notices list
  OFL 1.1 and separate icon grants, including CC BY 4.0 and Apache-2.0.
  Availability in a dependency checkout does not establish inclusion in
  the Agent Home binary. Keep the specific license, attribution and font
  naming terms for any assets actually included.

The app packager copies the executable and the original tray SVGs; it does
not assemble a complete third-party notice set. Before distributing an app
bundle, inventory the actual linked libraries and embedded assets, include
the applicable license texts and notices, and provide access to any
MPL-covered source as required. A lockfile alone does not capture native
archives, embedded assets or the license obligations of the resulting bundle.

## Separately distributed downloads

**Browser engine.** The Rust browser pane builds into the host. The engine is
downloaded separately from Anomaly's [stable release index 27][browser]
(engine `156.0.26-40`), not copied into the Agent Home app by its packager.
The index lists SHA-256 digests and separate wrapper and CEF payload targets.
The upstream notices identify CEF as BSD-3-Clause; Chromium and its components
carry their own terms. The publication relies on the upstream download.
The macOS arm64 wrapper archive matched its published digest; its file
list contained no named license or credits file. The complete notice set and
redistribution rights for the engine payloads were not verified here. Before mirroring or bundling them, verify
the actual payloads and preserve their license and credits materials.

**DoltLite.** The standalone Inbox does not require the native Projects
writer or DoltLite. If distributing a writer that uses
[`@dolthub/doltlite`][dolt-node], audit the exact npm tarball, native addon,
CLI and any build-time downloads. The inspected public npm release
`0.51.19` declares Apache-2.0 and contains platform-specific prebuilt
binaries, but did not ship a standalone license or notice file. The
[matching upstream engine license][dolt-license] distinguishes Apache-2.0
DoltLite extensions, public-domain SQLite and vendored components including
BLAKE3, Mbed TLS and Ed25519, depending on the build. The npm metadata does
not establish which components and notices apply to each binary. Preserve
the matching upstream licenses and attributions before redistributing any
of those artifacts.

[goal]: https://github.com/anomalyco/opencode/tree/9f37636147b5426080bb14cac524cca7ca71f116
[rune]: https://github.com/anomalyco/rune/tree/ec8729ef2605a4ad771a85b986cc357e63b79d62
[rune-license]: https://github.com/anomalyco/rune/blob/ec8729ef2605a4ad771a85b986cc357e63b79d62/LICENSE
[rune-notices]: https://github.com/anomalyco/rune/blob/ec8729ef2605a4ad771a85b986cc357e63b79d62/THIRD_PARTY_NOTICES.md
[opencode-rune]: https://github.com/anomalyco/opencode-rune/tree/440003f2e584c0ec102660383bc36085def5411e
[opencode-rune-license]: https://github.com/anomalyco/opencode-rune/blob/440003f2e584c0ec102660383bc36085def5411e/LICENSE
[opencode-rune-notices]: https://github.com/anomalyco/opencode-rune/blob/440003f2e584c0ec102660383bc36085def5411e/THIRD_PARTY_NOTICES.md
[ghostty]: https://github.com/ghostty-org/ghostty/tree/83fb95624b0439ee660c2679b43b38c8b63769cd
[ghostty-license]: https://github.com/ghostty-org/ghostty/blob/83fb95624b0439ee660c2679b43b38c8b63769cd/LICENSE
[inter]: https://github.com/anomalyco/rune/blob/ec8729ef2605a4ad771a85b986cc357e63b79d62/crates/rune/assets/Inter-LICENSE.txt
[plex]: https://github.com/anomalyco/rune/blob/ec8729ef2605a4ad771a85b986cc357e63b79d62/crates/rune/assets/IBMPlexMono-LICENSE.txt
[browser]: https://anoma.ly/release/opencode-rune/history/browser-engine/stable/27.json
[dolt-node]: https://www.npmjs.com/package/@dolthub/doltlite/v/0.51.19
[dolt-license]: https://github.com/dolthub/doltlite/blob/v0.51.19/LICENSE.md
