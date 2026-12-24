from __future__ import annotations

import json
import pathlib
import subprocess
import sys
import tempfile
import unittest


SCRIPT = pathlib.Path(__file__).resolve().with_name("discover-cargo-lockfiles.py")


class CargoLockfileDiscoveryTests(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        self.git("init", "-q")

    def git(self, *arguments: str) -> None:
        subprocess.run(["git", "-C", str(self.root), *arguments], check=True)

    def file(self, relative: str, *, tracked: bool = True) -> pathlib.Path:
        path = self.root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("", encoding="utf-8")
        if tracked:
            self.git("add", "--", relative)
        return path

    def workspace(self, directory: str, *, tracked: bool = True) -> None:
        self.file(f"{directory}/Cargo.toml", tracked=tracked)
        self.file(f"{directory}/Cargo.lock", tracked=tracked)

    def discover(self) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(self.root)],
            text=True,
            capture_output=True,
            check=False,
        )

    def test_all_tracked_roots_in_stable_order(self) -> None:
        for root in ('crates/z/deep', '.', 'apps/with space and "quote"'):
            self.workspace(root)
        self.workspace("untracked", tracked=False)
        self.file("prefixCargo.lock")
        self.file("manifest-only/Cargo.toml")
        result = self.discover()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(
            json.loads(result.stdout),
            [".", 'apps/with space and "quote"', "crates/z/deep"],
        )

    def test_empty_inventory_fails(self) -> None:
        self.workspace(".", tracked=False)
        result = self.discover()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("No tracked Cargo.lock files", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_untracked_manifest_fails_the_entire_inventory(self) -> None:
        self.workspace(".")
        self.file("nested/Cargo.lock")
        self.file("nested/Cargo.toml", tracked=False)
        result = self.discover()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Missing tracked Cargo.toml for nested/Cargo.lock", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_root_config_is_allowed_but_unregistered_standalone_config_fails(self) -> None:
        self.workspace(".")
        self.workspace("nested")
        self.file(".cargo/audit.toml")
        self.assertEqual(self.discover().returncode, 0)
        self.file("nested/.cargo/audit.toml")
        result = self.discover()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Standalone audit configuration is not governed", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_missing_tracked_file_fails(self) -> None:
        self.workspace(".")
        (self.root / "Cargo.lock").unlink()
        result = self.discover()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Expected regular non-symlink file: Cargo.lock", result.stderr)

    def test_lockfile_symlink_is_not_admitted(self) -> None:
        target = self.file("other.lock")
        self.file("Cargo.toml")
        (self.root / "Cargo.lock").symlink_to(target)
        self.git("add", "Cargo.lock")
        result = self.discover()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Expected regular non-symlink file: Cargo.lock", result.stderr)

    def test_manifest_symlink_is_not_admitted(self) -> None:
        target = self.file("other.toml")
        (self.root / "Cargo.toml").symlink_to(target)
        self.git("add", "Cargo.toml")
        self.file("Cargo.lock")
        result = self.discover()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Expected regular non-symlink file: Cargo.toml", result.stderr)


if __name__ == "__main__":
    unittest.main()
