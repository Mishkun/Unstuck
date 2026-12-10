# Publishing Unstuck

The public source tree is prepared separately from the development repository.
Keep this repository free of development history, deployment configuration,
runtime data and build products.

Before publishing, verify the author name and email on the initial commit,
the destination, and the staged file list. The expected media are four Mac screenshots for the README,
the C2 app icon (SVG and ICNS) and two menu-bar templates.
See [third-party obligations](licenses.md) before distributing anything other
than source.

Keep deployment settings private: release checkout, app destination, workspace,
release-record directory, executable paths, native route file and optional
SSH peer configuration belong in the operator's release profile. Runtime
source routes, service descriptors, SSH identity files, Keychain entries,
snapshot or synchronization settings and live app data stay outside the
public checkout. See the [release profile format](../scripts/README.md).
