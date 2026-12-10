"""Exercise releases with disposable signed bundles; all desktop calls are mocked."""

from contextlib import contextmanager
import importlib.util
from importlib.machinery import SourceFileLoader
import json
import os
from pathlib import Path
import plistlib
import shlex
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[2]
APP = "Unstuck.app"
PREVIOUS_APP = "Async Inbox Native.app"
BINARY = Path("Contents/MacOS/opencode-inbox")
BUNDLE_ID = "dev.opencode.async-inbox.native"
CAPABILITY = "AsyncInboxBackgroundLaunchVersion"


def sign(app):
    subprocess.run(
        ["/usr/bin/codesign", "--force", "--deep", "--sign", "-", str(app)],
        check=True,
        capture_output=True,
    )


def signed_app(app, checkout, old=False, *, executable=None, bundle_id=BUNDLE_ID):
    macos = app / "Contents/MacOS"
    macos.mkdir(parents=True)
    shutil.copyfile(
        executable or ("/usr/bin/true" if old else "/usr/bin/false"), app / BINARY
    )
    (app / BINARY).chmod(0o755)
    launcher = macos / "launch"
    launcher.write_text("#!/bin/sh\nexec true\n")
    launcher.chmod(0o755)
    if old:
        (macos / "old-only").symlink_to("launch")
    with (app / "Contents/Info.plist").open("wb") as file:
        plistlib.dump(
            {
                "CFBundleIdentifier": bundle_id,
                "CFBundleName": app.stem,
                "CFBundleDisplayName": app.stem,
                "CFBundleExecutable": BINARY.name,
                "CFBundlePackageType": "APPL",
                "LSEnvironment": {"ASYNC_INBOX_CHECKOUT": str(checkout)},
                CAPABILITY: 1,
            },
            file,
        )
    sign(app)


def load_script(name, path):
    loader = SourceFileLoader(name, str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    release = importlib.util.module_from_spec(spec)
    loader.exec_module(release)
    return release


class ReleaseTests(unittest.TestCase):
    fixture_executable = None
    bundle_id = BUNDLE_ID

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.source = self.root / "source"
        self.source.mkdir()
        self.apps = self.root / "Applications"
        self.app = self.apps / APP
        self.checkout = self.root / "release-checkout"
        self.state = self.root / "state"
        self.git("init", "--initial-branch=main")
        self.git("config", "user.name", "Release Test")
        self.git("config", "user.email", "release-test@example.org")
        self.release = self.source / "scripts/release"
        package = self.source / "integrations/rune/package.py"
        login = package.with_name("install_login.py")
        for path in (self.release, package, login):
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / path.relative_to(self.source), path)
        (self.source / "common").write_text("base\n")
        self.git("add", ".")
        self.git("commit", "-m", "base")
        self.base = self.git("rev-parse", "HEAD")
        self.branch("first", "first.txt", "first\n")
        self.branch("second", "second.txt", "second\n")
        self.git("clone", "--no-checkout", str(self.source), str(self.checkout))
        self.git("config", "user.name", "Release Test", cwd=self.checkout)
        self.git("config", "user.email", "release-test@example.org", cwd=self.checkout)
        self.git("switch", "--detach", self.base, cwd=self.checkout)
        signed_app(
            self.app,
            self.checkout,
            old=True,
            executable=self.fixture_executable,
            bundle_id=self.bundle_id,
        )
        self.marker = self.root / "built"
        build = [
            sys.executable,
            str(Path(__file__).resolve()),
            "build",
            str(self.marker),
        ]
        if self.fixture_executable:
            build.extend((str(self.fixture_executable), self.bundle_id))
        self.env = {
            **os.environ,
            "RELEASE_TEST_CMD": "true",
            "RELEASE_BUILD_CMD": shlex.join(build),
        }

    def git(self, *args, cwd=None):
        return subprocess.check_output(
            ["git", *args],
            cwd=cwd or self.source,
            text=True,
            stderr=subprocess.PIPE,
        ).strip()

    def branch(self, name, filename, content):
        self.git("switch", "-c", name, self.base)
        (self.source / filename).write_text(content)
        self.git("add", filename)
        self.git("commit", "-m", name)
        self.git("switch", "main")

    def command(self, *args, success=True):
        result = subprocess.run(
            [sys.executable, str(self.release), *map(str, args)],
            cwd=self.source,
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        self.assertEqual(result.returncode == 0, success, result.stdout)
        return result.stdout

    def deploy(self, *branches, success=True):
        return self.command(
            "--dry-run",
            "--release-checkout",
            self.checkout,
            "--app-dest",
            self.apps,
            "--state-dir",
            self.state,
            *branches,
            success=success,
        )

    def record(self):
        (path,) = self.state.glob("*/record.json")
        return path, json.loads(path.read_text())

    @contextmanager
    def desktop_fixture(self, state, *, fail_smoke=False):
        release = load_script("release_fixture", self.release)
        real_run = release.run
        previous = self.app.with_name(PREVIOUS_APP)
        desktop = {"state": state, "events": [], "frontmost": False,
                   "path": previous if previous.exists() else self.app}

        def run(*command, **kwargs):
            executable = str(command[0])
            if executable == "/usr/bin/swift":
                env = kwargs["env"]
                self.assertEqual(env["RELEASE_APP_EXECUTABLE"], str(desktop["path"] / BINARY))
                if "RELEASE_APP_QUIT_PID" in env:
                    self.assertNotEqual(desktop["state"], "stopped")
                    self.assertEqual(env["RELEASE_APP_QUIT_PID"], "812")
                    if desktop["frontmost"]:
                        self.assertIn("!app.isActive", command[2])
                        self.assertIn("frontmostApplication", command[2])
                        return "error Inbox is frontmost; switch to another app before replacing it"
                    desktop["state"] = "stopped"
                    desktop["events"].append("quit")
                    return ""
                state = desktop["state"]
                return state if state == "stopped" else f"{state} 812"
            if executable == "/bin/ps":
                return "" if desktop["state"] == "stopped" else str(desktop["path"] / BINARY)
            if executable == "/usr/bin/open":
                self.assertEqual(desktop["state"], "stopped")
                self.assertEqual(command[1:4], ("-g", "-n", "--env"))
                app = command[5]
                self.assertIn(app, (self.app, previous))
                self.assertTrue(app.exists())
                self.assertFalse((previous if app == self.app else self.app).exists())
                desktop["path"] = app
                env_name, _, state = command[4].partition("=")
                self.assertEqual(env_name, "ASYNC_INBOX_BACKGROUND_LAUNCH")
                self.assertIn(state, ("hidden", "visible"))
                desktop["state"] = state
                desktop["events"].append(state)
                return
            if executable == str(release.BUN):
                return json.dumps({"blockers": -1 if fail_smoke else 0, "others": 0})
            self.assertNotIn(
                Path(executable).name,
                ("osascript", "open", "swift", "kill", "ssh", "opencode"),
            )
            return real_run(*command, **kwargs)

        options = release.argparse.Namespace(
            app_dest=self.apps,
            release_checkout=self.checkout,
            state_dir=self.state,
            agent_home=self.root,
            remote_host="none",
            no_reload=True,
            no_launch=False,
            dry_run=False,
            branches=["first"],
        )
        with patch.dict(os.environ, self.env), patch.object(release, "run", run):
            yield release, options, desktop

    def assert_restored(self):
        self.assertEqual(self.git("rev-parse", "HEAD", cwd=self.checkout), self.base)
        self.assertEqual(os.readlink(self.app / "Contents/MacOS/old-only"), "launch")
        restored = self.record()[1]
        self.assertEqual(restored["restored_app"], restored["old_app"])
        return restored

    def untouched(self):
        self.assertEqual(self.git("rev-parse", "HEAD", cwd=self.checkout), self.base)
        self.assertTrue((self.app / "Contents/MacOS/old-only").is_symlink())
        self.assertFalse(self.marker.exists())

    def test_refuses_tracked_and_untracked_changes(self):
        for filename in ("common", "untracked"):
            with self.subTest(filename=filename):
                (self.checkout / filename).write_text("dirty\n")
                output = self.deploy("first", success=False)
                self.assertIn("Release checkout is dirty", output)
                self.untouched()
                if filename == "common":
                    (self.checkout / filename).write_text("base\n")

    def test_merges_accepted_branches_in_argument_order(self):
        self.deploy("second", "first")
        messages = self.git(
            "log",
            "--first-parent",
            "--format=%s",
            f"{self.base}..HEAD",
            cwd=self.checkout,
        ).splitlines()
        self.assertEqual(
            messages, ["Merge release branch first", "Merge release branch second"]
        )
        self.assertEqual(self.record()[1]["branches"], ["second", "first"])
        self.assertEqual(self.marker.read_text(), "build\n")

    def test_conflict_leaves_checkout_untouched(self):
        self.branch("conflict-one", "common", "one\n")
        self.branch("conflict-two", "common", "two\n")
        output = self.deploy("conflict-one", "conflict-two", success=False)
        self.assertIn("Merge failed for conflict-two", output)
        self.untouched()
        self.assertEqual(self.git("status", "--porcelain", cwd=self.checkout), "")
        self.assertEqual(
            self.git("worktree", "list", "--porcelain", cwd=self.checkout).count(
                "worktree "
            ),
            1,
        )

    def test_test_failure_installs_nothing(self):
        self.env["RELEASE_TEST_CMD"] = "exit 12"
        self.deploy("first", success=False)
        self.untouched()
        self.assertNotIn("backup_path", self.record()[1])

    def test_dry_run_refuses_real_paths(self):
        for args in (("--app-dest", self.apps), ("--release-checkout", self.checkout)):
            with self.subTest(args=args):
                output = self.command("--dry-run", *args, "first", success=False)
                self.assertIn("Dry run requires", output)
                self.untouched()

    def test_build_failure_restores_checkout_before_touching_app(self):
        self.env["RELEASE_BUILD_CMD"] = "exit 15"
        self.deploy("first", success=False)
        self.untouched()
        self.assertEqual(self.record()[1]["status"], "failed_rolled_back")

    def test_install_record_and_rollback_preserve_the_bundle(self):
        before = (self.app / BINARY).read_bytes()
        self.deploy("first")
        path, record = self.record()
        self.assertEqual(record["status"], "installed")
        self.assertEqual(record["base_sha"], self.base)
        self.assertEqual(
            record["merged_sha"], self.git("rev-parse", "HEAD", cwd=self.checkout)
        )
        self.assertNotEqual(
            record["old_app"]["tree_sha256"], record["new_app"]["tree_sha256"]
        )
        self.assertNotEqual(before, (self.app / BINARY).read_bytes())
        self.assertFalse((self.app / "Contents/MacOS/old-only").exists())
        self.assertTrue(record["options"]["no_launch"])
        self.assertTrue(record["options"]["no_reload"])
        self.assertEqual(record["options"]["remote_host"], "none")
        self.command("rollback", path)
        self.assertEqual(self.git("rev-parse", "HEAD", cwd=self.checkout), self.base)
        self.assertEqual((self.app / BINARY).read_bytes(), before)
        self.assertEqual(os.readlink(self.app / "Contents/MacOS/old-only"), "launch")
        restored = self.record()[1]
        self.assertEqual(restored["status"], "rolled_back")
        self.assertEqual(restored["restored_app"], record["old_app"])

    def test_rename_retargets_the_same_login_job_and_rollback_restores_both_paths(self):
        previous = self.app.with_name(PREVIOUS_APP)
        self.app.rename(previous)
        with self.desktop_fixture("visible") as (release, options, desktop):
            with patch.object(release, "HOME", self.root):
                login = release.load_packaging_tool("install_login")
                job = login.login_plist(self.root)
                job.parent.mkdir(parents=True)
                old_job = login.agent_plist(self.root, PREVIOUS_APP)
                job.write_bytes(plistlib.dumps(old_job))
                release.release_main(options)
                path, record = self.record()
                self.assertEqual(record["previous_app_name"], PREVIOUS_APP)
                self.assertEqual(record["installed_app_name"], APP)
                self.assertEqual(Path(record["backup_path"]).name, PREVIOUS_APP)
                self.assertTrue(self.app.exists())
                self.assertFalse(previous.exists())
                self.assertEqual(plistlib.loads(job.read_bytes()), login.agent_plist(self.root))
                release.rollback_main(path)
                release.rollback_main(path)  # A retry cannot reintroduce a duplicate.
                self.assertTrue(previous.exists())
                self.assertFalse(self.app.exists())
                self.assertEqual(plistlib.loads(job.read_bytes()), old_job)
                self.assertEqual(self.record()[1]["restored_app"], record["old_app"])
                self.assertEqual(desktop["events"], ["quit", "visible", "quit", "visible"])

    def test_rollback_reads_records_written_before_the_rename(self):
        previous = self.app.with_name(PREVIOUS_APP)
        self.app.rename(previous)
        with self.desktop_fixture("stopped") as (release, options, _):
            options.dry_run = True
            with patch.object(release, "APP_NAME", PREVIOUS_APP):
                release.release_main(options)
            path, record = self.record()
            del record["previous_app_name"], record["installed_app_name"]
            path.write_text(json.dumps(record))
            release.rollback_main(path)
            self.assertEqual(self.record()[1]["status"], "rolled_back")
            self.assertTrue((previous / "Contents/MacOS/old-only").is_symlink())
            self.assertFalse(self.app.exists())

    def test_rejects_duplicate_or_unrelated_previous_bundles(self):
        previous = self.app.with_name(PREVIOUS_APP)
        signed_app(previous, self.checkout)
        output = self.deploy("first", success=False)
        self.assertIn("Both app names exist", output)
        self.untouched()
        previous.rename(self.apps / "Copy.app")
        signed_app(previous, self.checkout, bundle_id="dev.example.other")
        output = self.deploy("first", success=False)
        self.assertIn("Refusing an unrelated bundle", output)
        self.untouched()

    def test_release_keeps_visible_and_manual_rollback_keeps_current_hidden_state(self):
        with self.desktop_fixture("visible") as (release, options, desktop):
            release.release_main(options)
            path, record = self.record()
            self.assertEqual(record["app_state_before"], "visible")
            self.assertEqual(desktop["events"], ["quit", "visible"])
            desktop["state"] = "hidden"  # The owner hides Inbox after installation.
            release.rollback_main(path)
            self.assertEqual(desktop["events"], ["quit", "visible", "quit", "hidden"])
            self.assertEqual(
                self.assert_restored()["rollback_app_state_before"], "hidden"
            )

    def test_failed_rename_restores_hidden_app_and_checkout(self):
        previous = self.app.with_name(PREVIOUS_APP)
        self.app.rename(previous)
        with self.desktop_fixture("hidden", fail_smoke=True) as (
            release,
            options,
            desktop,
        ):
            with self.assertRaisesRegex(release.ReleaseError, "Counts smoke"):
                release.release_main(options)
            self.assertEqual(desktop["events"], ["quit", "hidden", "quit", "hidden"])
            record = self.record()[1]
            self.assertEqual(record["status"], "failed_rolled_back")
            self.assertEqual(self.git("rev-parse", "HEAD", cwd=self.checkout), self.base)
            self.assertEqual(release.fingerprint(previous), record["old_app"])
            self.assertFalse(self.app.exists())

    def test_release_defers_if_inbox_is_frontmost_at_quit(self):
        with self.desktop_fixture("visible") as (release, options, desktop):
            options.no_reload = False
            desktop["frontmost"] = True
            with self.assertRaisesRegex(release.ReleaseError, "Inbox is frontmost"):
                release.release_main(options)
            self.assertEqual(desktop["events"], [])
            record = self.record()[1]
            self.assertEqual(
                self.git("rev-parse", "HEAD", cwd=self.checkout), self.base
            )
            self.assertEqual(release.fingerprint(self.app), record["old_app"])
            self.assertEqual(record["status"], "failed_rolled_back")
            self.assertFalse(
                any(
                    step["name"] == "reload and verify plugins"
                    for step in record["steps"]
                )
            )

    def test_rollback_defers_if_inbox_is_frontmost_at_quit(self):
        with self.desktop_fixture("visible") as (release, options, desktop):
            release.release_main(options)
            path, record = self.record()
            record["options"]["no_reload"] = False
            path.write_text(json.dumps(record))
            desktop["frontmost"] = True
            with self.assertRaisesRegex(release.ReleaseError, "Inbox is frontmost"):
                release.rollback_main(path)
            self.assertEqual(desktop["events"], ["quit", "visible"])
            self.assertEqual(
                self.git("rev-parse", "HEAD", cwd=self.checkout), record["merged_sha"]
            )
            self.assertEqual(release.fingerprint(self.app), record["new_app"])

    def test_release_and_rollback_keep_stopped_app_stopped(self):
        with self.desktop_fixture("stopped") as (release, options, desktop):
            release.release_main(options)
            path, record = self.record()
            self.assertEqual(record["app_state_before"], "stopped")
            release.rollback_main(path)
            self.assertEqual(desktop["events"], [])
            self.assertEqual(self.assert_restored()["status"], "rolled_back")

    def test_legacy_rollback_restores_both_artifacts_without_launching(self):
        plist = self.app / "Contents/Info.plist"
        info = plistlib.loads(plist.read_bytes())
        del info[CAPABILITY]
        plist.write_bytes(plistlib.dumps(info))
        sign(self.app)
        with self.desktop_fixture("visible") as (release, options, desktop):
            release.release_main(options)
            release.rollback_main(self.record()[0])
            self.assertEqual(desktop["events"], ["quit", "visible", "quit"])
            record = self.assert_restored()
            self.assertEqual(record["status"], "rolled_back")
            launch = next(
                step for step in record["steps"] if step["name"] == "rollback launch"
            )
            self.assertIn("leaving it stopped", launch["reason"])


if __name__ == "__main__":
    if sys.argv[1:2] == ["build"]:
        with Path(sys.argv[2]).open("a") as log:
            log.write("build\n")
        fixture = dict(zip(("executable", "bundle_id"), sys.argv[3:]))
        signed_app(Path(os.environ["RELEASE_BUILD_APP"]), Path.cwd(), **fixture)
    else:
        unittest.main()
