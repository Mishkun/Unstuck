"""python3 integrations/rune/tests/test_package.py — install keeps the bundle signature."""

import importlib.util
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("package", HERE / "package.py")
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


def verify(app):
    return subprocess.run(
        ["codesign", "--verify", "--deep", "--strict", str(app)],
        capture_output=True,
        text=True,
    )


class InstallKeepsSignature(unittest.TestCase):
    def setUp(self):
        self.root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.root)
        app = self.root / "build/Probe.app"
        macos = app / "Contents/MacOS"
        macos.mkdir(parents=True)
        shutil.copyfile("/usr/bin/true", macos / "probe")
        (macos / "probe").chmod(0o755)
        # The real bundle has a shell launcher next to the binary; its signature
        # lives in extended attributes, which is what copytree used to drop.
        (macos / "launch").write_text("#!/bin/sh\nexec true\n")
        (macos / "launch").chmod(0o755)
        with (app / "Contents/Info.plist").open("wb") as file:
            plistlib.dump(
                {
                    "CFBundleIdentifier": "dev.opencode.async-inbox.native.test",
                    "CFBundleExecutable": "probe",
                    "CFBundlePackageType": "APPL",
                },
                file,
            )
        subprocess.run(
            ["codesign", "--force", "--deep", "--sign", "-", str(app)],
            check=True,
            capture_output=True,
        )
        self.assertEqual(verify(app).returncode, 0)
        self.app = app

    def test_copytree_loses_the_launcher_signature(self):
        copy = self.root / "copytree/Probe.app"
        shutil.copytree(self.app, copy)
        self.assertNotEqual(verify(copy).returncode, 0)

    def test_install_copy_verifies(self):
        destination = self.root / "Applications/Probe.app"
        destination.parent.mkdir()
        package.install(self.app, destination)
        self.assertEqual(verify(destination).returncode, 0)


class PackageRoutes(unittest.TestCase):
    def test_fresh_install_refuses_the_previous_bundle_before_building(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            apps = root / "Applications"
            previous = apps / "Async Inbox Native.app"
            previous.mkdir(parents=True)
            args = ["package.py", "--agent-home", str(root), "--install", "--destination", str(apps)]
            with (
                patch.object(sys, "argv", args),
                patch.object(package.subprocess, "run") as run,
                patch.object(package.subprocess, "check_output") as output,
                self.assertRaises(SystemExit),
            ):
                package.main()
            run.assert_not_called()
            output.assert_not_called()
            self.assertEqual(list(apps.iterdir()), [previous])

    def test_native_route_is_opt_in_and_does_not_leak_into_a_reused_output(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            checkout, files, stage = (
                root / name for name in ("source", "files", "stage")
            )
            binary = checkout / "integrations/rune/target/release/opencode-inbox"
            binary.parent.mkdir(parents=True)
            capabilities = (
                package.BACKGROUND_LAUNCH_CAPABILITY + package.NATIVE_ROUTE_CAPABILITY
            )
            binary.write_bytes(capabilities)
            files.mkdir()
            media = checkout / "integrations/menubar"
            media.mkdir()
            license = checkout / "integrations/rune/assets/OFL.txt"
            license.parent.mkdir(exist_ok=True)
            license.write_text("Font license")
            icon = checkout / "integrations/rune/assets/AppIcon.icns"
            icon.parent.mkdir(exist_ok=True)
            icon.write_bytes(b"fixture icon")
            for name in ("inbox-tray.svg", "inbox-tray-waiting.svg"):
                (media / name).write_text("<svg/>")
            route_file = root / "workspace configuration/route.json"
            args = [
                "package.py",
                "--checkout",
                str(checkout),
                "--output",
                str(stage),
                "--agent-home",
                str(files),
                "--bun",
                "/usr/bin/true",
            ]
            route_args = ["--native-route-file", str(route_file)]

            def bun_output(command, **_kwargs):
                if command[-1] == "--version":
                    return package.BUN_VERSION
                if command[-1] == "process.execPath":
                    return "/usr/bin/false"
                raise AssertionError(command)

            with (
                patch.object(sys, "argv", [*args, *route_args]),
                patch.object(package.subprocess, "check_output", bun_output),
                patch.object(package.subprocess, "run") as executed,
                patch.dict(package.os.environ, {"PATH": "/usr/bin"}, clear=True),
            ):
                for rejected in (
                    [
                        *args,
                        *route_args,
                        "--env",
                        f"{package.NATIVE_ROUTE_FILE}=duplicate",
                    ],
                    [*args, "--native-route-file", "relative.json"],
                ):
                    with (
                        patch.object(sys, "argv", rejected),
                        self.assertRaises(SystemExit),
                    ):
                        package.main()
                executed.assert_not_called()
                binary.write_bytes(package.BACKGROUND_LAUNCH_CAPABILITY)
                with self.assertRaises(SystemExit):
                    package.main()
                self.assertFalse(stage.exists())
                binary.write_bytes(capabilities)
                executed.reset_mock()
                package.main()
                self.assertEqual(
                    executed.call_args_list[0].args[0][-2:], ["--release", "--locked"]
                )
            app = stage / package.APP_NAME
            self.assertEqual((app / "Contents/Resources/Bitcount-Grid-Single-OFL.txt").read_text(), "Font license")
            info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
            self.assertEqual(app.name, "Unstuck.app")
            self.assertEqual(info["CFBundleName"], "Unstuck")
            self.assertEqual(info["CFBundleDisplayName"], "Unstuck")
            self.assertEqual(info["CFBundleIdentifier"], "dev.opencode.async-inbox.native")
            self.assertEqual(info["CFBundleExecutable"], "opencode-inbox")
            self.assertEqual(
                info["LSEnvironment"]["ASYNC_INBOX_CHECKOUT"], str(checkout)
            )
            self.assertEqual(info["LSEnvironment"]["ASYNC_INBOX_BUN"], "/usr/bin/false")
            launcher = (app / "Contents/MacOS/launch").read_text()
            self.assertEqual(
                set(info["LSEnvironment"]),
                {
                    "ASYNC_INBOX_BUN",
                    "ASYNC_INBOX_CHECKOUT",
                    "PATH",
                    package.NATIVE_ROUTE_FILE,
                },
            )
            self.assertEqual(
                info["LSEnvironment"][package.NATIVE_ROUTE_FILE], str(route_file)
            )
            self.assertIn(
                f"export {package.NATIVE_ROUTE_FILE}='{route_file}'\n", launcher
            )
            for key in (
                "INBOX_PROJECT_ROOT",
                "AH_PILOT_FILES",
                "AH_PILOT_SERVICE",
                "ASYNC_INBOX_SERVICE_FILE",
                "ASYNC_INBOX_SOURCES_FILE",
            ):
                self.assertNotIn(key, launcher)
            self.assertNotIn(str(files), launcher)
            self.assertFalse(route_file.parent.exists())
            self.assertTrue(
                (app / "Contents/Resources" / package.NATIVE_ROUTE_REQUIRED).is_file()
            )

            resources = app / "Contents/Resources"
            old_icon = resources / "AppIcon.icns"
            old_tray = resources / "claude-slot-tray.svg"
            for old_resource in (old_icon, old_tray):
                old_resource.write_bytes(b"old resource")
            with (
                patch.object(sys, "argv", [*args, "--skip-build"]),
                patch.object(package.subprocess, "check_output", bun_output),
                patch.object(package.subprocess, "run"),
                patch.dict(package.os.environ, {"PATH": "/usr/bin"}, clear=True),
            ):
                package.main()
            info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
            self.assertNotIn(package.NATIVE_ROUTE_FILE, info["LSEnvironment"])
            self.assertEqual(info["CFBundleIconFile"], old_icon.name)
            self.assertEqual(old_icon.read_bytes(), icon.read_bytes())
            self.assertFalse(old_tray.exists())
            self.assertTrue((resources / "inbox-tray.svg").is_file())
            self.assertTrue((resources / "inbox-tray-waiting.svg").is_file())
            self.assertEqual(info["LSEnvironment"]["INBOX_PROJECT_ROOT"], str(files))
            self.assertFalse(
                (app / "Contents/Resources" / package.NATIVE_ROUTE_REQUIRED).exists()
            )


if __name__ == "__main__":
    unittest.main()
