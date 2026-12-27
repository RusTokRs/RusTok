"""Regression tests for narrow, fail-safe Test utilities scope selection."""

import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "verify" / "select-test-utils-scope.py"
SPEC = importlib.util.spec_from_file_location("test_utils_scope", SCRIPT)
scope = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(scope)


def lock(deps=(), version="0.1.0", name="rustok-moderation"):
    items = ", ".join(f'"{dep}"' for dep in deps)
    return f'version = 4\n[[package]]\nname = "{name}"\nversion = "{version}"\ndependencies = [{items}]\n'


def manifest(extra=""):
    return '[package]\nname = "rustok-moderation"\n[dev-dependencies]\ntokio = "1"\n' + extra


def workflow(*, routed, moderation=True, command="cargo test --locked -p rustok-test-utils",
             global_env="0", paths=("Cargo.lock",), forum_moderation=True):
    header = 'on:\n  pull_request:\n    paths:\n' + "".join(
        f'      - "{path}"\n' for path in paths
    ) + f"env:\n  CARGO_INCREMENTAL: {global_env}\njobs:\n"
    jobs = []
    if routed:
        outputs = ("run_contracts", "profiles", *scope.STANDALONE.values())
        output_lines = "".join(f"      {key}: ${{{{ steps.select.outputs.{key} }}}}\n" for key in outputs)
        jobs.append("  scope:\n    name: route jobs\n    outputs:\n" + output_lines)
    for job in scope.ROUTES:
        if job == "moderation-postgres" and not moderation:
            continue
        if job == "forum-moderation-postgres" and not forum_moderation:
            continue
        routing = (
            f"    needs: scope\n{scope.route_line(job)}\n" if routed else ""
        )
        matrix = ""
        step = f"cargo test --locked -p {job}"
        if job == "contracts":
            matrix = "    strategy:\n      matrix:\n" + (
                scope.MATRIX_ROUTED if routed else scope.MATRIX_STATIC
            ) + "\n"
            step = command
        jobs.append(
            f"  {job}:\n{routing}    runs-on: ubuntu-latest\n{matrix}"
            f"    steps:\n      - run: {step}\n"
        )
    return header + "\n".join(jobs)


class ScopeTests(unittest.TestCase):
    def test_moderation_fixture_only_including_lock_manifest_and_plan(self):
        before = {
            "Cargo.lock": lock(["tokio"]),
            "crates/modules/rustok-moderation/Cargo.toml": manifest(),
            scope.WORKFLOW: workflow(routed=False, moderation=False),
        }
        after = {
            "Cargo.lock": lock(["rustok-test-utils", "tokio"]),
            "crates/modules/rustok-moderation/Cargo.toml": manifest('rustok-test-utils = { workspace = true, default-features = false }\n'),
            scope.WORKFLOW: workflow(routed=True, paths=("Cargo.lock", scope.SELECTOR)),
        }
        paths = [
            *before,
            "crates/modules/rustok-moderation/tests/support/mod.rs",
            "crates/modules/rustok-moderation/docs/postgres-owner-contract.md",
            "crates/utils/rustok-test-utils/docs/implementation-plan.md",
            "scripts/verify/verify-moderation-postgres-owner-contract.mjs",
            scope.SELECTOR, scope.SELECTOR_TEST,
        ]
        self.assertEqual(scope.select(paths, before.__getitem__, after.__getitem__),
                         {"moderation-postgres"})

    def test_forum_moderation_does_not_route_commerce_distribution(self):
        paths = [
            "crates/modules/rustok-distribution/tests/forum_moderation_lost_response_postgres.rs",
            "crates/modules/rustok-moderation/docs/forum-lost-response-postgres-contract.md",
            "scripts/verify/verify-forum-moderation-lost-response-postgres.mjs",
            "scripts/verify/verify-forum-moderation-lost-response-postgres.test.mjs",
        ]
        self.assertEqual(scope.select(paths, None, None), {"forum-moderation-postgres"})
        self.assertEqual(scope.workflow_scope(workflow(routed=True, forum_moderation=False),
                         workflow(routed=True)), {"forum-moderation-postgres"})
        self.assertEqual(scope.select(["crates/modules/rustok-distribution/tests/product_linked_target_availability_equivalence_postgres.rs"], None, None),
                         {"distribution-postgres"})

    def test_forum_counter_and_position_use_owner_scope(self):
        for target in ("counter_integrity_postgres", "reply_position_integrity_postgres",
                       "posting_rate_concurrency_postgres", "topic_read_state_postgres"):
            self.assertEqual(
                scope.select([f"crates/modules/rustok-forum/tests/{target}.rs"], None, None),
                {"forum-tenant-child-postgres"},
            )

    def test_forum_revision_uses_existing_focused_job(self):
        paths = [
            "crates/modules/rustok-forum/tests/moderation_revision_migration_contract.rs",
            "crates/modules/rustok-forum/docs/forum-moderation-revision-migration-contract.md",
            "scripts/verify/verify-forum-moderation-revision-migration-contract.mjs",
        ]
        self.assertEqual(scope.select(paths, None, None), {"forum-moderation-postgres"})
        self.assertEqual(scope.lock_scope(lock(["tokio"], name="rustok-forum"),
                         lock(["tokio", "rustok-test-utils"], name="rustok-forum")),
                         {"forum-moderation-postgres", "forum-tenant-child-postgres"})
        self.assertEqual(scope.select(["crates/modules/rustok-forum/tests/unknown.rs"], None, None), scope.ALL)

    def test_forum_alias_repair_only_routes_its_owner(self):
        after = (Path(__file__).resolve().parents[2] / scope.FORUM_MIGRATIONS / "mod.rs").read_text()
        # Reverse the exact migration registration additions.
        repair = scope.FORUM_ALIAS_REPAIR
        before = after.replace(f"mod {repair};\n", "").replace(
            f"        Box::new({repair}::Migration),\n", ""
        ).replace(
            f'        MigrationDependencyDescriptor::new(\n            "{repair}",\n'
            '            vec!["m20260722_000005_seed_forum_relation_revisions"],\n        ),\n', ""
        ).replace(
            f'            MigrationSafetyMetadata::new(\n                "{repair}",\n'
            "                MigrationSafetyClass::MaintenanceOnly,\n"
            "                MigrationPhaseConstraint::MaintenanceWindow,\n            ),\n", ""
        )
        self.assertEqual(scope.forum_alias_repair_registration_scope(before, after),
                         {"forum-moderation-postgres"})
        self.assertEqual(scope.forum_alias_repair_registration_scope(before, after + "// change"),
                         scope.ALL)

    def test_current_forum_source_guards_route_only_forum(self):
        self.assertEqual(scope.select([
            "scripts/verify/verify-forum-taxonomy-category-binding.mjs",
            "scripts/verify/verify-forum-taxonomy-category-binding.test.mjs",
            "scripts/verify/verify-forum-mention-persistence.mjs",
            "scripts/verify/verify-forum-mention-persistence.test.mjs",
            ".github/workflows/forum-taxonomy-category-binding.yml",
        ], None, None), {"forum-moderation-postgres"})

    def test_forum_posting_indexes_use_existing_owner_job(self):
        self.assertEqual(scope.select([
            "crates/modules/rustok-forum/tests/approved_posts_index_postgres.rs",
            "crates/modules/rustok-forum/tests/create_window_facts_index_postgres.rs",
            "crates/modules/rustok-forum/contracts/forum-approved-posts-index-hardening.json",
            "crates/modules/rustok-forum/contracts/forum-create-window-posting-facts.json",
            "scripts/verify/verify-forum-approved-posts-index-hardening.mjs",
            "scripts/verify/verify-forum-create-window-posting-facts.mjs",
        ], None, None), {"forum-moderation-postgres"})

    def test_forum_publication_fixture_uses_existing_owner_job(self):
        self.assertEqual(scope.select([
            "crates/modules/rustok-forum/tests/moderation_semantics_postgres.rs",
            "scripts/verify/verify-forum-runtime-baseline.mjs",
        ], None, None), {"forum-moderation-postgres"})
        self.assertEqual(scope.select([
            "crates/modules/rustok-forum/tests/support/taxonomy_reads.rs",
        ], None, None), scope.ALL)

    def test_forum_effects_fixture_uses_existing_owner_job(self):
        self.assertEqual(scope.select([
            "crates/modules/rustok-forum/tests/moderation_effect_contract_postgres.rs",
            "crates/modules/rustok-forum/docs/forum-moderation-effect-postgres-contract.md",
            "scripts/verify/verify-forum-moderation-effect-postgres-contract.mjs",
            "scripts/verify/verify-forum-moderation-effect-postgres-contract.test.mjs",
        ], None, None), {"forum-moderation-postgres"})

    def test_forum_concurrency_fixture_uses_existing_owner_job(self):
        self.assertEqual(scope.select([
            "crates/modules/rustok-forum/tests/moderation_revision_concurrency_postgres.rs",
            "crates/modules/rustok-forum/tests/moderation_terminal_concurrency_postgres.rs",
            "crates/modules/rustok-forum/tests/support/postgres.rs",
            "scripts/verify/verify-forum-moderation-revision-concurrency-postgres.mjs",
            "scripts/verify/verify-forum-moderation-terminal-concurrency-postgres.mjs",
        ], None, None), {"forum-moderation-postgres", "forum-tenant-child-postgres"})

    def test_dedicated_browser_and_registry_source_checks_do_not_build_rust(self):
        paths = [
            "scripts/verify/verify-forum-category-taxonomy-browser-evidence.mjs",
            "scripts/verify/verify-forum-category-taxonomy-browser-evidence.test.mjs",
            ".github/workflows/forum-category-taxonomy-browser-evidence.yml",
            "scripts/verify/verify-translation-surface-registry.mjs",
            "scripts/verify/verify-translation-surface-registry.test.mjs",
            ".github/workflows/forum-taxonomy-category-translation-owner.yml",
        ]
        self.assertEqual(scope.select(paths, None, None), set())
        self.assertEqual(scope.select(["modules.toml"], None, None), scope.ALL)

    def test_mixed_owner_tests_take_union(self):
        paths = [
            "crates/modules/rustok-blog/tests/widgets.rs",
            "crates/modules/rustok-digital-key/src/controllers/tests.rs",
            "crates/modules/rustok-moderation/tests/postgres_owner_contract.rs",
        ]
        self.assertEqual(scope.select(paths, None, None),
                         {"blog", "blog-postgres", "digital-key", "moderation-postgres"})

    def test_shared_or_unknown_source_changes_never_narrow(self):
        for path in [
            "crates/utils/rustok-test-utils/src/postgres_fixture.rs",
            "crates/libs/rustok-core/src/events/transactional.rs",
            "crates/modules/rustok-moderation/src/migrations/mod.rs",
            "Cargo.toml",
            "unclassified.rs",
        ]:
            with self.subTest(path=path):
                self.assertEqual(scope.select([path], None, None), scope.ALL)

    def test_lock_version_or_other_edge_changes_fall_back_to_all(self):
        for after in [
            lock(["tokio"], version="0.2.0"),
            lock(["serde", "tokio"]),
            lock(["rustok-test-utils", "tokio"], name="unknown"),
        ]:
            with self.subTest(after=after):
                self.assertEqual(scope.lock_scope(lock(["tokio"]), after), scope.ALL)
        self.assertEqual(scope.lock_scope(lock(["tokio"]), lock(["tokio"])), set())

    def test_manifest_runtime_change_falls_back_to_all(self):
        before = manifest()
        after = before + '\n[dependencies]\nrustok-runtime = "1"\n'
        self.assertEqual(scope.fixture_manifest_scope(before, after, "rustok-moderation"),
                         scope.ALL)

    def test_routing_only_does_not_trigger_build_but_real_job_changes_do(self):
        before = workflow(routed=False)
        after = workflow(routed=True)
        self.assertEqual(scope.workflow_scope(before, after), set())
        changed = workflow(routed=True, command="cargo test --locked -p rustok-test-utils --doc")
        self.assertEqual(scope.workflow_scope(before, changed), set(scope.PROFILES))
        changed_owner = after.replace("cargo test --locked -p moderation-postgres",
                                      "cargo test --locked -p moderation-postgres --doc")
        self.assertEqual(scope.workflow_scope(before, changed_owner), {"moderation-postgres"})

    def test_global_env_or_trigger_removal_runs_all(self):
        self.assertEqual(scope.workflow_scope(workflow(routed=False),
                         workflow(routed=True, global_env="1")), scope.ALL)
        self.assertEqual(scope.workflow_scope(workflow(routed=False, paths=("Cargo.lock", "Cargo.toml")),
                         workflow(routed=True, paths=("Cargo.lock",))), scope.ALL)

    def test_removed_or_unknown_job_runs_all(self):
        self.assertEqual(scope.workflow_scope(workflow(routed=False), workflow(routed=True, moderation=False)), scope.ALL)
        self.assertEqual(scope.workflow_scope(workflow(routed=False),
                         workflow(routed=True) + "\n  unknown:\n    runs-on: ubuntu-latest\n"), scope.ALL)

    def test_missing_exact_gate_is_rejected(self):
        good = workflow(routed=True)
        scope.validate_routing(good)
        with self.assertRaisesRegex(ValueError, "missing exact routing gate"):
            scope.validate_routing(good.replace(scope.route_line("moderation-postgres"), "    if: false"))

    def test_checked_in_workflow_inventory_and_output_mapping(self):
        actual = (Path(__file__).resolve().parents[2] / scope.WORKFLOW).read_text()
        scope.validate_routing(actual)
        self.assertIn("forum-tenant-child-postgres", scope.ROUTES)
        bad = actual.replace("      forum_tenant_child_postgres: ${{ steps.select.outputs.forum_tenant_child_postgres }}", "")
        with self.assertRaisesRegex(ValueError, "missing exact scope output"):
            scope.validate_routing(bad)

    def test_forum_tenant_and_taxonomy_integrity_are_separately_routed(self):
        for path in ("crates/modules/rustok-forum/tests/tenant_child_integrity_postgres.rs",
                     "crates/modules/rustok-taxonomy/tests/localized_tenant_integrity.rs",
                     "scripts/verify/verify-forum-read-state-runtime-proof.mjs"):
            self.assertEqual(scope.select([path], None, None), {"forum-tenant-child-postgres"})
        self.assertEqual(scope.select(["crates/modules/rustok-forum/tests/support/postgres.rs"], None, None),
                         {"forum-tenant-child-postgres", "forum-moderation-postgres"})

    def test_neutral_channel_admin_grid_manifest_does_not_expand_fixture_suite(self):
        name = "crates/modules/rustok-channel/admin/Cargo.toml"
        before = "[dependencies]\nrustok-grid-leptos.workspace = true\n"
        after = '[dependencies]\nrustok-grid-leptos = { workspace = true, default-features = false }\n'
        self.assertEqual(scope.select([name], lambda _: before, lambda _: after), set())
        self.assertEqual(scope.select([name], lambda _: before, lambda _: after + 'axum = "1"\n'), scope.ALL)

    def test_unavailable_git_or_bad_lock_falls_back_to_all(self):
        with patch.object(scope, "git", side_effect=scope.subprocess.CalledProcessError(1, ["git"])):
            self.assertEqual(scope.select_pr("base", "head"), scope.ALL)
        self.assertEqual(scope.select(["Cargo.lock"], lambda _: "bad", lambda _: "also bad"), scope.ALL)

    def test_git_merge_base_excludes_unrelated_new_main_commits(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            def git(*args):
                return scope.subprocess.check_output(
                    ["git", "-C", str(root), *args], text=True,
                )

            git("init", "-q")
            git("config", "user.name", "Fixture")
            git("config", "user.email", "fixture@example.invalid")
            (root / "seed").write_text("base")
            git("add", "seed")
            git("commit", "-qm", "base")
            ancestor = git("rev-parse", "HEAD").strip()
            (root / "seed").write_text("unrelated main change")
            git("add", "seed")
            git("commit", "-qm", "main")
            main = git("rev-parse", "HEAD").strip()
            git("checkout", "-qb", "owner", ancestor)
            path = root / "crates/modules/rustok-moderation/tests/fixture.rs"
            path.parent.mkdir(parents=True)
            path.write_text("// owner-only change")
            git("add", str(path.relative_to(root)))
            git("commit", "-qm", "owner")
            head = git("rev-parse", "HEAD").strip()
            with patch.object(scope, "git", side_effect=git):
                self.assertEqual(scope.select_pr(main, head), {"moderation-postgres"})

    def test_output_disables_every_unselected_owner(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "output"
            scope.write_outputs({"moderation-postgres"}, output)
            values = dict(line.split("=", 1) for line in output.read_text().splitlines())
            self.assertEqual(values["moderation_postgres"], "true")
            self.assertEqual(values["run_contracts"], "false")
            self.assertTrue(all(values[key] == "false" for job, key in scope.STANDALONE.items()
                                if job != "moderation-postgres"))


if __name__ == "__main__":
    unittest.main()
