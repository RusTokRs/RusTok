"""Source-only contract for disposable native installer build targets."""

import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "build" / "prepare-installer-build.py"
SPEC = importlib.util.spec_from_file_location("prepare_installer_build", SCRIPT)
prepare = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(prepare)


class StagedBinaryTests(unittest.TestCase):
    def test_discard_removes_only_its_own_target_after_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            target = root / "cache"
            target.mkdir()
            marker = target / "existing-cache"
            marker.write_text("preserve me")
            staged_dir = root / "staged"
            staged_dir.mkdir()
            build_targets = []

            def build(package, features, plan, path, env):
                build_targets.append(path)
                binary = path / package
                binary.write_bytes(b"native fixture")
                return binary

            with patch.object(prepare, "build_binary", side_effect=build):
                for package in ("rustok-server", "rustok-cli"):
                    staged = prepare.stage_binary(package, [], {}, target, {},
                                                  staged_dir, True)
                    self.assertEqual(staged.read_bytes(), b"native fixture")
            self.assertNotEqual(build_targets[0], build_targets[1])
            self.assertTrue(all(not path.exists() for path in build_targets))
            self.assertEqual(marker.read_text(), "preserve me")

    def test_discard_cleans_failed_private_target_without_touching_siblings(self):
        with tempfile.TemporaryDirectory() as directory:
            target = Path(directory)
            marker = target / "existing-cache"
            marker.touch()
            build_targets = []

            def fail(package, features, plan, path, env):
                build_targets.append(path)
                (path / "partial").touch()
                raise RuntimeError("compiler failed")

            with patch.object(prepare, "build_binary", side_effect=fail):
                with self.assertRaisesRegex(RuntimeError, "compiler failed"):
                    prepare.stage_binary("rustok-cli", [], {}, target, {}, target, True)
            self.assertFalse(build_targets[0].exists())
            self.assertTrue(marker.exists())


if __name__ == "__main__":
    unittest.main()
