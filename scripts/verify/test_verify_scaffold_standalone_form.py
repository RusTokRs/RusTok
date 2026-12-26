"""Focused verification of the standalone-form runner's lock-bound dependency selection."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location(
    "scaffold_live", Path(__file__).with_name("verify-scaffold-live-storefront.py")
)
live = importlib.util.module_from_spec(spec)
spec.loader.exec_module(live)


class StandaloneBrowserDependencies(unittest.TestCase):
    def setUp(self):
        self.work = tempfile.TemporaryDirectory()
        self.addCleanup(self.work.cleanup)
        root = Path(self.work.name)
        self.app, self.deps = root / "app", root / "deps"
        self.app.mkdir()
        self.deps.mkdir()
        packages = {}
        for name in (*live.PLAYWRIGHT_PACKAGES, "next"):
            path = self.deps / name
            path.mkdir(parents=True)
            (path / "package.json").write_text(json.dumps({"name": name, "version": "1.0.0"}))
            packages[f"node_modules/{name}"] = {"version": "1.0.0", "integrity": "fixture"}
        (self.app / "package-lock.json").write_text(json.dumps({"packages": packages}))

    def test_copies_only_locked_browser_runner(self):
        modules = live.install_standalone_playwright(self.app, self.deps)
        self.assertTrue(all((modules / name / "package.json").is_file() for name in live.PLAYWRIGHT_PACKAGES))
        self.assertFalse((modules / "next").exists())
        self.assertEqual(live.install_standalone_playwright(self.app, self.deps), modules)

    def test_rejects_drift_before_copying(self):
        (self.deps / "playwright-core/package.json").write_text(json.dumps({"name": "playwright-core", "version": "2.0.0"}))
        with self.assertRaisesRegex(ValueError, "does not match lockfile"):
            live.install_standalone_playwright(self.app, self.deps)
        self.assertFalse((self.app / "node_modules").exists())


if __name__ == "__main__":
    unittest.main()
