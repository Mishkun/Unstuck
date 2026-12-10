import importlib.util
from pathlib import Path
import plistlib
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "installer", Path(__file__).resolve().parents[2] / "rune/install_login.py"
)
installer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(installer)


class InstallerTests(unittest.TestCase):
    def test_plist_is_user_scoped_and_quoted_by_structure(self):
        home = Path("/Users/A & B")
        value = plistlib.loads(plistlib.dumps(installer.agent_plist(home)))
        self.assertEqual(
            value["ProgramArguments"],
            [
                "/usr/bin/open",
                "-gj",
                "-a",
                "/Users/A & B/Applications/Async Inbox Native.app",
                "--env",
                "RUNE_OPEN_INACTIVE=1",
            ],
        )
        self.assertNotIn("KeepAlive", value)
        self.assertTrue(value["RunAtLoad"])

    def test_atomic_idempotent_write_and_symlink_refusal(self):
        # Unit helpers only: never calls install(), build(), launchctl, or user-home writes.
        with tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent) as tmp:
            root = Path(tmp)
            dest = root / "agent.plist"
            data = plistlib.dumps(installer.agent_plist(root))
            self.assertTrue(installer.write_agent(dest, data))
            before = dest.stat().st_mtime_ns
            self.assertFalse(installer.write_agent(dest, data))
            self.assertEqual(dest.stat().st_mtime_ns, before)
            self.assertEqual(dest.stat().st_mode & 0o777, 0o600)
            link = root / "link"
            link.symlink_to(dest)
            with self.assertRaises(ValueError):
                installer.write_agent(link, b"bad")
            directory = root / "directory"
            directory.symlink_to(root, target_is_directory=True)
            with self.assertRaises(ValueError):
                installer.owned_path(directory / "child")
            self.assertEqual(dest.read_bytes(), data)

    def test_unrelated_agent_is_not_replaced(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent) as tmp:
            p = Path(tmp) / "job.plist"
            original = plistlib.dumps({"Label": "another.app"})
            p.write_bytes(original)
            with self.assertRaises(ValueError):
                installer.write_agent(
                    p, plistlib.dumps(installer.agent_plist(Path(tmp)))
                )
            self.assertEqual(p.read_bytes(), original)

    def test_migration_retires_only_old_app_after_native_verification(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent) as tmp:
            home = Path(tmp)
            apps = home / "Applications"
            agents = home / "Library/LaunchAgents"
            agents.mkdir(parents=True)
            native = apps / "Async Inbox Native.app"
            old = apps / "Async Inbox.app"
            for bundle, identifier, integrated in [
                (native, "dev.opencode.async-inbox.native", False),
                (old, installer.LEGACY, False),
            ]:
                contents = bundle / "Contents"
                contents.mkdir(parents=True)
                (contents / "Info.plist").write_bytes(
                    plistlib.dumps(
                        {
                            "CFBundleIdentifier": identifier,
                            "AsyncInboxOwnsStatusItem": integrated,
                        }
                    )
                )
            legacy_agent = agents / f"{installer.LEGACY}.plist"
            legacy_agent.write_bytes(
                plistlib.dumps(
                    {
                        "Label": installer.LEGACY,
                        "ProgramArguments": [str(old / "Contents/MacOS/AsyncInbox")],
                    }
                )
            )
            with (
                patch.object(Path, "home", return_value=home),
                patch.object(installer.subprocess, "run") as run,
            ):
                run.return_value.returncode = 0
                with self.assertRaises(ValueError):
                    installer.install()
                run.assert_not_called()
                self.assertTrue(old.exists() and legacy_agent.exists())
                info_file = native / "Contents/Info.plist"
                info = plistlib.loads(info_file.read_bytes())
                info["AsyncInboxOwnsStatusItem"] = True
                info_file.write_bytes(plistlib.dumps(info))
                installer.install()
                installer.install()
                self.assertTrue(native.exists())
                self.assertFalse(old.exists() or legacy_agent.exists())
                self.assertEqual(
                    len(list((home / ".Trash").glob("*/Async Inbox.app"))), 1
                )
                self.assertEqual(
                    len([c for c in run.call_args_list if "bootout" in c.args[0]]), 1
                )


if __name__ == "__main__":
    unittest.main()
