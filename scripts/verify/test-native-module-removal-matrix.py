#!/usr/bin/env python3
"""Fast fixture tests for the native package audit (no Cargo invocation)."""

import runpy
import subprocess
import tomllib
import unittest
from pathlib import Path
from unittest.mock import patch

AUDIT = runpy.run_path(str(Path(__file__).with_name("verify-native-module-removal-matrix.py")))


class RemovalMatrixTests(unittest.TestCase):
    def setUp(self):
        self.baseline = AUDIT["MANIFEST"].read_text()
        self.manifest = tomllib.loads(self.baseline)
        self.dependencies, _ = AUDIT["catalog_contract"](self.manifest)

    def test_blog_and_forum_keep_taxonomy_and_remove_automatic_dependents(self):
        for pilot, expected in (("blog", {"blog", "ai_blog_connector"}), ("forum", {"forum"})):
            removed = AUDIT["removal_closure"](pilot, self.dependencies)
            self.assertEqual(removed, expected)
            snapshot = AUDIT["removal_snapshot"](self.baseline, self.manifest, removed)
            parsed = tomllib.loads(snapshot)
            self.assertNotIn(pilot, parsed["modules"])
            self.assertIn("taxonomy", parsed["modules"])
        self.assertTrue({"blog", "forum"} <= AUDIT["removal_closure"]("taxonomy", self.dependencies))

    def test_flex_and_default_product_corequisites_expand_the_test_fixture(self):
        self.assertEqual(AUDIT["removal_closure"]("flex", self.dependencies), {"docs", "flex"})
        self.assertTrue(
            {"product", "commerce", "pricing", "inventory"}
            <= AUDIT["removal_closure"]("pricing", self.dependencies)
        )

    def test_media_fixture_removes_real_dependents_but_preserves_other_connectors(self):
        removed = AUDIT["removal_closure"]("media", self.dependencies)
        self.assertEqual(removed, {"media", "profiles", "forum", "ai_media_connector"})
        snapshot = AUDIT["removal_snapshot"](self.baseline, self.manifest, removed)
        parsed = tomllib.loads(snapshot)
        for slug in removed:
            self.assertNotIn(slug, parsed["modules"])
            self.assertNotIn(slug, parsed["settings"]["default_enabled"])
        for slug in ("ai", "ai_blog_connector", "ai_order_connector", "ai_product_connector"):
            self.assertIn(slug, parsed["modules"])

    def test_tree_parsing_unions_features_and_preserves_featureless_packages(self):
        graph = AUDIT["parse_cargo_graph"](
            "rustok-media v0.1.0 (test)\tmigrations\n"
            "rustok-media v0.1.0 (test)\tdefault,migrations,server (*)\n"
            "rustok-customer v0.1.0 (test)\t\n"
            "rustok-customer v0.1.0 (test)\t (*)\n"
            "[build-dependencies]\n"
        )
        self.assertEqual(graph["rustok-media"], {"default", "migrations", "server"})
        self.assertEqual(graph["rustok-customer"], set())
        with self.assertRaisesRegex(ValueError, "feature column"):
            AUDIT["parse_cargo_graph"]("rustok-media v0.1.0 (test)\n")

    def test_only_exact_schema_feature_is_not_a_runtime(self):
        graph = {"server": {"schema": {"migrations"}, "runtime": {"migrations", "server"},
                           "unknown": {"migrations", "other"}, "plain": set()},
                 "admin": {"schema": {"migrations"}}}
        classify = AUDIT["package_selection"]
        self.assertEqual(classify(graph, "server", "schema"), "schema-only")
        for scope, package in (("server", "runtime"), ("server", "unknown"),
                               ("server", "plain"), ("admin", "schema")):
            self.assertEqual(classify(graph, scope, package), "linked")
        self.assertEqual(classify(graph, "server", "missing"), "absent")

    def test_comparison_flags_shared_ui_and_unexpectedly_activated_connector(self):
        expected = [("server", "rustok-media"), ("admin", "rustok-media-admin"),
                    ("server", "rustok-ai-media-connector")]
        full = {"server": {"rustok-media": {"default", "migrations", "server"},
                           "rustok-ai-media-connector": set()},
                "admin": {"rustok-media-admin": {"ssr"}}}
        after = {"server": {"rustok-media": {"migrations"}},
                 "admin": {"rustok-media-admin": {"ssr"}}}
        compare = AUDIT["compare_packages"]
        outcome = compare(full, after, expected)
        self.assertEqual(outcome["result"], "partially-sliced")
        self.assertEqual(outcome["schema_only_packages"], "server:rustok-media")
        self.assertEqual(outcome["retained_packages"], "admin:rustok-media-admin")
        self.assertEqual(compare(full, after, expected[::2])["result"], "fully-sliced")

        del full["server"]["rustok-ai-media-connector"]
        after["server"]["rustok-ai-media-connector"] = set()
        outcome = compare(full, after, expected)
        self.assertEqual(outcome["result"], "unexpectedly-linked")
        self.assertEqual(outcome["unexpectedly_linked_packages"], "server:rustok-ai-media-connector")

    def test_only_selector_composition_mismatch_becomes_a_reportable_blocker(self):
        run = AUDIT["server_features"]
        mismatch = subprocess.CompletedProcess(
            [], 1, "", 'Error: "Native release features include modules absent from composition: order"\n'
        )
        with patch.object(subprocess, "run", return_value=mismatch):
            with self.assertRaisesRegex(AUDIT["SelectionRejected"], "^order$"):
                run("selector", "fixture.toml")
        failure = subprocess.CompletedProcess([], 101, "", "unexpected selector failure")
        with patch.object(subprocess, "run", return_value=failure):
            with self.assertRaises(subprocess.CalledProcessError):
                run("selector", "fixture.toml")


if __name__ == "__main__":
    unittest.main()
