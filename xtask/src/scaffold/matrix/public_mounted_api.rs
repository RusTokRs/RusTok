use super::{GENERATED_POSTGRES_URL, Matrix, mounted_api};
use anyhow::{Result, ensure};
use std::fs;

const OWNER: &str = "rustok-scaffold-matrix-public-mounted";
const POLICY_CASE: &str = "graphql::public_graphql_requires_active_channel_and_effective_policy";
const POLICY_ARGS: &[&str] = &[
    "--locked",
    "-p",
    OWNER,
    "--no-default-features",
    "--features",
    "graphql",
    "--test",
    "record",
    POLICY_CASE,
    "--",
    "--exact",
];
const STOREFRONT: &str = "rustok-scaffold-matrix-public-mounted-storefront";
const CASE: &str = "tests::native::generated_public_mounted_detail_contract";
const POSTGRES_CASE: &str = "tests::native::postgres_generated_public_mounted_detail_contract";
const LOCALE_ASSERTION: &str = "generated native public GraphQL Channel locale admission";
const CACHE_ASSERTION: &str =
    "generated native public Channel cache must reject owner-local fallback";
const FIXTURE: &[&str] = &[
    "scaffold_matrix_public_mounted",
    "--with-db",
    "--entity",
    "product",
    "--admin-resource",
    "Posts",
    "--ui",
    "storefront",
    "--with-public-cache",
];

pub(super) fn preview(offline: bool, postgres: bool) -> serde_json::Value {
    let cargo = |command: &str, args: Vec<&str>| super::preview_cargo(offline, command, &args);
    let positive = cargo("test", mounted_api::test_args(STOREFRONT, CASE));
    serde_json::json!({
        "profile": "generated-public-mounted-api-tests-only",
        "fixture": FIXTURE,
        "providers": ["real owner migrations and publication commands", "registered Leptos storefront handler", "fixture-local active Channel selection, Channel-bound language policy, effective module policy and static settings", "optional exact-copy cache and transactional Outbox"],
        "database": if postgres { "disposable in-memory SQLite and one supervised PostgreSQL database" } else { "disposable in-memory SQLite" },
        "external_services": if postgres { vec![format!("explicit disposable PostgreSQL with CREATE DATABASE via {GENERATED_POSTGRES_URL}")] } else { Vec::new() },
        "dependency_graph": cargo("tree", mounted_api::tree_args(STOREFRONT)),
        "feature_graph": cargo("tree", mounted_api::feature_args(STOREFRONT)),
        "positive": positive,
        "shared_policy_regression": cargo("test", POLICY_ARGS.to_vec()),
        "postgres_positive": if postgres { vec![cargo("test", mounted_api::postgres_args(STOREFRONT, POSTGRES_CASE))] } else { Vec::new() },
        "negative": { "mutation": "replace disposable native storefront title mapping", "command": positive, "expected_failure": "generated mounted public title" },
        "channel_locale_negative": [
            {"mutation":"bypass disposable Channel locale selector with raw preference","command":cargo("test", POLICY_ARGS.to_vec()),"expected_failure":LOCALE_ASSERTION},
            {"mutation":"accept a cached owner-local fallback as an exact Channel copy","command":cargo("test", POLICY_ARGS.to_vec()),"expected_failure":CACHE_ASSERTION}
        ]
    })
}

impl Matrix {
    pub(super) fn generated_public_mounted_api_tests(&self, postgres: bool) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        let graph = self
            .cargo_process("tree")
            .args(mounted_api::tree_args(STOREFRONT))
            .output()?;
        ensure!(
            graph.status.success(),
            "Generated public mounted graph failed: {}",
            String::from_utf8_lossy(&graph.stderr)
        );
        let graph = String::from_utf8(graph.stdout)?;
        for forbidden in [
            "rustok-server",
            "rustok-admin",
            "rustok-storefront",
            "rustok-distribution",
            "rustok-blog",
            "rustok-forum",
            "rustok-accounting",
            "rustok-product",
            "rustok-index",
            "rustok-search",
        ] {
            ensure!(
                !graph
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(forbidden)),
                "Public mounted detail graph unexpectedly selects {forbidden}"
            );
        }
        let features = self
            .cargo_process("tree")
            .args(mounted_api::feature_args(STOREFRONT))
            .output()?;
        ensure!(
            features.status.success(),
            "Generated public mounted feature graph failed: {}",
            String::from_utf8_lossy(&features.stderr)
        );
        ensure!(
            !String::from_utf8(features.stdout)?
                .lines()
                .any(|line| line.contains("feature \"test-transport-fallback\"")),
            "Public mounted contract must use durable Outbox"
        );
        // The extracted fixture is also used by the owner's existing public
        // GraphQL contract. Regress only that exact consumer, not the owner suite.
        self.generated_api_case(POLICY_CASE, POLICY_ARGS)?;
        let args = mounted_api::test_args(STOREFRONT, CASE);
        self.generated_api_case(CASE, &args)?;
        if postgres {
            self.generated_api_case(
                POSTGRES_CASE,
                &mounted_api::postgres_args(STOREFRONT, POSTGRES_CASE),
            )?;
        }
        let path = self.source.join("crates/modules/rustok-scaffold-matrix-public-mounted/storefront/src/transport/native_server_adapter.rs");
        let original = fs::read_to_string(&path)?;
        let marker = "title: record.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one native storefront title mapping"
        );
        fs::write(
            &path,
            original.replace(
                marker,
                "title: String::from(\"wrong mounted public title\"),",
            ),
        )?;
        let result = self.cargo_process("test").args(&args).output();
        fs::write(path, original)?;
        let result = result?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            !result.status.success()
                && log.contains(&format!("test {CASE} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains("generated mounted public title")
                && log.contains("wrong mounted public title"),
            "Expected storefront title regression assertion:\n{log}"
        );
        println!(
            "Disposable native storefront response regression rejected at the generated mounted public title assertion."
        );
        self.native_channel_locale_negative(
            "src/services/record/public_list.rs",
            "selected.locale = SiteLocaleAdmission::resolve(\n        Some(admission),\n        locale,\n        Some(&request.locale),\n        admission.default_locale(),\n    );",
            "selected.locale = locale.unwrap_or(admission.default_locale()).to_owned();",
            LOCALE_ASSERTION,
        )?;
        self.native_channel_locale_negative(
            "src/integrations/cache.rs",
            "&& (!exact || view.effective_locale == scope.requested_locale)",
            "&& (!exact || view.requested_locale == scope.requested_locale)",
            CACHE_ASSERTION,
        )?;
        Ok(())
    }

    fn native_channel_locale_negative(
        &self,
        relative: &str,
        marker: &str,
        replacement: &str,
        assertion: &str,
    ) -> Result<()> {
        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join(relative);
        let original = fs::read_to_string(&path)?;
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one exact native Channel guard in {relative}"
        );
        fs::write(&path, original.replace(marker, replacement))?;
        let result = self.cargo_process("test").args(POLICY_ARGS).output();
        fs::write(path, original)?;
        let result = result?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            !result.status.success()
                && log.contains(&format!("test {POLICY_CASE} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(assertion),
            "Expected exact native Channel assertion {assertion}:\n{log}"
        );
        println!("Disposable native Channel regression rejected at {assertion}.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_mounted_preview_selects_only_detail_contract_and_explicit_postgres() {
        let default = preview(true, false);
        assert_eq!(default["positive"], default["negative"]["command"]);
        assert_eq!(default["external_services"], serde_json::json!([]));
        assert_eq!(default["postgres_positive"], serde_json::json!([]));
        assert_eq!(
            default["shared_policy_regression"],
            serde_json::json!([
                "cargo",
                "test",
                "--offline",
                "--locked",
                "-p",
                OWNER,
                "--no-default-features",
                "--features",
                "graphql",
                "--test",
                "record",
                POLICY_CASE,
                "--",
                "--exact"
            ])
        );
        assert!(
            default["fixture"]
                .as_array()
                .unwrap()
                .iter()
                .any(|arg| arg == "--with-public-cache")
        );
        assert_eq!(
            default["channel_locale_negative"].as_array().unwrap().len(),
            2
        );
        for (negative, expected) in default["channel_locale_negative"]
            .as_array()
            .unwrap()
            .iter()
            .zip([LOCALE_ASSERTION, CACHE_ASSERTION])
        {
            assert_eq!(negative["command"], default["shared_policy_regression"]);
            assert_eq!(negative["expected_failure"], expected);
        }
        let configured = preview(false, true);
        assert_eq!(
            configured["postgres_positive"],
            serde_json::json!([[
                "cargo",
                "test",
                "--locked",
                "-p",
                STOREFRONT,
                "--no-default-features",
                "--features",
                "ssr",
                "--lib",
                POSTGRES_CASE,
                "--",
                "--exact",
                "--ignored"
            ]])
        );
        assert_eq!(configured["external_services"].as_array().unwrap().len(), 1);
    }
}
