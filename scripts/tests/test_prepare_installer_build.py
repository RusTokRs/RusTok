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


class ContentBoundaryTests(unittest.TestCase):
    plan = {
        "installer_cli_features": ["content"],
        "server_features": ["mod-moderation", "mod-profiles", "mod-blog", "mod-forum"],
        "target": "x86_64-unknown-linux-gnu",
        "modules": sorted(prepare.content_owner_boundary()[0]),
    }

    def graph(self, package, *extra):
        crates = [package, *sorted(prepare.content_owner_boundary()[1]),
                  "rustok-customer-ports", *extra]
        return "\n".join(f"{crate} v0.1.0" for crate in crates)

    def test_checks_exact_server_and_cli_features_without_owner_ports_false_positive(self):
        with patch.object(prepare, "run", side_effect=[
            self.graph("rustok-server"), self.graph("rustok-cli")
        ]) as run:
            prepare.verify_content_boundary(self.plan, {})
        self.assertEqual(run.call_count, 2)
        for call, package, features in zip(
            run.call_args_list, ["rustok-server", "rustok-cli"],
            [self.plan["server_features"], self.plan["installer_cli_features"]]
        ):
            args = call.args
            self.assertEqual(args[:5], ("cargo", "tree", "--locked", "-p", package))
            self.assertIn("--no-default-features", args)
            self.assertEqual(args[args.index("--features") + 1], ",".join(features))
            self.assertEqual(args[args.index("--edges") + 1], "normal,build")
            self.assertNotIn("build", args[:2])

    def test_rejects_transitive_owner_in_either_binary(self):
        for package in ["rustok-server", "rustok-cli"]:
            with self.subTest(package=package):
                graphs = [
                    self.graph(name, *(["rustok-customer", "rustok-commerce", "rustok-digital-key"] if name == package else []))
                    for name in ["rustok-server", "rustok-cli"]
                ]
                with patch.object(prepare, "run", side_effect=graphs):
                    with self.assertRaisesRegex(SystemExit, f"{package}: unexpected Content owners"):
                        prepare.verify_content_boundary(self.plan, {})

    def test_empty_or_incorrect_profile_cannot_pass(self):
        with patch.object(prepare, "run", return_value=""):
            with self.assertRaisesRegex(SystemExit, "lacks expected owners"):
                prepare.verify_content_boundary(self.plan, {})
        with self.assertRaisesRegex(SystemExit, "exact Content profile"):
            prepare.verify_content_boundary(dict(self.plan, installer_cli_features=["digital-case"]), {})


if __name__ == "__main__":
    unittest.main()
