"""Positive and negative proofs for the public SDK trigger contract."""

import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "verify" / "verify-test-utils-public-triggers.py"
SPEC = importlib.util.spec_from_file_location("public_sdk_triggers", SCRIPT)
triggers = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(triggers)


def workflow(paths):
    return (
        "on:\n  push:\n    branches: [main]\n    paths:\n"
        + "".join(f'      - "{path}"\n' for path in sorted(paths))
        + "  workflow_dispatch:\n"
    )


class PublicSdkTriggerTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.local = self.root / "local-sdk"
        self.git = self.root / "git-cache" / "sdk"
        self.foundation = "crates/libs/public-contract"
        self.locale = "crates/utils/locale-patch"
        self.optional = "crates/libs/optional-contract"

    def graph(self, sdk, packages):
        return {"packages": [
            {
                "name": "rustok-test-utils",
                "manifest_path": str(sdk / triggers.UTILITY / "Cargo.toml"),
            },
            *(
                {"name": Path(p).name, "manifest_path": str(sdk / p / "Cargo.toml")}
                for p in packages
            ),
            {
                "name": "independent-consumer",
                "manifest_path": str(self.root / "consumer" / "Cargo.toml"),
            },
            {
                "name": "registry-crate",
                "manifest_path": str(self.root / "registry" / "registry-crate" / "Cargo.toml"),
            },
        ]}

    def profiles(self):
        return [
            self.graph(self.local, [self.foundation, self.locale]),
            self.graph(self.git, [self.foundation, self.locale, self.optional]),
        ]

    def paths(self):
        return triggers.REQUIRED_INPUTS | {
            f"{p}/**" for p in (self.foundation, self.locale, self.optional)
        }

    def test_union_covers_path_and_git_profiles_without_consumer_or_registry(self):
        self.assertEqual(triggers.verify(workflow(self.paths()), self.profiles()), self.paths())

    def test_missing_optional_or_locale_directory_is_rejected(self):
        for missing in (f"{self.optional}/**", f"{self.locale}/**"):
            with self.subTest(missing=missing):
                with self.assertRaisesRegex(ValueError, "missing SDK trigger paths"):
                    triggers.verify(workflow(self.paths() - {missing}), self.profiles())

    def test_missing_workspace_or_contract_input_is_rejected(self):
        for missing in ("Cargo.lock", "rust-toolchain.toml", f"{triggers.UTILITY}/CRATE_API.md"):
            with self.subTest(missing=missing):
                with self.assertRaisesRegex(ValueError, "missing SDK trigger paths"):
                    triggers.verify(workflow(self.paths() - {missing}), self.profiles())

    def test_unrelated_owner_and_evidence_paths_are_rejected(self):
        for extra in ("crates/modules/**", f"{triggers.UTILITY}/docs/**"):
            with self.subTest(extra=extra):
                with self.assertRaisesRegex(ValueError, "unjustified trigger paths"):
                    triggers.verify(workflow(self.paths() | {extra}), self.profiles())

    def test_unknown_negative_filter_or_wrong_branch_is_rejected(self):
        for invalid in (
            workflow(self.paths()).replace('      - "Cargo.lock"', '      - "!Cargo.lock"'),
            workflow(self.paths()).replace("branches: [main]", "branches: [dev]"),
        ):
            with self.assertRaises(ValueError):
                triggers.verify(invalid, self.profiles())

    def test_absent_or_ambiguous_utility_is_rejected(self):
        graph = self.graph(self.local, [self.foundation])
        graph["packages"].append(graph["packages"][0])
        for invalid in ([], [graph], [{"packages": []}]):
            with self.assertRaises(ValueError):
                triggers.required_paths(invalid)


if __name__ == "__main__":
    unittest.main()
