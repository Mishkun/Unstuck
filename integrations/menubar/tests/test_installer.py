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
                "/Users/A & B/Applications/Unstuck.app",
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

    def test_existing_login_job_is_retargeted_without_creating_or_loading_a_job(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent) as tmp:
            home = Path(tmp)
            path = installer.login_plist(home)
            old_name = installer.PREVIOUS_APP_NAME
            with patch.object(installer.subprocess, "run") as run:
                installer.retarget_login(home, old_name, installer.APP_NAME)
                self.assertFalse(path.exists())
                path.parent.mkdir(parents=True)
                old = installer.agent_plist(home, old_name)
                old["StandardErrorPath"] = str(home / "test.log")
                path.write_bytes(plistlib.dumps(old))
                installer.retarget_login(home, old_name, installer.APP_NAME, check_only=True)
                self.assertEqual(plistlib.loads(path.read_bytes()), old)
                installer.retarget_login(home, old_name, installer.APP_NAME)
                updated = plistlib.loads(path.read_bytes())
                self.assertEqual(updated["Label"], "dev.opencode.async-inbox.login")
                self.assertEqual(updated["ProgramArguments"][3], str(home / "Applications/Unstuck.app"))
                self.assertEqual(updated["StandardErrorPath"], old["StandardErrorPath"])
                installer.retarget_login(home, old_name, installer.APP_NAME)
                self.assertEqual(plistlib.loads(path.read_bytes()), updated)
                installer.retarget_login(home, installer.APP_NAME, old_name)
                self.assertEqual(plistlib.loads(path.read_bytes()), old)
                run.assert_not_called()
            old["ProgramArguments"][3] = "/Applications/Unrelated.app"
            path.write_bytes(plistlib.dumps(old))
            with self.assertRaises(ValueError):
                installer.retarget_login(home, old_name, installer.APP_NAME)
            self.assertEqual(plistlib.loads(path.read_bytes()), old)

    def test_migration_retires_only_old_app_after_native_verification(self):
        with tempfile.TemporaryDirectory(dir=Path(__file__).resolve().parent) as tmp:
            home = Path(tmp)
            apps = home / "Applications"
            agents = home / "Library/LaunchAgents"
            agents.mkdir(parents=True)
            native = apps / "Unstuck.app"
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
