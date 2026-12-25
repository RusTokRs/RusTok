"""Independent parser/refusal tests for the isolated build-cost fixture."""

import copy
import importlib.util
import io
import json
from pathlib import Path
import unittest

SPEC = importlib.util.spec_from_file_location(
    "measure_isolated_cargo", Path(__file__).with_name("measure-isolated-cargo.py")
)
measure = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(measure)


class BuildCostTests(unittest.TestCase):
    def plan(self):
        return {
            "unit_case": measure.CASE,
            "commands": [{"argv": list(measure.EXPECTED)}],
            "scope": {
                "selected_owners": [{"slug": "accounting"}],
                "cargo_targets": [{"package": measure.PACKAGE}],
                "starts_host": False,
                "starts_services": False,
            },
            "cargo_graphs": [{
                "command_index": 0,
                "package": measure.PACKAGE,
                "dependency_edges": "normal,build,dev",
                "packages": [{"package": measure.PACKAGE}, {"package": "foundation"}],
                "unique_package_instances": 2,
                "feature_variants": 3,
            }],
        }

    def test_refuses_nonexact_or_platform_plan(self):
        plan = self.plan()
        self.assertEqual(measure.validate_plan(plan), plan["cargo_graphs"][0])
        transformations = [
            lambda plan: plan["commands"][0]["argv"].pop(),
            lambda plan: plan["commands"].append({"argv": list(measure.EXPECTED)}),
            lambda plan: plan["scope"].update(starts_host=True),
            lambda plan: plan["cargo_graphs"][0]["packages"].append({"package": "rustok-server"}),
        ]
        for transform in transformations:
            changed = copy.deepcopy(plan)
            transform(changed)
            with self.assertRaises(RuntimeError):
                measure.validate_plan(changed)

    @staticmethod
    def artifact(package_id, name, *, fresh, test_profile=False, features=()):
        return {
            "reason": "compiler-artifact",
            "package_id": package_id,
            "target": {"name": name, "kind": ["lib"]},
            "profile": {"test": test_profile},
            "fresh": fresh,
            "features": list(features),
            "executable": "fixture-test" if test_profile else None,
        }

    def events(self):
        return [
            self.artifact("dep#1", "dep", fresh=True, features=["a"]),
            self.artifact("dep#1", "dep", fresh=False, features=["a", "b"]),
            self.artifact("owner#1", "rustok_accounting", fresh=False, test_profile=True),
            {"reason": "build-finished", "success": True},
        ]

    @staticmethod
    def stream(events, *, result="test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 39 filtered out; finished in 0.00s"):
        return io.StringIO("\n".join([
            *[json.dumps(event) for event in events],
            "running 1 test",
            f"test {measure.CASE} ... ok",
            result,
        ]))

    def test_counts_units_packages_features_and_freshness_separately(self):
        report = measure.artifact_summary(self.stream(self.events()), "owner#1", {"forbidden#1"})
        self.assertEqual(report["artifact_records"], 3)
        self.assertEqual(report["fresh_artifact_records"], 1)
        self.assertEqual(report["nonfresh_artifact_records"], 2)
        self.assertEqual(report["observed_package_ids"], 2)
        self.assertEqual(report["observed_package_feature_variants"], 3)
        self.assertEqual(report["nonfresh_package_ids"], 2)
        self.assertFalse(report["owner_test_artifact_fresh"])

    def test_refuses_forbidden_or_unverified_artifact_and_test_results(self):
        for extra in [
            self.artifact("forbidden#1", "renamed", fresh=True),
            self.artifact("other#1", "rustok_server", fresh=False),
            self.artifact("owner#1", "rustok_accounting", fresh=True, test_profile=True),
        ]:
            with self.assertRaises(RuntimeError):
                measure.artifact_summary(self.stream([extra, *self.events()]), "owner#1", {"forbidden#1"})
        with self.assertRaises(RuntimeError):
            measure.artifact_summary(self.stream(self.events()[:-1]), "owner#1", set())
        with self.assertRaises(RuntimeError):
            measure.artifact_summary(
                self.stream(self.events(), result="test result: ok. 0 passed; 0 failed; 0 ignored;"),
                "owner#1", set(),
            )


if __name__ == "__main__":
    unittest.main()
