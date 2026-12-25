"""FBA inventory must track generated owners without claiming execution."""

import tempfile
import unittest
from pathlib import Path

from scripts.architecture_dependency_guard import (
    ROOT, check_content_richtext_boundary, check_contract_table, check_test_utils_boundary, contract_inventory,
)


class FbaContractInventoryTests(unittest.TestCase):
    def setUp(self):
        # Keep disposable source fixture directories strictly in the main target.
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        self.scratch = tempfile.TemporaryDirectory(prefix="fba-inventory-test-", dir=target)
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name).resolve()
        self.metadata = {"packages": [], "workspace_members": []}

    def package(self, folder, name):
        folder.mkdir(parents=True, exist_ok=True)
        manifest = folder / "Cargo.toml"
        manifest.write_text(f'[package]\nname = "{name}"\n')
        package = {"id": name, "name": name, "manifest_path": str(manifest), "dependencies": []}
        self.metadata["packages"].append(package)
        self.metadata["workspace_members"].append(name)
        return package

    def owner(self, slug, *, ports=False, folder=None):
        folder = self.root / "crates/modules" / (folder or slug)
        owner = self.package(folder, f"rustok-{folder.name}")
        (folder / "rustok-module.toml").write_text(f'[module]\nslug = "{slug}"\n')
        contract = self.package(folder / "ports", owner["name"] + "-ports") if ports else None
        return owner, contract

    def dependency(self, consumer, provider, *, kind=None, optional=False, target=None, renamed=None):
        consumer["dependencies"].append({
            "name": provider["name"], "path": str(Path(provider["manifest_path"]).parent),
            "kind": kind, "optional": optional, "target": target, "rename": renamed,
        })

    def profile(self, filename, slug, owner, *, required=False):
        path = Path(owner["manifest_path"]).parent.relative_to(self.root).as_posix()
        with (self.root / filename).open("a") as stream:
            stream.write(f'[modules.{slug}]\ncrate = "{owner["name"]}"\nsource = "path"\n'
                         f'path = "{path}"\nrequired = {str(required).lower()}\n')

    def test_generated_owner_appears_and_edges_are_deduplicated_by_package_kind(self):
        owner, ports = self.owner("provider", ports=True)
        consumer, _ = self.owner("generated")
        hidden, _ = self.owner("unselected")
        self.profile("modules.toml", "provider", owner, required=True)
        self.profile("modules.toml", "generated", consumer)
        self.dependency(consumer, owner, optional=True)
        self.dependency(consumer, owner, kind="build", target='cfg(unix)')
        self.dependency(consumer, ports, renamed="renamed-contract")
        self.dependency(consumer, hidden, kind="dev")
        self.dependency(owner, ports)  # self-contract is not a cross-owner import
        result = contract_inventory(self.metadata, self.root)
        self.assertEqual(result["summary"]["total"], {
            "owners": 3, "with_ports": 1, "package_requirements": 0,
            "ports_imports": 1, "runtime_imports": 1,
        })
        rows = {row["slug"]: row for row in result["owners"]}
        self.assertEqual(rows["generated"]["ports_imports"], ["provider"])
        self.assertEqual(rows["generated"]["runtime_imports"], ["provider"])
        self.assertEqual(len(rows["generated"]["edges"]), 3)
        self.assertEqual(rows["generated"]["scope"], "stock_optional")
        self.assertEqual(rows["provider"]["scope"], "stock_core")
        self.assertEqual(rows["unselected"]["scope"], "unselected")

    def test_live_table_rejects_stale_dependencies_totals_and_missing_rows(self):
        provider, ports = self.owner("provider", ports=True)
        consumer, _ = self.owner("consumer")
        self.owner("workflow", ports=True)  # deliberately separate review scope
        self.profile("modules.toml", "provider", provider, required=True)
        self.profile("modules.toml", "consumer", consumer)
        self.dependency(consumer, ports)
        inventory = contract_inventory(self.metadata, self.root)
        table = """### Public contract migration by module
| Stock Core | 1 | 1 | 0 | 0 | 0 |
| Stock Optional | 1 | 0 | 0 | 1 | 0 |
| Additional profile owners | 0 | 0 | 0 | 0 | 0 |
| Outside reviewed profiles | 0 | 0 | 0 | 0 | 0 |
| **Total** | **2** | **1** | **0** | **1** | **0** |
| [`provider`](owner) [ports](../../crates/modules/provider/ports/Cargo.toml) | example | — | — | Pass | Review | check |
| [`consumer`](owner) | example | — | **P** provider | No package | Review | check |
| [`workflow`](owner) | historical | — | **R** tenant | Excluded (historical) | Review | separate |
### Baseline matrix
"""
        self.assertEqual(check_contract_table(inventory, table), [])
        self.assertTrue(any("Stale imports: consumer" in error for error in check_contract_table(inventory, table.replace("**P** provider", "**R** provider"))))
        self.assertTrue(any("Stale scope totals" in error for error in check_contract_table(inventory, table.replace("**2**", "**3**", 1))))
        self.assertTrue(any("Missing owner row: consumer" in error for error in check_contract_table(inventory, table.replace("[`consumer`]", "[`unknown`]"))))

        # A global inventory can account for the separately maintained owner,
        # while still omitting it from the reviewed row-by-row scope.
        full = table.replace(
            "| Outside reviewed profiles | 0 | 0 | 0 | 0 | 0 |",
            "| Outside reviewed profiles | 1 | 1 | 0 | 0 | 0 |",
        ).replace(
            "| **Total** | **2** | **1** | **0** | **1** | **0** |",
            "| **Total** | **3** | **2** | **0** | **1** | **0** |",
        )
        self.assertEqual(check_contract_table(inventory, full), [])
        self.assertTrue(any("Stale imports: consumer" in error for error in check_contract_table(
            inventory, full.replace("**P** provider", "**R** provider")
        )))
        self.assertTrue(any("Stale scope totals" in error for error in check_contract_table(
            inventory, full.replace("| Outside reviewed profiles | 1 | 1", "| Outside reviewed profiles | 0 | 0")
        )))

    def test_content_richtext_support_package_is_pure(self):
        content, _ = self.owner("content")
        policy = self.package(self.root / "crates/modules/content/richtext", "rustok-content-richtext")
        api = self.package(self.root / "crates/libs/api", "rustok-api")
        self.dependency(policy, api)
        errors = []
        check_content_richtext_boundary(self.metadata, errors)
        self.assertEqual(errors, [])

        self.dependency(policy, content, optional=True)
        policy["dependencies"][0]["features"] = ["runtime"]
        errors = []
        check_content_richtext_boundary(self.metadata, errors)
        self.assertEqual(len(errors), 2)
        self.assertIn("runtime features", errors[0])
        self.assertIn("non-policy dependency", errors[1])

    def test_test_utils_foundation_rejects_direct_transitive_and_runtime_edges(self):
        utility = self.package(self.root / "crates/utils/rustok-test-utils", "rustok-test-utils")
        core = self.package(self.root / "crates/libs/rustok-core", "rustok-core")
        owner, ports = self.owner("example", ports=True)
        consumer, _ = self.owner("consumer")
        self.dependency(utility, core)
        self.dependency(core, ports)
        self.dependency(core, owner, kind="dev")  # transitive dev edges are not linked
        self.dependency(consumer, utility, kind="dev")
        errors = []
        check_test_utils_boundary(self.metadata, errors, self.root)
        self.assertEqual(errors, [])
        self.dependency(core, owner, optional=True, target="cfg(unix)", renamed="adapter")
        self.dependency(utility, owner, kind="dev", renamed="fixture")
        self.dependency(consumer, utility, kind="build", renamed="test_support")
        errors = []
        check_test_utils_boundary(self.metadata, errors, self.root)
        self.assertTrue(any("non-foundation dependency" in err for err in errors))
        self.assertTrue(any("module implementation" in err for err in errors))
        self.assertTrue(any("outside dev-dependencies" in err for err in errors))
        utility["dependencies"].pop()
        errors = []
        check_test_utils_boundary(self.metadata, errors, self.root)
        self.assertTrue(any("rustok-core -> rustok-example" in err for err in errors))

    def test_public_test_utils_default_features_are_strict(self):
        utility = self.package(self.root / "crates/utils/rustok-test-utils", "rustok-test-utils")
        utility["features"] = {"default": [], "test-transport-fallback": ["rustok-core/test-transport-fallback"]}
        errors = []
        check_test_utils_boundary(self.metadata, errors, self.root)
        self.assertEqual(errors, [])
        for default in (["test-transport-fallback"], ["alias"]):
            utility["features"]["default"] = default
            errors = []
            check_test_utils_boundary(self.metadata, errors, self.root)
            self.assertEqual(len(errors), 1)
            self.assertIn("empty default feature set", errors[0])

    def test_duplicate_slugs_and_missing_workspace_ports_are_refused(self):
        self.owner("same")
        self.owner("same", folder="different")
        with self.assertRaisesRegex(ValueError, "Duplicate native module slug"):
            contract_inventory(self.metadata, self.root)
        (self.root / "crates/modules/different/rustok-module.toml").unlink()
        _, ports = self.owner("other", ports=True)
        self.metadata["workspace_members"].remove(ports["id"])
        with self.assertRaisesRegex(ValueError, "missing from the workspace"):
            contract_inventory(self.metadata, self.root)

    def test_profile_identity_and_external_dependency_are_not_silently_matched(self):
        provider, _ = self.owner("provider")
        consumer, _ = self.owner("consumer")
        self.profile("modules.toml", "wrong-slug", provider)
        with self.assertRaisesRegex(ValueError, "Unmatched native owner"):
            contract_inventory(self.metadata, self.root)
        (self.root / "modules.toml").unlink()
        self.profile("modules.toml", "provider", provider)
        self.dependency(consumer, provider)
        consumer["dependencies"][0]["path"] = str(self.root / "foreign")
        with self.assertRaisesRegex(ValueError, "Unmatched dependency"):
            contract_inventory(self.metadata, self.root)


if __name__ == "__main__":
    unittest.main()
