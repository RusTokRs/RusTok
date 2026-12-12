"""Regression cases for the standalone build checks, without fetching packages."""

import runpy
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


guard = runpy.run_path(str(Path(__file__).resolve().parents[1] / "architecture_dependency_guard.py"))
check = guard["check_standalone_tools"]


class StandaloneBuildTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.lock = self.root / "Cargo.lock"
        self.lock.write_text('[[package]]\nname = "rustok-ai"\n')
        self.ai = {"name": "rustok-ai", "dependencies": []}

    def violations(self):
        errors = []
        with patch.dict(check.__globals__, ROOT=self.root):
            check({"packages": [self.ai]}, guard["load_rules"](), errors)
        return errors

    def test_dedicated_lock_does_not_leak_into_platform(self):
        nested = self.root / "standalone"
        nested.mkdir()
        (nested / "Cargo.lock").write_text('[[package]]\nname = "athanor-core"\n')
        self.assertEqual([], self.violations())
        self.lock.write_text('[[package]]\nname = "athanor-core"\n')
        self.assertIn("Cargo.lock", self.violations()[0])

    def test_optional_edge_also_breaks_isolation(self):
        self.ai["dependencies"].append({"name": "rustok-ai-athanor", "optional": True})
        self.assertIn("rustok-ai-athanor", self.violations()[0])

    def test_alias_in_an_alternate_profile(self):
        profile = self.root / "modules.example.toml"
        profile.write_text('[modules.graph]\ncrate = "rustok-ai-athanor"\n')
        self.assertIn(profile.name, self.violations()[0])


if __name__ == "__main__":
    unittest.main()
