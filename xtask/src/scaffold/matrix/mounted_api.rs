use super::Matrix;
use anyhow::{Result, ensure};
use std::fs;

const NATIVE: &str = "rustok-scaffold-matrix-mounted-admin";
const FBA: &str = "rustok-scaffold-matrix-mounted-fba-admin";
const CONTRACT: &str = "tests::native::generated_mounted_http_contract";
const REPLAY: &str =
    "tests::native::native_admin_reauthorizes_the_same_write_before_receipt_replay";
const JOURNAL: &str = "transport::journal::tests::retained_journal_refuses_replacement_and_clears_only_matching_terminal_evidence";
const FORM_COMMAND: &str =
    "transport::form::tests::exact_record_form_command_and_scope_survive_replay";
const FORM_RENDER: &str = "ui::leptos::standalone::tests::rendered_forms_carry_current_values_and_revision_without_hydration";
const POSTGRES_CONTRACT: &str = "tests::native::postgres_generated_mounted_http_contract";
const POSTGRES_REPLAY: &str =
    "tests::native::postgres_native_admin_reauthorizes_the_same_write_before_receipt_replay";
const NATIVE_FIXTURE: &[&str] = &[
    "scaffold_matrix_mounted",
    "--with-db",
    "--entity",
    "product",
    "--admin-resource",
    "Posts",
    "--ui",
    "admin",
];
const FBA_FIXTURE: &[&str] = &[
    "scaffold_matrix_mounted_fba",
    "--with-db",
    "--entity",
    "product",
    "--fba-resource",
    "Posts",
    "--admin-resource",
    "Posts",
    "--ui",
    "admin",
];

pub(super) fn test_args(package: &'static str, name: &'static str) -> Vec<&'static str> {
    vec![
        "--locked",
        "-p",
        package,
        "--no-default-features",
        "--features",
        "ssr",
        "--lib",
        name,
        "--",
        "--exact",
    ]
}

pub(super) fn postgres_args(package: &'static str, name: &'static str) -> Vec<&'static str> {
    let mut args = test_args(package, name);
    args.push("--ignored");
    args
}

pub(super) fn tree_args(package: &'static str) -> Vec<&'static str> {
    vec![
        "-p",
        package,
        "--no-default-features",
        "--features",
        "ssr",
        "--edges",
        "normal,build,dev",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]
}

pub(super) fn feature_args(package: &'static str) -> Vec<&'static str> {
    vec![
        "-p",
        package,
        "--no-default-features",
        "--features",
        "ssr",
        "--edges",
        "features",
        "--prefix",
        "none",
    ]
}

pub(super) fn preview(offline: bool, postgres: bool) -> serde_json::Value {
    let cargo = |subcommand: &str, args: Vec<&str>| {
        let mut command = vec!["cargo".to_owned(), subcommand.to_owned()];
        if offline {
            command.push("--offline".to_owned());
        }
        command.extend(args.into_iter().map(str::to_owned));
        command
    };
    serde_json::json!({
        "profile": "generated-mounted-api-tests-only",
        "fixtures": [NATIVE_FIXTURE, FBA_FIXTURE],
        "database": if postgres { "disposable in-memory SQLite and three exclusively created PostgreSQL databases" } else { "disposable in-memory SQLite" },
        "providers": ["actual generated native Leptos server function registry", "owner migrations", "fixture-injected tenant and actor", "fixture static module settings", "embedded FBA administration provider with fixture authority", "transactional Outbox"],
        "external_services": if postgres { vec![format!("explicit disposable PostgreSQL with CREATE DATABASE via {}", super::GENERATED_POSTGRES_URL)] } else { Vec::new() },
        "dependency_graphs": [cargo("tree", tree_args(NATIVE)), cargo("tree", tree_args(FBA))],
        "feature_graphs": [cargo("tree", feature_args(NATIVE)), cargo("tree", feature_args(FBA))],
        "positive": [cargo("test", test_args(NATIVE, CONTRACT)), cargo("test", test_args(FBA, CONTRACT)), cargo("test", test_args(FBA, REPLAY))],
        "journal_unit": cargo("test", test_args(FBA, JOURNAL)),
        "form_units": [cargo("test", test_args(NATIVE, FORM_COMMAND)), cargo("test", test_args(NATIVE, FORM_RENDER)), cargo("test", test_args(FBA, FORM_COMMAND)), cargo("test", test_args(FBA, FORM_RENDER))],
        "postgres_positive": if postgres { vec![cargo("test", postgres_args(NATIVE, POSTGRES_CONTRACT)), cargo("test", postgres_args(FBA, POSTGRES_CONTRACT)), cargo("test", postgres_args(FBA, POSTGRES_REPLAY))] } else { Vec::new() },
        "negative": { "mutation": "disposable native HTTP response mapping replaces title", "command": cargo("test", test_args(NATIVE, CONTRACT)), "expected_failure": "generated mounted create response title" }
    })
}

impl Matrix {
    pub(super) fn generated_mounted_api_tests(&self, postgres: bool) -> Result<()> {
        for (fixture, package) in [(NATIVE_FIXTURE, NATIVE), (FBA_FIXTURE, FBA)] {
            self.generate_with_matching_previews(fixture)?;
            let graph = self
                .cargo_process("tree")
                .args(tree_args(package))
                .output()?;
            ensure!(
                graph.status.success(),
                "Generated mounted graph failed: {}",
                String::from_utf8_lossy(&graph.stderr)
            );
            let graph = String::from_utf8(graph.stdout)?;
            for forbidden in [
                "rustok-server",
                "rustok-distribution",
                "rustok-admin",
                "rustok-storefront",
                "rustok-blog",
                "rustok-forum",
                "rustok-accounting",
                "rustok-product",
            ] {
                ensure!(
                    !graph
                        .lines()
                        .any(|line| line.split_whitespace().next() == Some(forbidden)),
                    "Mounted API graph unexpectedly selects {forbidden}"
                );
            }
            let features = self
                .cargo_process("tree")
                .args(feature_args(package))
                .output()?;
            ensure!(
                features.status.success(),
                "Mounted feature graph failed: {}",
                String::from_utf8_lossy(&features.stderr)
            );
            let features = String::from_utf8(features.stdout)?;
            ensure!(
                !features
                    .lines()
                    .any(|line| line.contains("feature \"test-transport-fallback\"")),
                "Mounted API must not select non-durable event fallback"
            );
            self.mounted_case(package, CONTRACT, false)?;
            self.mounted_case(package, FORM_COMMAND, false)?;
            self.mounted_case(package, FORM_RENDER, false)?;
            if postgres {
                self.mounted_case(package, POSTGRES_CONTRACT, true)?;
            }
            if package == FBA {
                self.mounted_case(package, JOURNAL, false)?;
                self.mounted_case(package, REPLAY, false)?;
                if postgres {
                    self.mounted_case(package, POSTGRES_REPLAY, true)?;
                }
            }
        }
        let runtime = self.source.join("crates/modules/rustok-scaffold-matrix-mounted/admin/src/transport/native_server_adapter/runtime.rs");
        let original = fs::read_to_string(&runtime)?;
        let marker = "title: record.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one native mounted title mapping"
        );
        fs::write(
            &runtime,
            original.replace(
                marker,
                "title: String::from(\"wrong mounted response title\"),",
            ),
        )?;
        let result = self
            .cargo_process("test")
            .args(test_args(NATIVE, CONTRACT))
            .output();
        fs::write(runtime, original)?;
        let result = result?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            !result.status.success()
                && log.contains(&format!("test {CONTRACT} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains("generated mounted create response title")
                && log.contains("wrong mounted response title"),
            "Expected mounted response-title assertion failure:\n{log}"
        );
        println!(
            "Disposable native HTTP response regression rejected by the generated mounted create response title assertion."
        );
        Ok(())
    }

    fn mounted_case(
        &self,
        package: &'static str,
        name: &'static str,
        postgres: bool,
    ) -> Result<()> {
        let test = self
            .cargo_process("test")
            .args(if postgres {
                postgres_args(package, name)
            } else {
                test_args(package, name)
            })
            .output()?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&test.stdout),
            String::from_utf8_lossy(&test.stderr)
        );
        ensure!(
            test.status.success()
                && log.contains(&format!("test {name} ... ok"))
                && log.contains("test result: ok. 1 passed; 0 failed"),
            "Expected one successful generated mounted case:\n{log}"
        );
        println!("Generated mounted API {package}/{name}: 1 passed, 0 failed.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mounted_preview_is_scoped_and_matches_negative() {
        let plan = preview(true, false);
        assert_eq!(plan["positive"][0], plan["negative"]["command"]);
        assert_eq!(plan["positive"].as_array().unwrap().len(), 3);
        assert_eq!(
            plan["positive"][2],
            serde_json::json!([
                "cargo",
                "test",
                "--offline",
                "--locked",
                "-p",
                FBA,
                "--no-default-features",
                "--features",
                "ssr",
                "--lib",
                REPLAY,
                "--",
                "--exact"
            ])
        );
        assert_eq!(plan["form_units"].as_array().unwrap().len(), 4);
        assert_eq!(plan["external_services"], serde_json::json!([]));
        assert_eq!(plan["postgres_positive"], serde_json::json!([]));
    }

    #[test]
    fn mounted_postgres_preview_runs_the_same_contracts_in_isolated_databases() {
        let plan = preview(false, true);
        let commands = plan["postgres_positive"].as_array().unwrap();
        assert_eq!(commands.len(), 3);
        for (command, (package, case)) in commands.iter().zip([
            (NATIVE, POSTGRES_CONTRACT),
            (FBA, POSTGRES_CONTRACT),
            (FBA, POSTGRES_REPLAY),
        ]) {
            assert_eq!(
                command,
                &serde_json::to_value(
                    ["cargo", "test"]
                        .into_iter()
                        .chain(postgres_args(package, case))
                        .collect::<Vec<_>>()
                )
                .unwrap()
            );
        }
        assert_eq!(plan["positive"][0], plan["negative"]["command"]);
        assert_eq!(plan["form_units"].as_array().unwrap().len(), 4);
        assert_eq!(plan["external_services"].as_array().unwrap().len(), 1);
        assert!(
            plan["external_services"][0]
                .as_str()
                .unwrap()
                .contains(super::super::GENERATED_POSTGRES_URL)
        );
    }
}
