#!/usr/bin/env python3
"""Build a native bundle. Installation is a separate, explicit --install operation."""

import argparse
import mmap
import os
from pathlib import Path
import plistlib
import re
import shlex
import shutil
import subprocess

HERE = Path(__file__).resolve().parent
CHECKOUT = HERE.parent.parent
BUN_VERSION = "1.3.6"
TOOLCHAIN = "1.99.1"
DISPLAY_NAME = "Unstuck"
PREVIOUS_APP_NAME = "Async Inbox Native.app"
BUNDLE_ID = "dev.opencode.async-inbox.native"
APP_NAME = DISPLAY_NAME + ".app"
BACKGROUND_LAUNCH = "ASYNC_INBOX_BACKGROUND_LAUNCH"
BACKGROUND_LAUNCH_CAPABILITY = b"ASYNC_INBOX_MACOS_BACKGROUND_STARTUP_CAPABILITY_V1"
BACKGROUND_LAUNCH_VERSION_KEY = "AsyncInboxBackgroundLaunchVersion"
NATIVE_ROUTE_FILE = "ASYNC_INBOX_NATIVE_ROUTE_FILE"
NATIVE_ROUTE_CAPABILITY = b"ASYNC_INBOX_NATIVE_ROUTE_STARTUP_CAPABILITY_V1"
NATIVE_ROUTE_REQUIRED = "native-route-required-v1"


def supports_capability(binary, capability):
    with binary.open("rb") as file:
        if os.fstat(file.fileno()).st_size == 0:
            return False
        with mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as contents:
            return contents.find(capability) != -1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--agent-home", type=Path, required=True)
    parser.add_argument("--bun", type=Path, default=shutil.which("bun"))
    parser.add_argument("--local-host-label", choices=("Work", "Home"), help="Display name for this Mac's local sessions")
    parser.add_argument("--install", action="store_true")
    parser.add_argument(
        "--destination", type=Path, default=Path.home() / "Applications"
    )
    parser.add_argument("--skip-build", action="store_true")
    # Dev instances (scripts/dev-instance): own identity, output and environment.
    parser.add_argument("--bundle-id", default=BUNDLE_ID)
    parser.add_argument("--name", default=DISPLAY_NAME)
    parser.add_argument("--output", type=Path, default=None)
    parser.add_argument(
        "--checkout",
        type=Path,
        default=CHECKOUT,
        help="build and pin this checkout instead of the one containing package.py",
    )
    parser.add_argument(
        "--env",
        action="append",
        default=[],
        metavar="KEY=VALUE",
        help="extra launch environment (repeatable)",
    )
    parser.add_argument(
        "--native-route-file",
        help="physical absolute path to the optional native Projects route JSON",
    )
    args = parser.parse_args()
    checkout = args.checkout.expanduser().resolve(strict=True)
    rune = checkout / "integrations/rune"
    if args.output is None:
        args.output = rune / "build"
    if args.bundle_id != BUNDLE_ID and (
        len(args.bundle_id) > 128
        or not re.fullmatch(
            re.escape(BUNDLE_ID) + r"(?:\.[A-Za-z0-9-]+)+", args.bundle_id
        )
    ):
        parser.error(
            f"--bundle-id must be {BUNDLE_ID} or append valid bundle ID components"
        )
    if args.install:
        applications = args.destination.expanduser().resolve()
        destination = applications / (args.name + ".app")
        previous = applications / PREVIOUS_APP_NAME
        if args.bundle_id == BUNDLE_ID and os.path.lexists(previous):
            parser.error(
                f"Previous installation found: {previous}; use scripts/release or follow "
                "the manual upgrade in integrations/rune/RUNTIME.md"
            )
        if os.path.lexists(destination):
            parser.error(
                f"Destination already exists: {destination}; move it explicitly before installing"
            )
    extra = {}
    for item in args.env:
        key, sep, value = item.partition("=")
        if not sep or not key.replace("_", "").isalnum() or not key.isupper():
            parser.error(f"--env expects KEY=VALUE, got {item!r}")
        extra[key] = value
    if args.native_route_file is not None:
        if NATIVE_ROUTE_FILE in extra:
            parser.error("Use --native-route-file without a duplicate --env value")
        route_file = args.native_route_file
        if (
            not route_file.startswith("/")
            or any(part in ("", ".", "..") for part in route_file.split("/")[1:])
            or any(c in route_file for c in ("\r", "\n", "\0"))
            or Path(route_file).resolve() != Path(route_file)
        ):
            parser.error("Expected a physical absolute --native-route-file path")
        extra[NATIVE_ROUTE_FILE] = route_file
    if args.local_host_label:
        extra["UNSTUCK_LOCAL_HOST_LABEL"] = args.local_host_label
    isolated = args.bundle_id != BUNDLE_ID
    if isolated:
        extra["ASYNC_INBOX_INSTANCE_ID"] = args.bundle_id
        extra.setdefault(BACKGROUND_LAUNCH, "hidden")
    if isolated or args.name != DISPLAY_NAME:
        extra["ASYNC_INBOX_APP_NAME"] = args.name
    home = args.agent_home.expanduser().resolve(strict=True)
    if args.native_route_file is None:
        extra = {"INBOX_PROJECT_ROOT": str(home), **extra}
    bun = args.bun.expanduser().resolve(strict=True) if args.bun else None
    if not home.is_dir():
        parser.error("--agent-home must be a directory")
    if bun is None:
        parser.error("Bun is missing; pass --bun with an absolute executable")
    version = subprocess.check_output([str(bun), "--version"], text=True).strip()
    if version != BUN_VERSION:
        parser.error(f"Bun {BUN_VERSION} required, found {version}")
    # Resolve version-manager shims before pinning Bun for Finder launches.
    bun_binary = subprocess.check_output(
        [str(bun), "--print", "process.execPath"], text=True
    ).strip()
    bun = Path(bun_binary).resolve(strict=True)
    if not args.skip_build:
        subprocess.run(
            ["rustup", "run", TOOLCHAIN, "cargo", "build", "--release", "--locked"],
            cwd=rune,
            check=True,
        )
    # Cargo runs from the Rune crate; relative target paths are relative to it.
    target = rune / (os.environ.get("CARGO_TARGET_DIR") or "target")
    binary = target / "release/opencode-inbox"
    if not binary.is_file():
        parser.error(f"Build output missing: {binary}")
    if isolated and not supports_capability(binary, BACKGROUND_LAUNCH_CAPABILITY):
        # A stale --skip-build binary would run Rune's foreground startup
        # despite open -g and the dev bundle's Launch Services settings.
        parser.error(
            "Build output lacks background startup support; rebuild before staging this bundle"
        )
    if args.native_route_file is not None and not supports_capability(
        binary, NATIVE_ROUTE_CAPABILITY
    ):
        parser.error("Build output lacks native route startup support")
    app = args.output.expanduser().resolve() / (args.name + ".app")
    macos = app / "Contents/MacOS"
    resources = app / "Contents/Resources"
    macos.mkdir(parents=True, exist_ok=True)
    resources.mkdir(parents=True, exist_ok=True)
    executable = macos / "opencode-inbox"
    shutil.copy2(binary, executable)
    # Verify the packaged bytes too, in case another build replaced the source.
    supports_background = supports_capability(executable, BACKGROUND_LAUNCH_CAPABILITY)
    if isolated and not supports_background:
        parser.error("Copied binary lacks background startup capability v1")
    if args.native_route_file is not None:
        if not supports_capability(executable, NATIVE_ROUTE_CAPABILITY):
            parser.error("Copied binary lacks native route startup capability v1")
        # A direct invocation without Launch Services' environment must fail closed too.
        (resources / NATIVE_ROUTE_REQUIRED).touch()
    else:
        (resources / NATIVE_ROUTE_REQUIRED).unlink(missing_ok=True)
    # Pin executable and checkout locations, independent of Finder's PATH and cwd.
    launcher = macos / "launch"
    # Rex's normal macOS install lives inside its per-user app bundle, outside
    # Finder's PATH. Preserve Versions/Current so updates continue to work.
    helper_dirs = [
        str(Path(path).parent)
        for name in ("rex", "opencode")
        if (path := shutil.which(name))
    ]
    rex_macos = (
        Path.home()
        / "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS"
    )
    if (rex_macos / "rex").is_file():
        helper_dirs.append(str(rex_macos))
    helper_dirs.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            str(Path.home() / ".local/bin"),
            str(Path.home() / ".bun/bin"),
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ]
    )
    helper_path = ":".join(dict.fromkeys(helper_dirs))
    launcher.write_text(
        "#!/bin/sh\nset -eu\n"
        f"export ASYNC_INBOX_BUN={shlex.quote(str(bun))}\n"
        f"export ASYNC_INBOX_CHECKOUT={shlex.quote(str(checkout))}\n"
        + "".join(f"export {k}={shlex.quote(v)}\n" for k, v in extra.items())
        +
        # Service/helper commands need the same local tools when launched from Finder.
        f"export PATH={shlex.quote(helper_path)}\n"
        'exec "$(dirname "$0")/opencode-inbox" "$@"\n'
    )
    launcher.chmod(0o755)
    info = {
        "CFBundleName": args.name,
        "CFBundleDisplayName": args.name,
        "CFBundleIdentifier": args.bundle_id,
        "CFBundleExecutable": "opencode-inbox",
        "LSEnvironment": {
            "ASYNC_INBOX_BUN": str(bun),
            "ASYNC_INBOX_CHECKOUT": str(checkout),
            "PATH": helper_path,
            **extra,
        },
        "CFBundlePackageType": "APPL",
        "CFBundleIconFile": "AppIcon.icns",
        "CFBundleShortVersionString": "0.1.0",
        "CFBundleVersion": "1",
        "AsyncInboxOwnsStatusItem": True,
        "NSHighResolutionCapable": True,
        "LSMinimumSystemVersion": "14.0",
    }
    if isolated:
        # Launch Services should treat dev copies as UI agents before Rust runs.
        info["LSUIElement"] = True
    if supports_background:
        info[BACKGROUND_LAUNCH_VERSION_KEY] = 1
    shutil.copy2(
        checkout / "integrations/menubar/inbox-tray.svg",
        resources / "inbox-tray.svg",
    )
    shutil.copy2(
        checkout / "integrations/menubar/inbox-tray-waiting.svg",
        resources / "inbox-tray-waiting.svg",
    )
    shutil.copy2(rune / "assets/OFL.txt", resources / "Bitcount-Grid-Single-OFL.txt")
    shutil.copy2(rune / "assets/AppIcon.icns", resources / "AppIcon.icns")
    # A reused build output may still contain resources no longer shipped.
    for name in (
        "claude-slot-tray.svg",
        "claude-slot-tray-waiting.svg",
    ):
        (resources / name).unlink(missing_ok=True)
    with (app / "Contents/Info.plist").open("wb") as file:
        plistlib.dump(info, file)
    subprocess.run(
        ["codesign", "--force", "--deep", "--sign", "-", str(app)], check=True
    )
    subprocess.run(["codesign", "--verify", "--deep", "--strict", str(app)], check=True)
    if args.install:
        # Recheck after the build so a concurrently installed bundle is never merged.
        if os.path.lexists(destination) or (args.bundle_id == BUNDLE_ID and os.path.lexists(previous)):
            parser.error("Installation paths changed during the build; select a fresh destination")
        destination.parent.mkdir(parents=True, exist_ok=True)
        install(app, destination)
        print(destination)
    else:
        print(app)


def install(app, destination):
    """Copy a signed bundle and prove the copy is still signed.

    shutil.copytree drops the extended attributes that carry the launcher
    script's signature; ditto keeps them.
    """
    subprocess.run(["ditto", str(app), str(destination)], check=True)
    subprocess.run(
        ["codesign", "--verify", "--deep", "--strict", str(destination)], check=True
    )


if __name__ == "__main__":
    main()
