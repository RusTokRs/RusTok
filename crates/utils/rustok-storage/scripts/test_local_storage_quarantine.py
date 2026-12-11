import importlib.util
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location(
    "local_quarantine", Path(__file__).with_name("local-storage-quarantine.py")
)
q = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(q)


@unittest.skipUnless(sys.platform == "linux", "Linux offline quarantine")
class QuarantineTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name) / "storage"
        self.target = Path(self.tmp.name) / "quarantine"
        self.root.mkdir(mode=0o700)
        self.target.mkdir(mode=0o700)
        (self.root / "published.bin").write_bytes(b"published")
        (self.root / "published.bin#1").write_bytes(b"partial")
        (self.root / "new.bin#2").write_bytes(b"second")

    def plan(self, *paths):
        return q.make_plan(str(self.root), str(self.target), list(paths))

    def test_exact_quarantine_preserves_bytes_and_refuses_replay(self):
        plan = self.plan("published.bin#1", "new.bin#2")
        self.assertTrue((self.root / "published.bin#1").exists())
        result = q.apply_plan(plan)
        self.assertFalse(result["permanently_deleted"])
        self.assertEqual((self.target / "0001.staging").read_bytes(), b"partial")
        self.assertEqual((self.target / "0002.staging").read_bytes(), b"second")
        self.assertFalse((self.root / "published.bin#1").exists())
        self.assertEqual((self.root / "published.bin").read_bytes(), b"published")
        with self.assertRaises(ValueError):
            q.apply_plan(plan)

    def test_drift_preflight_prevents_any_move(self):
        plan = self.plan("published.bin#1", "new.bin#2")
        (self.root / "new.bin#2").write_bytes(b"modified")
        with self.assertRaises(ValueError):
            q.apply_plan(plan)
        self.assertTrue((self.root / "published.bin#1").exists())
        self.assertEqual(list(self.target.iterdir()), [])

    def test_rejects_links_traversal_and_published_names(self):
        (self.root / "alias#1").symlink_to(self.root / "published.bin")
        os.link(self.root / "published.bin", self.root / "hard#1")
        for path in ("published.bin", "../storage/published.bin#1", "alias#1", "hard#1"):
            with self.assertRaises(ValueError):
                self.plan(path)

    def test_quarantine_directory_sync_failure_prevents_any_move(self):
        plan = self.plan("published.bin#1")
        with patch.object(q.os, "fsync", side_effect=OSError("injected directory sync failure")):
            with self.assertRaises(OSError):
                q.apply_plan(plan)
        self.assertEqual((self.root / "published.bin#1").read_bytes(), b"partial")
        self.assertEqual(list(self.target.iterdir()), [])

    def test_failure_after_link_preserves_source_and_quarantine(self):
        plan = self.plan("published.bin#1")
        with patch.object(q.os, "unlink", side_effect=OSError("injected unlink failure")):
            with self.assertRaises(OSError):
                q.apply_plan(plan)
        self.assertEqual((self.root / "published.bin#1").read_bytes(), b"partial")
        self.assertEqual((self.target / "0001.staging").read_bytes(), b"partial")
        with self.assertRaises(ValueError):
            q.apply_plan(plan)


if __name__ == "__main__":
    unittest.main()
