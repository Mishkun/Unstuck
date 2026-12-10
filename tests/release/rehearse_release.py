#!/usr/bin/env python3
"""Opt-in macOS release rehearsal with the covered-window focus sampler.

Usage: python3 tests/release/rehearse_release.py visible
Use hidden or stopped to exercise those starting states. This starts only a
disposable AppKit fixture; it does not build or run Inbox or contact its services.
"""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import time
from unittest.mock import patch
from uuid import uuid4

from test_release import ROOT, ReleaseTests, load_script


def wait_for_state(release, app, expected):
    deadline = time.monotonic() + 15
    while True:
        try:
            state = release.app_state(app)[0]
        except release.ReleaseError as error:
            if not str(error).startswith("Could not determine window state"):
                raise
            state = "not yet registered"
        if state == expected:
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"Expected {expected} fixture, found {state}")
        time.sleep(0.25)


def rehearse(expected):
    driver = load_script("covered_window", ROOT / "scripts/covered-window")
    with tempfile.TemporaryDirectory(prefix="inbox-release-fixture-") as directory:
        fixture = ReleaseTests()
        fixture.fixture_executable = Path(directory) / "rehearsal"
        fixture.bundle_id = f"dev.opencode.async-inbox.rehearsal.{uuid4().hex}"
        subprocess.run(
            [
                "/usr/bin/swiftc",
                str(Path(__file__).with_name("rehearsal_app.swift")),
                "-o",
                str(fixture.fixture_executable),
            ],
            check=True,
        )
        try:
            fixture.setUp()
            release = load_script("release_fixture", fixture.release)
            release.BUNDLE_ID = fixture.bundle_id
            options = argparse.Namespace(
                app_dest=fixture.apps,
                release_checkout=fixture.checkout,
                state_dir=fixture.state,
                agent_home=fixture.root,
                remote_host="none",
                no_reload=True,
                no_launch=False,
                dry_run=False,
                branches=["first"],
            )
            real_run = release.run

            def run(*command, **kwargs):
                focus.check()
                if command[0] == release.BUN:
                    return '{"blockers":0,"others":0}'
                result = real_run(*command, **kwargs)
                focus.check()
                return result

            with driver.sampler(Path(directory)) as focus:
                focus.interval(0.25)
                try:
                    exercise(fixture, release, options, run, expected)
                finally:
                    if release.running(fixture.app):
                        _, pid = release.app_state(fixture.app)
                        release.quit_app(fixture.app, pid)
                focus.interval(0.5)
        finally:
            fixture.doCleanups()
    print(
        f"Restored {expected} fixture, checkout and bundle; focus unchanged across {focus.samples} samples."
    )


def exercise(fixture, release, options, run, expected):
    with (
        patch.dict(os.environ, fixture.env),
        patch.object(release, "run", run),
    ):
        if expected != "stopped":
            release.run(
                "/usr/bin/open",
                "-g",
                "-n",
                "--env",
                f"{release.BACKGROUND_LAUNCH}={expected}",
                fixture.app,
                timeout=20,
            )
        wait_for_state(release, fixture.app, expected)
        release.release_main(options)
        wait_for_state(release, fixture.app, expected)
        path, record = fixture.record()
        if record["app_state_before"] != expected:
            raise RuntimeError(
                f"Release recorded unexpected state: {record['app_state_before']}"
            )
        release.rollback_main(path)
        wait_for_state(release, fixture.app, expected)
        if fixture.assert_restored()["status"] != "rolled_back":
            raise RuntimeError("Rollback did not report success")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("state", choices=("visible", "hidden", "stopped"))
    rehearse(parser.parse_args().state)
