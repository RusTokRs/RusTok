#!/usr/bin/env python3
import copy
import importlib.util
import json
from pathlib import Path
import unittest

SCRIPT = Path(__file__).with_name("generated-api-selection.py")
SPEC = importlib.util.spec_from_file_location("generated_api_selection", SCRIPT)
M = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(M)


class AffectedSelection(unittest.TestCase):
    def ids(self, *paths):
        return [job["id"] for job in M.plan_for(paths)["selected"]]

    def test_template_and_owner_adapter_select_only_reviewed_profiles(self):
        self.assertEqual(self.ids("xtask/src/scaffold/persistence/tests/rest.rs.in"), list(M.NATIVE))
        self.assertEqual(self.ids("crates/modules/rustok-blog/src/graphql/mutation.rs"), list(M.BLOG))
        self.assertEqual(self.ids("crates/modules/rustok-blog/tests/post_creation.rs"), [M.CREATE])
        self.assertEqual(self.ids("crates/modules/rustok-blog/tests/post_creation_postgres.rs"), [M.BLOG_PG])
        self.assertEqual(self.ids("crates/modules/rustok-blog/tests/post_edit_transport.rs"), [M.EDIT])

    def test_utility_and_shared_planner_select_known_cases(self):
        for path in ["crates/utils/rustok-test-utils/src/response.rs", "xtask/src/module_api_tests.rs", "Cargo.lock"]:
            expected = M.ALL if path.startswith(M.UTILITY) else M.OPERATIONS
            self.assertEqual(self.ids(path, path), list(expected))
        self.assertEqual(self.ids("xtask/src/scaffold/fba/admin_api_tests.rs.in"), [M.FBA])
        for job in M.plan_for(["crates/utils/rustok-test-utils/src/response.rs"])["selected"]:
            self.assertFalse(job["starts_platform_host"])
            self.assertFalse(job["starts_ui_host"])
            if "commands" in job:
                self.assertTrue(all(command[-1] == "--exact" and "--workspace" not in command for command in job["commands"]))
            else:
                self.assertNotIn("--workspace", job["argv"])
                self.assertTrue("--generated-" in " ".join(job["argv"]) or "--operation" in job["argv"])

    def test_workflow_wiring_selects_only_reviewed_smoke_profiles(self):
        self.assertEqual(self.ids(M.WORKFLOW), [M.SQLITE, M.POSTGRES, M.FBA])
        self.assertEqual(self.ids(".github/workflows/unrelated.yml"), [])

    def test_actions_matrix_has_exact_jobs_and_only_db_jobs_provision_postgres(self):
        paths = ["crates/utils/rustok-test-utils/src/response.rs", M.WORKFLOW]
        outputs = M.github_outputs(M.plan_for(paths))
        self.assertEqual(outputs["has_jobs"], "true")
        self.assertEqual(json.loads(outputs["matrix"]), {"include": [
            {"job": job, "postgres": job in (M.POSTGRES, M.BLOG_PG)} for job in M.ALL
        ]})
        empty = M.github_outputs(M.plan_for(["README.md"]))
        self.assertEqual(empty, {"has_jobs": "false", "matrix": '{"include":[]}'})
        for change in [
            lambda plan: plan["selected"].append(copy.deepcopy(plan["selected"][0])),
            lambda plan: plan["selected"][0].update(id="unreviewed"),
            lambda plan: plan["selected"][0].update(external_services=["remote service"]),
        ]:
            plan = M.plan_for([M.WORKFLOW])
            change(plan)
            with self.assertRaises(ValueError):
                M.github_outputs(plan)

    def test_outside_scope_and_unreviewed_examples_are_explicitly_omitted(self):
        plan = M.plan_for(["apps/next-admin/package.json", "crates/modules/rustok-navigation/src/controllers.rs"])
        self.assertEqual(plan["selected"], [])
        self.assertEqual(len(plan["omitted_jobs"]), len(M.ALL))
        self.assertIn("no reviewed API-operation recipe", plan["omitted_paths"][1]["reason"])
        for path in ["../Cargo.toml", "/etc/passwd", "foo/../bar", ".", ""]:
            with self.assertRaises(ValueError):
                M.plan_for([path])


class RedactedEvidence(unittest.TestCase):
    def report(self):
        return {
            "operation": "draft", "profile": "database",
            "owner_revision_sha256": "a" * 64, "selection_sha256": "b" * 64,
            "client_host_required": False, "selected": [["parity", M.PG_CASE]],
            "plan": {"scope": {"starts_host": False, "starts_services": False},
                     "cargo_graphs": [{"unique_package_instances": 3, "packages": [{"package":"owner", "package_id_display": "/private/path"}]}]},
            "totals": {"selected":1, "passed":1, "failed":0, "missing":0, "unverified":0},
            "results": [{"case":M.PG_CASE,"check":"parity","status":"passed","observed":"one exact passing case",
                         "directional_status":"complete","directional_evidence":[
                             {"direction":"wire-comparison","status":"passed","checks":[
                                 {"phase":"compare","measure":"projection-match","expected":1,"observed":1,"status":"passed","secret":"payload"}]}],
                         "effects": [], "raw": "private-response"}],
            "secret": "postgres://password@foo/"
        }

    def test_only_safe_fields_retained(self):
        raw = self.report()
        packet = M.compact_report(raw)
        text = json.dumps(packet)
        for marker in ["private", "password", "secret", "payload"]:
            self.assertNotIn(marker, text)
        self.assertEqual(packet["results"][0]["directional_evidence"][0]["checks"][0]["observed"], 1)

    def test_refuse_false_scope_and_ambiguous_report(self):
        for mutate in [
            lambda r: r["totals"].update(passed=0),
            lambda r: r["results"].append(copy.deepcopy(r["results"][0])),
            lambda r: r["results"][0].update(case="unreviewed_case"),
            lambda r: r["plan"]["cargo_graphs"][0]["packages"].append({"package":"rustok-server"}),
            lambda r: r["results"][0].update(observed="private-token"),
            lambda r: r["results"][0]["directional_evidence"][0].update(direction="private-token"),
        ]:
            with self.subTest(mutation=mutate):
                report = self.report()
                mutate(report)
                with self.assertRaises(ValueError):
                    M.compact_report(report)

    def test_utility_and_fba_controls_require_exact_evidence(self):
        command = M.UTILITY_COMMANDS[M.RESPONSE][0]
        name = command[command.index("--") - 1]
        ok = f"test {name} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored;"
        self.assertEqual(M.utility_result(command, ok, True)["status"], "passed")
        with self.assertRaises(ValueError):
            M.utility_result(command, ok + "\n" + ok, True)
        with self.assertRaises(ValueError):
            M.fba_result("Scaffold matrix source snapshot SHA-256 " + "a"*64)

    def test_pg_packet_requires_three_controls_and_each_direction(self):
        report = self.report()
        with self.assertRaises(ValueError):
            M.generated_result(M.POSTGRES, "Scaffold matrix source snapshot SHA-256 " + "c"*64 + "\n" + json.dumps(report))


if __name__ == "__main__":
    unittest.main()
