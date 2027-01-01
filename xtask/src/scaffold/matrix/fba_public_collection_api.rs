use super::{GENERATED_POSTGRES_URL, Matrix, mounted_api, port_api, preview_cargo};
use anyhow::{Result, ensure};
use std::fs;

const OWNER: &str = "rustok-scaffold-matrix-fba-public-collection";
const STOREFRONT: &str = "rustok-scaffold-matrix-fba-public-collection-storefront";
const PORTS: &str = "rustok-scaffold-matrix-fba-public-collection-ports";
const GRAPHQL: &str = "generated_fba_public_graphql_contract";
const PG_GRAPHQL: &str = "postgres_generated_fba_public_graphql_contract";
const COLLECTION: &str = "tests::fba::generated_fba_public_mounted_collection_contract";
const PG_COLLECTION: &str = "tests::fba::postgres_generated_fba_public_mounted_collection_contract";
const DETAIL: &str = "tests::fba::generated_fba_public_mounted_detail_contract";
const NATIVE: &str = "rustok-scaffold-matrix-public-codec-storefront";
const NATIVE_DETAIL: &str = "tests::native::generated_public_mounted_detail_contract";
const LOCALE_ASSERTION: &str = "generated FBA public GraphQL Channel locale admission";
const FIXTURE: &[&str] = &[
    "scaffold_matrix_fba_public_collection",
    "--with-db",
    "--entity",
    "product",
    "--fba-resource",
    "Posts",
    "--ui",
    "storefront",
];
const NATIVE_FIXTURE: &[&str] = &[
    "scaffold_matrix_public_codec",
    "--with-db",
    "--entity",
    "product",
    "--ui",
    "storefront",
];
const OWNER_GRAPH: &[&str] = &[
    "-p",
    OWNER,
    "--no-default-features",
    "--features",
    "graphql",
    "--edges",
    "normal,build,dev",
    "--prefix",
    "none",
    "--format",
    "{p}",
];

fn graphql_args(case: &'static str, postgres: bool) -> Vec<&'static str> {
    let mut args = vec![
        "--locked",
        "-p",
        OWNER,
        "--no-default-features",
        "--features",
        "graphql",
        "--test",
        "fba_public_graphql",
        case,
        "--",
        "--exact",
    ];
    if postgres {
        args.push("--ignored");
    }
    args
}

pub(super) fn preview(offline: bool, postgres: bool) -> serde_json::Value {
    let cargo = |command, args: Vec<&str>| preview_cargo(offline, command, &args);
    serde_json::json!({
        "profile": "generated-fba-public-collection-api-tests-only",
        "fixtures": [FIXTURE, NATIVE_FIXTURE],
        "providers": ["actual FBA public GraphQL and Leptos JSON storefront handlers", "real owner RecordPort and registered exact localized Index reader", "explicit fixture-only browse windows and ranked candidates, not production Index/Search", "explicit fixture-local Channel-bound locale admission, effective policy and GraphQL quota"],
        "database": if postgres { "disposable SQLite and two supervised PostgreSQL databases" } else { "disposable SQLite" },
        "external_services": if postgres { vec![format!("explicit disposable PostgreSQL with CREATE DATABASE via {GENERATED_POSTGRES_URL}")] } else { Vec::new() },
        "dependency_graphs": [cargo("tree", OWNER_GRAPH.to_vec()), cargo("tree", mounted_api::tree_args(STOREFRONT)), cargo("tree", mounted_api::tree_args(NATIVE))],
        "feature_graph": cargo("tree", mounted_api::feature_args(STOREFRONT)),
        "positive": [cargo("test", graphql_args(GRAPHQL, false)), cargo("test", mounted_api::test_args(STOREFRONT,COLLECTION))],
        "affected_codec_and_fixture_regressions": [cargo("test", mounted_api::test_args(STOREFRONT,DETAIL)), cargo("test", mounted_api::test_args(NATIVE,NATIVE_DETAIL))],
        "postgres_positive": if postgres { vec![cargo("test", graphql_args(PG_GRAPHQL,true)), cargo("test", mounted_api::postgres_args(STOREFRONT,PG_COLLECTION))] } else { Vec::new() },
        "negative": [
            {"mutation":"replace disposable FBA GraphQL public title mapping","command":cargo("test", graphql_args(GRAPHQL,false)), "expected_failure":"generated FBA public GraphQL title"},
            {"mutation":"replace disposable FBA mounted collection title mapping","command":cargo("test", mounted_api::test_args(STOREFRONT,COLLECTION)), "expected_failure":"generated FBA mounted collection title"},
            {"mutation":"bypass disposable FBA Channel locale selection with raw client preference","command":cargo("test", graphql_args(GRAPHQL,false)), "expected_failure":LOCALE_ASSERTION}
        ]
    })
}

impl Matrix {
    pub(super) fn generated_fba_public_collection_api_tests(&self, postgres: bool) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        for args in [OWNER_GRAPH.to_vec(), mounted_api::tree_args(STOREFRONT)] {
            let output = self.cargo_process("tree").args(args).output()?;
            ensure!(
                output.status.success(),
                "FBA public dependency graph failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            port_api::assert_absent(
                &String::from_utf8(output.stdout)?,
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
        }
        let features = self
            .cargo_process("tree")
            .args(mounted_api::feature_args(STOREFRONT))
            .output()?;
        ensure!(features.status.success(), "FBA public feature tree failed");
        ensure!(
            !String::from_utf8(features.stdout)?.lines().any(|line| line
                .contains("feature \"test-transport-fallback\"")
                || [
                    format!("{OWNER} feature \"service\""),
                    format!("{OWNER} feature \"grpc-client\""),
                    format!("{PORTS} feature \"grpc-client\""),
                    format!("{PORTS} feature \"grpc-server\"")
                ]
                .iter()
                .any(|feature| line.contains(feature))),
            "FBA public fixture must use embedded durable owner"
        );

        let graphql = graphql_args(GRAPHQL, false);
        let mounted = mounted_api::test_args(STOREFRONT, COLLECTION);
        self.generated_api_case(GRAPHQL, &graphql)?;
        self.generated_api_case(COLLECTION, &mounted)?;
        if postgres {
            self.generated_api_case(PG_GRAPHQL, &graphql_args(PG_GRAPHQL, true))?;
            self.generated_api_case(
                PG_COLLECTION,
                &mounted_api::postgres_args(STOREFRONT, PG_COLLECTION),
            )?;
        }
        // These two exact old cases are exercised because the shared fixture
        // and generated storefront input codec changed; no other old tests run.
        self.generated_api_case(DETAIL, &mounted_api::test_args(STOREFRONT, DETAIL))?;
        self.generate_with_matching_previews(NATIVE_FIXTURE)?;
        // Scaffolding adds workspace members. Resolve this second fixture's
        // lockfile and inspect its actual dependency graph before --locked.
        let native_graph = self
            .cargo_process("tree")
            .args(mounted_api::tree_args(NATIVE))
            .output()?;
        ensure!(
            native_graph.status.success(),
            "Native codec dependency graph failed: {}",
            String::from_utf8_lossy(&native_graph.stderr)
        );
        port_api::assert_absent(
            &String::from_utf8(native_graph.stdout)?,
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
        self.generated_api_case(
            NATIVE_DETAIL,
            &mounted_api::test_args(NATIVE, NATIVE_DETAIL),
        )?;
        self.fba_public_collection_negative(
            "src/graphql/mod.rs",
            &graphql,
            GRAPHQL,
            "generated FBA public GraphQL title",
        )?;
        self.fba_public_collection_negative(
            "storefront/src/transport/native_server_adapter.rs",
            &mounted,
            COLLECTION,
            "generated FBA mounted collection title",
        )?;
        self.fba_public_locale_negative(&graphql)?;
        Ok(())
    }

    fn fba_public_locale_negative(&self, args: &[&str]) -> Result<()> {
        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join("src/services/record/public_list.rs");
        let original = fs::read_to_string(&path)?;
        let marker = "let locale = SiteLocaleAdmission::resolve(\n        Some(admission),\n        locale,\n        Some(&request.locale),\n        admission.default_locale(),\n    );";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one FBA Channel locale selection"
        );
        fs::write(
            &path,
            original.replace(
                marker,
                "let locale = locale.unwrap_or(admission.default_locale()).to_owned();",
            ),
        )?;
        let result = self.cargo_process("test").args(args).output();
        fs::write(path, original)?;
        let result = result?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            !result.status.success()
                && log.contains(&format!("test {GRAPHQL} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(LOCALE_ASSERTION),
            "Expected FBA public Channel locale assertion, not an unrelated failure:\n{log}"
        );
        println!("Disposable FBA public locale regression rejected at {LOCALE_ASSERTION}.");
        Ok(())
    }

    fn fba_public_collection_negative(
        &self,
        relative: &str,
        args: &[&str],
        case: &str,
        assertion: &str,
    ) -> Result<()> {
        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join(relative);
        let original = fs::read_to_string(&path)?;
        let marker = "title: record.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one public title mapping in {relative}"
        );
        fs::write(
            &path,
            original.replace(
                marker,
                "title: String::from(\"wrong FBA public collection title\"),",
            ),
        )?;
        let result = self.cargo_process("test").args(args).output();
        fs::write(path, original)?;
        let result = result?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            !result.status.success()
                && log.contains(&format!("test {case} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(assertion)
                && log.contains("wrong FBA public collection title"),
            "Expected FBA public title assertion in {relative}:\n{log}"
        );
        println!("Disposable FBA public title regression rejected at {assertion}.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collection_preview_names_only_new_cases_and_affected_codec_regressions() {
        let default = preview(true, false);
        assert_eq!(default["positive"].as_array().unwrap().len(), 2);
        assert_eq!(default["dependency_graphs"].as_array().unwrap().len(), 3);
        assert_eq!(
            default["affected_codec_and_fixture_regressions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(default["postgres_positive"], serde_json::json!([]));
        assert_eq!(default["positive"][0], default["negative"][0]["command"]);
        assert_eq!(default["positive"][1], default["negative"][1]["command"]);
        assert_eq!(default["negative"].as_array().unwrap().len(), 3);
        assert_eq!(default["positive"][0], default["negative"][2]["command"]);
        assert_eq!(default["negative"][2]["expected_failure"], LOCALE_ASSERTION);
        let selected = preview(false, true);
        assert_eq!(
            selected["postgres_positive"][0],
            serde_json::json!([
                "cargo",
                "test",
                "--locked",
                "-p",
                OWNER,
                "--no-default-features",
                "--features",
                "graphql",
                "--test",
                "fba_public_graphql",
                PG_GRAPHQL,
                "--",
                "--exact",
                "--ignored"
            ])
        );
        assert_eq!(selected["postgres_positive"].as_array().unwrap().len(), 2);
    }
}
