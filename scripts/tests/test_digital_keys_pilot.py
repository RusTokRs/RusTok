"""Contract tests for the stock installation pilot runner."""

import contextlib
import importlib.util
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / "verify" / "verify-digital-keys-pilot.py"
SPEC = importlib.util.spec_from_file_location("digital_keys_pilot", SCRIPT)
pilot = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pilot)

STOCK_EVIDENCE = "PASS: repeat stock apply refused before writes; existing Active rollout still serves"
CROSS_EVIDENCE = "PASS: core rejected the other signed composition before target writes"
RECEIPT_EVIDENCE = "PASS: core deployment receipt matches the signed bundle and Active role"
CACHE_EVIDENCE = "PASS: core stock installer populated an empty cache and the native agent materialized the exact Active image"


class StockInstallPilotTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)
        self.files = {name: self.work / name for name in ("core", "digital_case", "cli", "controller", "agent")}
        for path in self.files.values():
            path.touch()
        self.host_env = dict.fromkeys(
            ("RUSTOK_ENV", "RUSTOK_CONFIG_DIR", "RUSTOK_JWT_KEYRING_FILE", "JWT_ISSUER", "RUSTOK_MODULES_MANIFEST", *pilot.BACKUP_CONTROL_ENV),
            "fixture",
        )
        self.process_env = {
            "RUSTOK_STOCK_INSTALL_CLI_BINARY": str(self.files["cli"]),
            "RUSTOK_PREPARED_CORE_TEST_CONTROLLER": str(self.files["controller"]),
            "RUSTOK_NATIVE_FIRST_INSTALL_AGENT_BINARY": str(self.files["agent"]),
        }

    def run_stock(self, fixture_output, profile="core", demo_mode=None):
        with (
            patch.dict(os.environ, self.process_env, clear=True),
            patch.object(pilot, "run", return_value=fixture_output) as run,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            pilot.stock_install(
                profile, self.files["core"], self.work, "postgres://fixture@127.0.0.1:1",
                self.host_env, self.work, self.work / "test-binary", self.work,
                other_server=self.files["digital_case"], demo_mode=demo_mode,
            )
            return run.call_args

    def test_core_excludes_digital_key_owner_and_its_journal(self):
        graph = ["rustok-digital-key v0.1.0|"]
        self.assertTrue(pilot.optional_graph_violations(
            graph, {"RUSTOK_MODULES_MANIFEST": pilot.MANIFESTS["core"]}
        ))
        self.assertFalse(pilot.optional_graph_violations(
            graph, {"RUSTOK_MODULES_MANIFEST": pilot.MANIFESTS["digital_case"]}
        ))
        with (
            patch.object(pilot, "pilot_sql", return_value="t") as sql,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            pilot.check_scoped_schema(None, None, "core")
            core_statement = sql.call_args.args[-1]
            pilot.check_scoped_schema(None, None, "digital_case")
            digital_statement = sql.call_args.args[-1]
        self.assertIn("to_regclass('public.digital_key_batches') IS NULL", core_statement)
        self.assertIn("to_regclass('public.digital_key_batches') IS NOT NULL", digital_statement)
        self.assertNotEqual(core_statement, digital_statement)

    def test_postgres_admin_is_authenticated_and_loopback_only(self):
        secret = "a" * 48
        db = f"postgres://pilot:{secret}@127.0.0.1:54321"
        with patch.dict(os.environ, {"PGHOST": "host.invalid", "PGPASSWORD": "ambient",
                                     "PGSERVICE": "ambient", "PATH": "/bin"}, clear=True):
            args, env = pilot.postgres_client(db)
            self.assertEqual(args, ["-h", "127.0.0.1", "-p", "54321", "-U", "pilot", "-w"])
            self.assertEqual(env, {"PATH": "/bin", "PGPASSWORD": secret})
            self.assertNotIn(secret, " ".join(args))
            for invalid in (db.replace("127.0.0.1", "host.invalid"),
                            db.replace("pilot:", "other:"), db + "?service=ambient", db + "/real",
                            db.replace(secret, "ambient")):
                with self.assertRaisesRegex(RuntimeError, "disposable loopback endpoint"):
                    pilot.postgres_client(invalid)

    def test_postgres_start_uses_no_unix_socket(self):
        with patch.object(pilot, "run") as run:
            pilot.start_postgres(self.work, self.work, 54321)
        options = run.call_args.args[run.call_args.args.index("-o") + 1]
        self.assertIn("-h 127.0.0.1", options)
        self.assertIn("unix_socket_directories=''", options)
        self.assertNotIn("-k ", options)

    def test_backup_control_uses_separate_physical_cluster_and_actual_owner_init(self):
        control = "postgres://pilot:" + "b" * 48 + "@127.0.0.1:54322"
        app = "postgres://pilot:" + "a" * 48 + "@127.0.0.1:54321"
        marker = "PASS: independent Backup control cluster initialized and healthy"
        with (patch.object(pilot, "postgres", return_value=contextlib.nullcontext(control)),
              patch.object(pilot, "pilot_sql", side_effect=["100", "200", "", "", "", "42"]) as sql,
              patch.object(pilot, "run", return_value=marker) as run,
              contextlib.redirect_stdout(io.StringIO())):
            with pilot.backup_control_fixture(self.work, None, self.work, app, self.files["cli"]) as env:
                self.assertEqual(env["RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER"], "200")
                self.assertEqual(env["RUSTOK_BACKUP_CONTROL_DATABASE_OID"], "42")
                self.assertIn("@127.0.0.1:54322/rustok_backup_control_native_pilot",
                              env["RUSTOK_BACKUP_CONTROL_DATABASE_URL"])
                self.assertEqual(run.call_args.args[1], "initialize_native_pilot_backup_control")
                self.assertEqual(run.call_args.kwargs["env"]["RUSTOK_NATIVE_PILOT_APPLICATION_SYSTEM_IDENTIFIER"], "100")
                self.assertIn("NOSUPERUSER", sql.call_args_list[2].args[-1])
                self.assertIn("REVOKE CONNECT", sql.call_args_list[4].args[-1])

    def test_backup_control_refuses_application_cluster_before_owner_initialization(self):
        with (patch.object(pilot, "postgres", return_value=contextlib.nullcontext("control")),
              patch.object(pilot, "pilot_sql", side_effect=["100", "100"]) as sql,
              patch.object(pilot, "run") as run):
            with self.assertRaisesRegex(RuntimeError, "different physical identities"):
                with pilot.backup_control_fixture(self.work, None, self.work, "application", self.files["cli"]):
                    self.fail("same cluster must not be initialized")
            self.assertEqual(sql.call_count, 2)
            run.assert_not_called()

    def test_zero_discovered_tests_is_not_a_successful_install(self):
        with self.assertRaisesRegex(RuntimeError, "did not report the expected installation"):
            self.run_stock("running 0 tests\ntest result: ok. 0 passed")

    def test_install_success_alone_does_not_prove_cache_handoff(self):
        with self.assertRaisesRegex(RuntimeError, "did not prove its own artifact cache handoff"):
            self.run_stock(f"{CROSS_EVIDENCE}\n{RECEIPT_EVIDENCE}\n{STOCK_EVIDENCE}")

    def test_install_success_alone_does_not_prove_receipt_verification(self):
        with self.assertRaisesRegex(RuntimeError, "did not verify the deployment receipt"):
            self.run_stock(f"{CROSS_EVIDENCE}\n{CACHE_EVIDENCE}\n{STOCK_EVIDENCE}")

    def test_install_success_alone_does_not_prove_crossed_profile_rejection(self):
        with self.assertRaisesRegex(RuntimeError, "did not exercise the other profile"):
            self.run_stock(f"{CACHE_EVIDENCE}\n{RECEIPT_EVIDENCE}\n{STOCK_EVIDENCE}")

    def test_both_results_are_required_and_other_server_reaches_fixture(self):
        call = self.run_stock(f"{CROSS_EVIDENCE}\n{CACHE_EVIDENCE}\n{RECEIPT_EVIDENCE}\n{STOCK_EVIDENCE}\n")
        self.assertIn("--exact", call.args)
        self.assertIn("--nocapture", call.args)
        self.assertEqual(
            call.kwargs["env"]["RUSTOK_STOCK_INSTALL_OTHER_PROFILE_SERVER"],
            str(self.files["digital_case"]),
        )

    def test_content_requires_its_scoped_migration_journal(self):
        evidence = "\n".join((STOCK_EVIDENCE, CACHE_EVIDENCE.replace("core", "content"), RECEIPT_EVIDENCE.replace("core", "content"),
                              CROSS_EVIDENCE.replace("core", "content")))
        with self.assertRaisesRegex(RuntimeError, "did not provide the Content migration journal"):
            self.run_stock(evidence, "content")
        call = self.run_stock(evidence + '\nContent Standard journal: ["m20250101_000000_bind_standard_scope_content"]',
                              "content")
        self.assertEqual(call.kwargs["env"]["RUSTOK_STOCK_INSTALL_PROFILE"], "content")

    def test_content_demo_requires_exact_public_evidence_in_each_mode(self):
        base = "\n".join((
            STOCK_EVIDENCE, CACHE_EVIDENCE.replace("core", "content"), RECEIPT_EVIDENCE.replace("core", "content"),
            CROSS_EVIDENCE.replace("core", "content"),
            'Content Standard journal: ["m20250101_000000_bind_standard_scope_content"]',
        ))
        for mode in (False, True):
            label = "on" if mode else "off"
            with self.assertRaisesRegex(RuntimeError, f"did not verify Content demo {label}"):
                self.run_stock(base, "content", mode)
            call = self.run_stock(base + f"\nPASS: Content demo {label} verified through anonymous public homepage, Blog and Forum",
                                  "content", mode)
            self.assertEqual(call.kwargs["env"]["RUSTOK_STOCK_INSTALL_DEMO_MODE"], label)

    def test_content_demo_runs_two_distinct_targets(self):
        fixture = self.work / "test-binary"
        fixture.touch()
        args = [
            str(SCRIPT), "--pg-bin", str(self.work),
            "--content-install-binary", str(self.files["core"]), "--content-demo",
            "--managed-lease-test", str(fixture), "--native-tls-fixture", str(self.work),
        ]
        with (
            patch.object(pilot.sys, "argv", args),
            patch.dict(os.environ, self.process_env, clear=True),
            patch.object(pilot, "run_stock_profile") as run_profile,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            pilot.main()
        first, second = run_profile.call_args_list
        self.assertEqual(first.args[:2], ("content", self.files["core"]))
        self.assertEqual(second.args[:2], ("content", self.files["core"]))
        self.assertNotEqual(first.args[2], second.args[2])
        self.assertIs(first.kwargs["demo_mode"], False)
        self.assertIs(second.kwargs["demo_mode"], True)

    def test_stock_core_mode_requires_the_test_and_tls_fixtures(self):
        args = [str(SCRIPT), "--core-install-binary", str(self.files["core"])]
        stderr = io.StringIO()
        with (
            patch.object(pilot.sys, "argv", args),
            contextlib.redirect_stderr(stderr),
            self.assertRaises(SystemExit) as error,
        ):
            pilot.main()
        self.assertEqual(error.exception.code, 2)
        self.assertIn("requires a server, test binary and TLS fixture", stderr.getvalue())

    def test_pair_uses_its_own_cli_and_the_other_server_in_each_run(self):
        fixture = self.work / "test-binary"
        fixture.touch()
        digital_cli = self.work / "digital-cli"
        digital_cli.touch()
        args = [
            str(SCRIPT), "--pg-bin", str(self.work),
            "--stock-install-pair", str(self.work), str(self.files["cli"]), str(digital_cli),
            "--managed-lease-test", str(fixture), "--native-tls-fixture", str(self.work),
        ]
        process_env = self.process_env.copy()
        del process_env["RUSTOK_STOCK_INSTALL_CLI_BINARY"]
        with (
            patch.object(pilot.sys, "argv", args),
            patch.dict(os.environ, process_env, clear=True),
            patch.object(pilot, "run_stock_profile") as run_profile,
            contextlib.redirect_stdout(io.StringIO()),
        ):
            pilot.main()
        first, second = run_profile.call_args_list
        self.assertEqual(first.args[:2], ("core", self.files["core"]))
        self.assertEqual(second.args[:2], ("digital_case", self.files["digital_case"]))
        self.assertNotEqual(first.args[2], second.args[2])
        self.assertEqual(first.kwargs, {"other_server": self.files["digital_case"], "stock_cli": self.files["cli"]})
        self.assertEqual(second.kwargs, {"other_server": self.files["core"], "stock_cli": digital_cli})

    def test_same_server_is_rejected_before_provisioning(self):
        args = [
            str(SCRIPT), "--core-readiness-binary", str(self.files["core"]),
            "--other-profile-server", str(self.files["core"]),
            "--managed-lease-test", str(self.work / "test-binary"),
            "--native-tls-fixture", str(self.work),
        ]
        stderr = io.StringIO()
        with (
            patch.object(pilot.sys, "argv", args),
            patch.object(pilot, "postgres") as postgres,
            contextlib.redirect_stderr(stderr),
            self.assertRaises(SystemExit) as error,
        ):
            pilot.main()
        self.assertEqual(error.exception.code, 2)
        self.assertIn("must not point to the primary server build", stderr.getvalue())
        postgres.assert_not_called()


if __name__ == "__main__":
    unittest.main()
