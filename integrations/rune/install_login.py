#!/usr/bin/env python3
"""Start the installed native app at the next login and retire its old status-item app."""

import os
from pathlib import Path
import plistlib
import subprocess
import tempfile


APP_NAME = "Unstuck.app"
PREVIOUS_APP_NAME = "Async Inbox Native.app"
LABEL = "dev.opencode.async-inbox.login"
LEGACY = "local.opencode.async-inbox-menubar"


def agent_plist(home, app_name=APP_NAME):
    app = Path(home) / "Applications" / app_name
    return {
        "Label": LABEL,
        "ProgramArguments": [
            "/usr/bin/open",
            "-gj",
            "-a",
            str(app),
            "--env",
            "RUNE_OPEN_INACTIVE=1",
        ],
        "RunAtLoad": True,
        "LimitLoadToSessionType": "Aqua",
    }


def login_plist(home):
    return home / "Library/LaunchAgents" / f"{LABEL}.plist"


def retarget_login(home, source, target, *, check_only=False):
    """Update an existing standard login job; never create one during an upgrade."""
    path = login_plist(home)
    record = check_record(path, "Label", LABEL)
    if not record:
        return
    before = agent_plist(home, source)["ProgramArguments"]
    after = agent_plist(home, target)["ProgramArguments"]
    arguments = record.get("ProgramArguments")
    if arguments not in (before, after) or "Program" in record:
        raise ValueError(f"Refusing to retarget an unfamiliar login job: {path}")
    if not check_only and arguments != after:
        record["ProgramArguments"] = after
        write_agent(path, plistlib.dumps(record))


def owned_path(path):
    if any(entry.is_symlink() for entry in (path, *path.parents)):
        raise ValueError(f"Refusing symlink path: {path}")
    if path.exists() and path.stat().st_uid != os.getuid():
        raise ValueError(f"Refusing path owned by another user: {path}")


def check_record(path, key, expected_value):
    owned_path(path)
    if path.exists():
        value = plistlib.loads(path.read_bytes())
        if value.get(key) != expected_value:
            raise ValueError(f"Unexpected {key} in {path}")
        return value
    return {}


def write_agent(path, data):
    check_record(path, "Label", LABEL)
    if path.exists() and path.read_bytes() == data:
        return False
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        temporary = Path(out.name)
    try:
        temporary.write_bytes(data)
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)
    return True


def install():
    if os.getuid() == 0:
        raise ValueError("Run as the logged-in user")
    home = Path.home()
    native = home / "Applications" / APP_NAME
    info = check_record(
        native / "Contents/Info.plist",
        "CFBundleIdentifier",
        "dev.opencode.async-inbox.native",
    )
    if info.get("AsyncInboxOwnsStatusItem") is not True:
        raise ValueError(
            "Install the native build with its integrated status item first"
        )
    subprocess.run(
        ["/usr/bin/codesign", "--verify", "--deep", "--strict", str(native)], check=True
    )
    agents = home / "Library/LaunchAgents"
    old_plist = agents / f"{LEGACY}.plist"
    old_app = home / "Applications/Async Inbox.app"
    owned_path(agents)
    agents.mkdir(parents=True, exist_ok=True)
    old_record = check_record(old_plist, "Label", LEGACY)
    old_info = check_record(
        old_app / "Contents/Info.plist", "CFBundleIdentifier", LEGACY
    )
    if old_app.exists() and not old_info:
        raise ValueError(f"Refusing unidentified bundle at {old_app}")
    if old_record and old_record.get("ProgramArguments") != [
        str(old_app / "Contents/MacOS/AsyncInbox")
    ]:
        raise ValueError(
            "Legacy LaunchAgent does not reference the expected executable"
        )
    path = login_plist(home)
    if check_record(path, "Label", LABEL):
        retarget_login(home, PREVIOUS_APP_NAME, APP_NAME)
    else:
        write_agent(path, plistlib.dumps(agent_plist(home)))
    if old_record:
        target = f"gui/{os.getuid()}/{LEGACY}"
        if (
            subprocess.run(
                ["/bin/launchctl", "print", target], capture_output=True
            ).returncode
            == 0
        ):
            subprocess.run(
                ["/bin/launchctl", "bootout", target], check=True, timeout=15
            )
        old_plist.unlink()
    if old_info:
        trash = home / ".Trash"
        owned_path(trash)
        trash.mkdir(mode=0o700, exist_ok=True)
        retired = Path(tempfile.mkdtemp(prefix="async-inbox-retired-", dir=trash))
        old_app.rename(retired / old_app.name)
    print(
        "Unstuck login launch installed. Quit remains effective until next login."
    )


if __name__ == "__main__":
    install()
