#!/usr/bin/env python3
"""Fast fixture tests for the native package audit (no Cargo invocation)."""

import runpy
import tomllib
import unittest
from pathlib import Path

AUDIT = runpy.run_path(str(Path(__file__).with_name("verify-native-module-removal-matrix.py")))


class RemovalMatrixTests(unittest.TestCase):
    def setUp(self):
        self.baseline = AUDIT["MANIFEST"].read_text()
        self.manifest = tomllib.loads(self.baseline)
        self.dependencies, _ = AUDIT["catalog_contract"](self.manifest)

    def test_blog_and_forum_remove_alone_but_share_taxonomy(self):
        for pilot in ("blog", "forum"):
            removed = AUDIT["removal_closure"](pilot, self.dependencies)
            self.assertEqual(removed, {pilot})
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


if __name__ == "__main__":
    unittest.main()
