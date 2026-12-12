import importlib.util
import os
import pathlib
import sys
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location(
    "local_inventory", pathlib.Path(__file__).with_name("local-storage-inventory.py")
)
inventory_module = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(inventory_module)


@unittest.skipUnless(sys.platform == "linux", "Linux descriptor-relative inventory")
class LocalInventoryTests(unittest.TestCase):
    def test_reports_staging_links_and_special_files_without_following_or_removing(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp) / "storage"
            root.mkdir(mode=0o700)
            outside = pathlib.Path(temp) / "outside"
            outside.mkdir()
            (outside / "secret#1").write_bytes(b"outside")
            (root / "object.bin").write_bytes(b"published")
            (root / "object.bin#1").write_bytes(b"partial")
            (root / "new.bin#2").write_bytes(b"second")
            os.link(root / "object.bin", root / "object.bin#3")
            (root / "escape").symlink_to(outside, target_is_directory=True)
            (root / "dangling").symlink_to(outside / "missing")
            os.mkfifo(root / "pipe")
            (root / ".unexpected").touch()
            unsafe = root / "unsafe"
            unsafe.mkdir()
            unsafe.chmod(0o777)
            (unsafe / "ignored#1").touch()
            report = inventory_module.inventory(str(root), 1)
            totals = report["totals"]
            self.assertEqual(totals["staging_shaped_file"]["count"], 2)
            self.assertEqual(totals["staging_shaped_file"]["logical_bytes"], 13)
            self.assertEqual(len(report["samples"]["staging_shaped_file"]), 1)
            self.assertEqual(totals["staging_shaped_hardlink"]["count"], 1)
            self.assertEqual(totals["hardlinked_file"]["count"], 1)
            self.assertEqual(totals["symlink"]["count"], 2)
            self.assertEqual(totals["special_file"]["count"], 1)
            self.assertEqual(totals["unexpected_name"]["count"], 1)
            self.assertEqual(report["skipped_subtrees"], 1)
            self.assertFalse(report["deletion_authority"])
            self.assertEqual((root / "object.bin").read_bytes(), b"published")
            self.assertEqual((root / "object.bin#1").read_bytes(), b"partial")
            self.assertEqual((outside / "secret#1").read_bytes(), b"outside")

    def test_rejects_missing_root_symlink_ancestor_and_unsafe_arguments(self):
        with tempfile.TemporaryDirectory() as temp:
            root = pathlib.Path(temp) / "storage"
            root.mkdir(mode=0o700)
            alias = pathlib.Path(temp) / "alias"
            alias.symlink_to(root, target_is_directory=True)
            (root / "child").mkdir()
            for path in [str(alias), str(alias / "child"), str(root / "missing")]:
                with self.assertRaises(OSError):
                    inventory_module.inventory(path, 1)
            for path in ["/", ".", str(root) + "/../storage"]:
                with self.assertRaises(ValueError):
                    inventory_module.inventory(path, 1)
            with self.assertRaises(ValueError):
                inventory_module.inventory(str(root), 0)
            root.chmod(0o777)
            with self.assertRaises(ValueError):
                inventory_module.inventory(str(root), 1)


if __name__ == "__main__":
    unittest.main()
