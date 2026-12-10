"""python3 tests/release/test_gate_cache.py — the test-gate cache hits only an identical clean tree."""

from importlib.machinery import SourceFileLoader
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
gate = SourceFileLoader(
    "test_gate", str(Path(__file__).resolve().parents[2] / "scripts/test-gate")
).load_module()


def git(repo, *args):
    subprocess.run(
        ["git", "-C", repo, "-c", "user.name=t", "-c", "user.email=t@localhost", *args],
        check=True,
        capture_output=True,
    )


class GateCache(unittest.TestCase):
    def setUp(self):
        self.temp = Path(tempfile.mkdtemp())
        self.repo = self.temp / "repo"
        self.repo.mkdir()
        git(self.repo, "init", "-q")
        (self.repo / "a.txt").write_text("one\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-qm", "one")
        gate.CACHE = self.temp / "cache"
        self.ran = []
        gate.run_tests = lambda worktree: (
            self.ran.append(worktree) or {"bun_files": 0, "timings_s": {"total": 0}}
        )

    def test_pass_is_reused_for_the_same_tree_only(self):
        first = gate.gate(self.repo, by="dev-instance t")
        self.assertFalse(first["cached"])
        second = gate.gate(self.repo, by="release r")
        self.assertTrue(second["cached"])
        self.assertEqual(second["by"], "dev-instance t")
        self.assertEqual(len(self.ran), 1)
        (self.repo / "a.txt").write_text("two\n")
        git(self.repo, "commit", "-qam", "two")
        self.assertFalse(gate.gate(self.repo, by="release r")["cached"])
        self.assertEqual(len(self.ran), 2)

    def test_dirty_worktree_never_hits_and_is_not_recorded(self):
        (self.repo / "a.txt").write_text("dirty\n")
        self.assertFalse(gate.gate(self.repo, by="x")["cached"])
        self.assertFalse(gate.gate(self.repo, by="x")["cached"])
        self.assertEqual(len(self.ran), 2)
        self.assertFalse(
            any(gate.CACHE.glob("*.json")) if gate.CACHE.exists() else False
        )

    def test_merge_commit_of_a_descendant_branch_keeps_the_tested_tree(self):
        git(self.repo, "switch", "-qc", "feature")
        (self.repo / "b.txt").write_text("feature\n")
        git(self.repo, "add", "-A")
        git(self.repo, "commit", "-qm", "feature")
        gate.gate(self.repo, by="dev-instance feature")
        git(self.repo, "switch", "-q", "--detach", "HEAD~1")
        git(self.repo, "merge", "--no-ff", "-qm", "release", "feature")
        self.assertTrue(gate.gate(self.repo, by="release")["cached"])


if __name__ == "__main__":
    unittest.main()
