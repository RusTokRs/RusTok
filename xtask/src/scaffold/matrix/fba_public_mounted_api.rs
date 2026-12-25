use super::{GENERATED_POSTGRES_URL, Matrix, mounted_api, port_api, preview_cargo};
use anyhow::{Result, ensure};
use std::fs;

const OWNER: &str = "rustok-scaffold-matrix-fba-public-mounted";
const STOREFRONT: &str = "rustok-scaffold-matrix-fba-public-mounted-storefront";
const PORTS: &str = "rustok-scaffold-matrix-fba-public-mounted-ports";
const CASE: &str = "tests::fba::generated_fba_public_mounted_detail_contract";
const POSTGRES_CASE: &str = "tests::fba::postgres_generated_fba_public_mounted_detail_contract";
const FIXTURE: &[&str] = &[
    "scaffold_matrix_fba_public_mounted",
    "--with-db",
    "--entity",
    "product",
    "--fba-resource",
    "Posts",
    "--ui",
    "storefront",
];

pub(super) fn preview(offline: bool, postgres: bool) -> serde_json::Value {
    let cargo = |command: &str, args: Vec<&str>| preview_cargo(offline, command, &args);
    let positive = cargo("test", mounted_api::test_args(STOREFRONT, CASE));
    serde_json::json!({
        "profile": "generated-fba-public-mounted-api-tests-only",
        "fixture": FIXTURE,
        "providers": ["actual registered Leptos storefront handler", "real owner RecordPort publication commands and registered embedded Index reader", "explicit fixture-local host public detail reader, active Channel selection and effective module policy", "transactional Outbox"],
        "database": if postgres { "disposable SQLite and one supervised PostgreSQL database" } else { "disposable SQLite" },
        "external_services": if postgres { vec![format!("explicit disposable PostgreSQL with CREATE DATABASE via {GENERATED_POSTGRES_URL}")] } else { Vec::new() },
        "dependency_graph": cargo("tree", mounted_api::tree_args(STOREFRONT)),
        "feature_graph": cargo("tree", mounted_api::feature_args(STOREFRONT)),
        "positive": positive,
        "postgres_positive": if postgres { vec![cargo("test", mounted_api::postgres_args(STOREFRONT, POSTGRES_CASE))] } else { Vec::new() },
        "negative": { "mutation": "replace disposable FBA storefront public title mapping", "command": positive, "expected_failure": "generated FBA mounted public title" }
    })
}

impl Matrix {
    pub(super) fn generated_fba_public_mounted_api_tests(&self, postgres: bool) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        let graph = self
            .cargo_process("tree")
            .args(mounted_api::tree_args(STOREFRONT))
            .output()?;
        ensure!(
            graph.status.success(),
            "Generated FBA storefront graph failed: {}",
            String::from_utf8_lossy(&graph.stderr)
        );
        let graph = String::from_utf8(graph.stdout)?;
        port_api::assert_absent(
            &graph,
            &[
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
            ],
        )?;
        let features = self
            .cargo_process("tree")
            .args(mounted_api::feature_args(STOREFRONT))
            .output()?;
        ensure!(
            features.status.success(),
            "Generated FBA storefront feature graph failed: {}",
            String::from_utf8_lossy(&features.stderr)
        );
        let features = String::from_utf8(features.stdout)?;
        ensure!(
            !features
                .lines()
                .any(|line| line.contains("feature \"test-transport-fallback\"")
                    || [
                        format!("{OWNER} feature \"service\""),
                        format!("{OWNER} feature \"grpc-client\""),
                        format!("{PORTS} feature \"grpc-client\""),
                        format!("{PORTS} feature \"grpc-server\"")
                    ]
                    .iter()
                    .any(|feature| line.contains(feature))),
            "Mounted FBA storefront must use the embedded durable owner, not remote or fallback features"
        );
        let args = mounted_api::test_args(STOREFRONT, CASE);
        self.generated_api_case(CASE, &args)?;
        if postgres {
            self.generated_api_case(
                POSTGRES_CASE,
                &mounted_api::postgres_args(STOREFRONT, POSTGRES_CASE),
            )?;
        }
        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join("storefront/src/transport/native_server_adapter.rs");
        let original = fs::read_to_string(&path)?;
        let marker = "title: record.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one FBA storefront title mapping"
        );
        fs::write(
            &path,
            original.replace(
                marker,
                "title: String::from(\"wrong FBA mounted public title\"),",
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
                && log.contains("generated FBA mounted public title")
                && log.contains("wrong FBA mounted public title"),
            "Expected FBA public mounted title regression assertion:\n{log}"
        );
        println!(
            "Disposable FBA storefront response regression rejected at the mounted public title assertion."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fba_public_mounted_preview_selects_only_named_detail_contract() {
        let default = preview(true, false);
        assert_eq!(default["positive"], default["negative"]["command"]);
        assert_eq!(default["external_services"], serde_json::json!([]));
        assert_eq!(default["postgres_positive"], serde_json::json!([]));
        let selected = preview(false, true);
        assert_eq!(
            selected["postgres_positive"],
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
    }
}
