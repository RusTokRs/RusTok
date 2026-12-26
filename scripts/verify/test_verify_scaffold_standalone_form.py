"""Focused verification of the standalone-form runner's lock-bound dependency selection."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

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
            if name == "@playwright/test":
                (path / "cli.js").touch()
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


    def test_hydrated_fba_profile_installs_only_its_named_fixture(self):
        config = live.install_fixture(self.app, self.deps, "hydrated-fba-admin")
        self.assertEqual(config, "playwright.scaffold-hydrated-fba-admin.config.ts")
        self.assertTrue((self.app / config).is_file())
        self.assertTrue((self.app / "tests/scaffold-matrix/live-hydrated-fba-admin.spec.ts").is_file())
        self.assertFalse((self.app / "node_modules/next").exists())


class HydratedFbaComposition(unittest.TestCase):
    def setUp(self):
        self.work = tempfile.TemporaryDirectory()
        self.addCleanup(self.work.cleanup)
        self.workspace = Path(self.work.name)
        self.manifest = self.workspace / "modules.toml"
        self.owner = self.workspace / "crates/modules" / live.OWNER
        (self.owner / "ports").mkdir(parents=True)
        (self.owner / "ports/Cargo.toml").touch()
        (self.owner / "admin/src/transport").mkdir(parents=True)
        (self.owner / "admin/src/transport/form.rs").write_text("idempotency_key: Uuid")
        self.write_manifest()

    def write_manifest(self, embed_admin=True, embed_storefront=False, content=True, extra=False):
        self.manifest.write_text(
            "[build.server]\n"
            f"embed_admin = {str(embed_admin).lower()}\n"
            f"embed_storefront = {str(embed_storefront).lower()}\n"
            "[modules.auth]\nrequired = true\n"
            f"[modules.{live.SLUG}]\nrequired = false\n"
            + ("[modules.content]\nrequired = false\n" if content else "")
            + ("[modules.blog]\nrequired = false\n" if extra else "")
        )

    def validate(self, profile="hydrated-fba-admin", standalone=None):
        live.validate_composition(self.workspace, self.manifest, profile, standalone)

    def test_requires_exact_embedded_fba_composition(self):
        self.validate()
        for settings in ({"embed_admin": False}, {"embed_storefront": True},
                         {"content": False}, {"extra": True}):
            with self.subTest(settings=settings):
                self.write_manifest(**settings)
                with self.assertRaises(ValueError):
                    self.validate()
        self.write_manifest()
        with self.assertRaisesRegex(ValueError, "Select only"):
            self.validate(standalone=Path("standalone"))
        (self.owner / "ports/Cargo.toml").unlink()
        with self.assertRaisesRegex(ValueError, "wired FBA"):
            self.validate()

    def test_independent_fba_profiles_still_reject_embedded_hosts(self):
        self.write_manifest(embed_admin=True, content=False)
        for profile, standalone in (("next-fba-admin", None), ("standalone-form", Path("standalone"))):
            with self.subTest(profile=profile):
                with self.assertRaisesRegex(ValueError, "selected Admin mount"):
                    self.validate(profile, standalone)
        self.write_manifest(embed_admin=False, content=False)
        self.validate("next-fba-admin")
        self.validate("standalone-form", Path("standalone"))


class HydratedFbaEffects(unittest.TestCase):
    def test_accepts_only_the_four_completed_receipts_and_two_facts(self):
        effects = {"receipts": 4, "completed": 4, "keys": 4,
                   "operations": ["create", "save_title", "set_publication", "set_publication"],
                   "facts": [3, 4], "subjects": 1}
        with patch.object(live, "run", return_value=json.dumps(effects)) as sql:
            live.verify_hydrated_fba_effects(Path("/fixture/pg"), {}, 1234)
            self.assertIn("owner_operation_receipts", sql.call_args.args[-1])
            self.assertIn("index.localized_record.refresh_requested", sql.call_args.args[-1])
        # A duplicate effect or a missing completed receipt must fail at
        # this witness independently of the Playwright UI result.
        for mismatch in ({"receipts": 5}, {"completed": 3}, {"keys": 3},
                         {"facts": [3, 3, 4]}, {"facts": [4]}, {"subjects": 2}):
            with self.subTest(mismatch=mismatch), patch.object(
                live, "run", return_value=json.dumps({**effects, **mismatch})
            ):
                with self.assertRaisesRegex(RuntimeError, "durable effects mismatch"):
                    live.verify_hydrated_fba_effects(Path("/fixture/pg"), {}, 1234)


if __name__ == "__main__":
    unittest.main()
