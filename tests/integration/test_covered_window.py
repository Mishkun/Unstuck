"""No desktop access: exercise the focus stream and the real driver against a fake Rune socket."""

from contextlib import contextmanager
import importlib.machinery
import importlib.util
import io
import json
from pathlib import Path
import socketserver
import struct
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

SOURCE = Path(__file__).resolve().parents[2] / "scripts" / "covered-window"
LOADER = importlib.machinery.SourceFileLoader("covered_window", str(SOURCE))
DRIVER = importlib.util.module_from_spec(
    importlib.util.spec_from_loader(LOADER.name, LOADER)
)
LOADER.exec_module(DRIVER)


class FocusTests(unittest.TestCase):
    def stream(self, text):
        return DRIVER.Focus(SimpleNamespace(stdout=io.StringIO(text)), None)

    def test_baseline_and_covered_keep_same_pid(self):
        guard = self.stream("sample 42 baseline 1\nsample 42 covered 30000000\n")
        guard.sample()
        guard.sample()
        self.assertEqual((guard.pid, guard.mode, guard.samples), (42, "covered", 2))

    def test_rejects_different_pid(self):
        guard = self.stream("sample 42 baseline 1\nsample 12 covered 30000000\n")
        guard.sample()
        with self.assertRaisesRegex(DRIVER.CheckFailed, "PID changed"):
            guard.sample()

    def test_rejects_AX_change_and_unavailable_samples(self):
        for line in (
            "fail AX focused window changed",
            "fail fixture became active",
            "",
        ):
            with self.subTest(line=line):
                guard = self.stream(f"sample 42 baseline 1\n{line}\n")
                guard.sample()
                with self.assertRaises(DRIVER.CheckFailed):
                    guard.sample()

    def test_native_sampling_gap_is_rejected_even_if_delivered_as_one_batch(self):
        guard = self.stream("sample 42 baseline 1\nsample 42 baseline 950000000\n")
        guard.sample()
        with self.assertRaisesRegex(DRIVER.CheckFailed, "sampling gap"):
            guard.sample()

    def test_stale_sampler_is_rejected(self):
        guard = self.stream("sample 42 baseline 1\n")
        guard.sample()
        guard.latest = time.monotonic() - 3
        with self.assertRaises(DRIVER.CheckFailed):
            guard.check()

    def test_target_pid_is_published_without_partial_content(self):
        with tempfile.TemporaryDirectory() as directory:
            guard = self.stream("")
            guard.target = Path(directory) / "target-pid"
            guard.track(200, "covered")
            self.assertEqual(guard.target.read_text(), "200 covered")
            self.assertFalse(guard.target.with_suffix(".tmp").exists())


class FakeRune(socketserver.StreamRequestHandler):
    def handle(self):
        request = json.loads(self.rfile.readline())
        method = request["method"]
        self.server.calls.append(method)
        if method == "hello":
            result = {"protocol": "rune-inspect", "version": 2}
        elif method == "windows":
            result = {"windows": [{"shown": True}]}
        elif method == "tree":
            keys = ["queue-scroll", "row-body-fixture"]
            if self.server.help_open:
                keys.append("keys")
            if self.server.sidekick:
                keys.append("sidekick-content")
            result = {
                "revision": 7,
                "tree": {"elements": [{"key": key} for key in keys]},
            }
        elif method == "input":
            events = request["params"]["events"]
            if request["params"]["awaitFrame"] is not False or len(events) != 1:
                return
            self.server.help_open = events[0]["name"] == "F1"
            result = {"dispatched": 1}
        elif method == "action":
            params = request["params"]
            if params != {
                "action": "click",
                "revision": 7,
                "key": "open-session",
                "awaitFrame": False,
            }:
                return
            self.server.sidekick = True
            result = {"dispatched": True}
        elif method == "snap":
            png = b"\x89PNG\r\n\x1a\n" + struct.pack(">I", 13) + b"IHDR"
            png += struct.pack(">II", 20, 15) + bytes(
                [self.server.help_open and not self.server.stale_pixels]
            )
            Path(request["params"]["path"]).write_bytes(png)
            result = {"height": 15, "width": 20, "bytes": len(png)}
        else:
            return
        response = {"jsonrpc": "2.0", "id": request["id"], "result": result}
        self.wfile.write(json.dumps(response).encode() + b"\n")


@contextmanager
def rune_socket():
    with tempfile.TemporaryDirectory(
        prefix="inbox-rune-test-", dir="/tmp"
    ) as directory:
        root = Path(directory)
        path = root / "rune.sock"
        with socketserver.UnixStreamServer(str(path), FakeRune) as server:
            server.help_open = False
            server.stale_pixels = False
            server.sidekick = False
            server.calls = []
            thread = threading.Thread(target=server.serve_forever)
            thread.start()
            try:
                yield server, DRIVER.Inspector(path, Mock()), root / "frame.png"
            finally:
                server.shutdown()
                thread.join()


class DriverTests(unittest.TestCase):
    def test_real_wire_shape_and_capture_checks(self):
        with (
            rune_socket() as (server, inspector, png),
            patch.object(DRIVER, "report") as report,
        ):
            DRIVER.exercise(inspector, png, 0)
            self.assertEqual(server.calls.count("input"), 2)
            self.assertEqual(server.calls.count("snap"), 3)
            self.assertFalse(server.help_open)
            report.assert_called_with(covered_frames=3, socket_shortcuts=2)

    def test_refuses_unapproved_synthetic_key(self):
        with rune_socket() as (server, inspector, _):
            with self.assertRaisesRegex(DRIVER.CheckFailed, "unsupported"):
                inspector.key("Meta+w")
            self.assertEqual(server.calls, [])

    def test_logical_state_change_without_new_pixels_fails(self):
        with rune_socket() as (server, inspector, png), patch.object(DRIVER, "report"):
            server.stale_pixels = True
            with self.assertRaisesRegex(DRIVER.CheckFailed, "frame did not change"):
                DRIVER.exercise(inspector, png, 0)

    def test_owner_input_reaching_fixture_fails(self):
        with rune_socket() as (server, inspector, png):

            def owner_input(**report):
                if report.get("phase") == "owner-input":
                    server.help_open = True

            with patch.object(DRIVER, "report", owner_input):
                with self.assertRaisesRegex(DRIVER.CheckFailed, "owner-input interval"):
                    DRIVER.exercise(inspector, png, 1)

    def test_safe_navigation_dispatches_and_asserts_after_a_frame(self):
        steps = [
            {
                "click": "open-session",
                "present": ["sidekick-content"],
                "absent": ["keys"],
            }
        ]
        with rune_socket() as (server, inspector, png), patch.object(DRIVER, "report"):
            self.assertEqual(
                DRIVER.exercise(inspector, png, 0, steps)["navigation_steps"], 1
            )
            self.assertEqual(server.calls[-4:], ["tree", "action", "snap", "tree"])

    def test_steps_cannot_click_external_or_supply_raw_rpc_parameters(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "steps.json"
            for step in (
                {"click": "sidekick-open-external"},
                {"click": "approve"},
                {"click": "inbox-tab", "params": {"action": "custom"}},
                {"click": ["inbox-tab"]},
                {"click": "projects-tab", "present": "keys"},
            ):
                with self.subTest(step=step):
                    path.write_text(json.dumps([step]))
                    with self.assertRaises(DRIVER.CheckFailed):
                        DRIVER.load_steps(path)

    def test_stale_binary_is_rejected_before_launch(self):
        with tempfile.TemporaryDirectory() as directory:
            rune = Path(directory)
            binary = rune / "target/release/opencode-inbox"
            binary.parent.mkdir(parents=True)
            binary.write_bytes(DRIVER.BACKGROUND.encode())
            binary.chmod(0o700)
            with (
                patch.object(DRIVER, "RUNE", rune),
                self.assertRaisesRegex(DRIVER.CheckFailed, "lacks covered"),
            ):
                DRIVER.target_binary()

    def test_refuses_focus_failure_before_any_rpc(self):
        with rune_socket() as (server, inspector, _):
            inspector.focus.check.side_effect = DRIVER.CheckFailed("focus changed")
            with self.assertRaisesRegex(DRIVER.CheckFailed, "focus changed"):
                inspector.request("hello")
            self.assertEqual(server.calls, [])


if __name__ == "__main__":
    unittest.main()
