"""Independent plan and check evidence refusal tests."""

import copy
import importlib.util
import io
import json
from pathlib import Path
import unittest

SPEC = importlib.util.spec_from_file_location(
    "blog_check", Path(__file__).with_name("verify-blog-package-check.py")
)
blog = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(blog)

TARGETS = ["rustok-blog", "rustok-blog-admin", "rustok-blog-storefront"]


def plan():
    commands = [{"argv": ["cargo", "run", "--", "module", "validate", "blog"]}]
    commands.extend({"argv": ["cargo", "check", "-p", package]} for package in TARGETS)
    commands.append({"argv": ["cargo", "test", "-p", "rustok-blog", "--lib"]})
    return {
        "slug": "blog",
        "commands": commands,
        "scope": {
            "selected_owners": [{"slug": slug} for slug in sorted(blog.OWNERS)],
            "cargo_targets": [{"package": package} for package in TARGETS],
            "starts_host": False,
            "starts_services": False,
            "explicit_wasm_target": False,
        },
        "cargo_graphs": [{
            "command_index": index,
            "package": package,
            "dependency_edges": "normal,build",
            "packages": [{"package": package}, {"package": "fixture-dependency"}],
            "unique_package_instances": 2,
            "feature_variants": 2,
        } for index, package in enumerate(TARGETS, 1)],
    }


def artifact(package_id, target, *, fresh=False, test_profile=False):
    return {
        "reason": "compiler-artifact",
        "package_id": package_id,
        "target": {"name": target, "kind": ["lib"]},
        "profile": {"test": test_profile},
        "features": [],
        "fresh": fresh,
        "executable": None,
    }


def stream(events):
    return io.StringIO("\n".join(json.dumps(event) for event in [
        *events, {"reason": "build-finished", "success": True}
    ]))


class BlogCheckTests(unittest.TestCase):
    def test_selects_only_the_reviewed_checks(self):
        for package in TARGETS:
            command, graph = blog.validate_plan(plan(), package)
            self.assertEqual(command, ["cargo", "check", "-p", package])
            self.assertEqual(graph["package"], package)
        with self.assertRaises(RuntimeError):
            blog.validate_plan(plan(), "rustok-server")

    def test_refuses_scope_command_and_sibling_leaks(self):
        transformations = [
            lambda p: p["scope"].update(starts_host=True),
            lambda p: p["commands"][1]["argv"].append("--all-features"),
            lambda p: p["cargo_graphs"][0].update(dependency_edges="normal,build,dev"),
            lambda p: p["cargo_graphs"][0]["packages"].append({"package": "rustok-blog-admin"}),
            lambda p: p["cargo_graphs"][0]["packages"].append({"package": "rustok-distribution"}),
        ]
        for transform in transformations:
            changed = copy.deepcopy(plan())
            transform(changed)
            with self.assertRaises(RuntimeError):
                blog.validate_plan(changed, "rustok-blog")

    def test_requires_selected_nonfresh_check_and_no_test_or_foreign_ui(self):
        root = artifact("blog#1", "rustok_blog")
        dependency = artifact("dep#1", "dep")
        report = blog.check_summary(stream([root, dependency]), "blog#1", "rustok-blog", {"admin#1"})
        self.assertEqual(report["observed_package_ids"], 2)
        self.assertEqual(report["nonfresh_artifact_records"], 2)
        for invalid in [
            [dependency],
            [artifact("blog#1", "rustok_blog", fresh=True)],
            [root, artifact("admin#1", "rustok_blog_admin")],
            [root, artifact("dep#1", "dep", test_profile=True)],
        ]:
            with self.assertRaises(RuntimeError):
                blog.check_summary(stream(invalid), "blog#1", "rustok-blog", {"admin#1"})


if __name__ == "__main__":
    unittest.main()
