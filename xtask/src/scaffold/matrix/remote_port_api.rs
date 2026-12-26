use super::{GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo};
use anyhow::{Result, ensure};
use std::{fs, path::Path};

pub(super) const OWNER: &str = "rustok-scaffold-matrix-remote-port-api";
pub(super) const PORTS: &str = "rustok-scaffold-matrix-remote-port-api-ports";
const CASE: &str = "postgres_generated_remote_record_port_contract";
const TLS_CASE: &str = "postgres_generated_remote_tls_contract";
const TLS_CASE_ARGS: &[&str] = &[
    "--locked",
    "-p",
    OWNER,
    "--no-default-features",
    "--features",
    "service,grpc-client",
    "--test",
    "remote_record_tls",
    TLS_CASE,
    "--",
    "--exact",
    "--ignored",
];
pub(super) const FIXTURE: &[&str] = &[
    "scaffold_matrix_remote_port_api",
    "--with-db",
    "--entity",
    "record",
    "--local-records",
    "--fba-resource",
    "Posts",
];
const CASE_ARGS: &[&str] = &[
    "--locked",
    "-p",
    OWNER,
    "--no-default-features",
    "--features",
    "service,grpc-client",
    "--test",
    "remote_record_port",
    CASE,
    "--",
    "--exact",
    "--ignored",
];
const GRAPH_ARGS: &[&str] = &[
    "-p",
    OWNER,
    "--no-default-features",
    "--features",
    "service,grpc-client",
    "--edges",
    "normal,build,dev",
    "--prefix",
    "none",
    "--format",
    "{p}",
];

pub(super) fn preview(offline: bool, postgres: bool, tls: bool) -> serde_json::Value {
    let cargo = |command: &str, args: &[&str]| preview_cargo(offline, command, args);
    let manifest = "<disposable>/remote-consumer/Cargo.toml";
    let positive = cargo("test", if tls { TLS_CASE_ARGS } else { CASE_ARGS });
    let mut requirements = vec![
        format!("explicit disposable PostgreSQL with CREATE DATABASE via {GENERATED_POSTGRES_URL}"),
        "supervised generated gRPC child on loopback only".to_owned(),
    ];
    if tls {
        requirements
            .push("OpenSSL req/x509, ephemeral fixture-only CA and server identities".to_owned());
    }
    let negative = if tls {
        serde_json::json!({
            "within_positive_case": ["absent and partial server TLS configuration", "wrong CA",
                "wrong hostname", "plaintext and public-root fallback", "wrong service token",
                "retired CA after real owner restart", "no denied record or receipt side effects"],
        })
    } else {
        serde_json::json!({ "mutation": "replace disposable gRPC decoded title", "command": positive,
            "expected_failure": "generated RecordPort create response title" })
    };
    serde_json::json!({
        "profile": if tls { "generated-remote-tls-api-tests-only" } else { "generated-remote-port-api-tests-only" },
        "fixture": FIXTURE,
        "requires_postgres": true,
        "postgres_selected": postgres,
        "external_services": requirements,
        "providers": ["published RecordPort and independent gRPC client binding", "real generated owner service and migrated PostgreSQL", "explicit actor and two tenant allowlists", "durable owner operation receipts"],
        "consumer_sources": ["tests/record/port_consumer.rs", "tests/record/remote_consumer.rs"],
        "consumer_check": cargo("check", &["--manifest-path", manifest]),
        "consumer_graph": cargo("tree", &port_api::external_graph(manifest)),
        "consumer_feature_graph": cargo("tree", &["--locked", "--manifest-path", manifest, "--edges", "features", "--prefix", "none"]),
        "owner_graph": cargo("tree", GRAPH_ARGS),
        "positive": positive,
        "negative": negative
    })
}

impl Matrix {
    pub(super) fn generated_remote_port_api_tests(&self, scratch: &Path, tls: bool) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        let tree = self.cargo_process("tree").args(GRAPH_ARGS).output()?;
        ensure!(
            tree.status.success(),
            "Remote owner graph failed: {}",
            String::from_utf8_lossy(&tree.stderr)
        );
        let graph = String::from_utf8(tree.stdout)?;
        port_api::assert_absent(
            &graph,
            &[
                "rustok-server",
                "rustok-distribution",
                "rustok-admin",
                "rustok-storefront",
                "rustok-blog",
                "rustok-forum",
                "rustok-accounting",
                "rustok-product",
                "async-graphql",
                "leptos",
                "rustok-index",
                "rustok-search",
            ],
        )?;
        self.check_generated_remote_port_consumer(scratch, OWNER, PORTS)?;
        if tls {
            self.generated_api_case(TLS_CASE, TLS_CASE_ARGS)?;
            println!(
                "Generated TLS RecordPort contract passed; trust, identity and plaintext refusals and durable replay verified."
            );
            return Ok(());
        }
        self.generated_api_case(CASE, CASE_ARGS)?;
        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join("ports/src/grpc/client.rs");
        let original = fs::read_to_string(&path)?;
        let marker = "title: record.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one gRPC client title mapping"
        );
        fs::write(
            &path,
            original.replace(
                marker,
                "title: String::from(\"wrong generated remote title\"),",
            ),
        )?;
        let result = self.cargo_process("test").args(CASE_ARGS).output();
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
                && log.contains("generated RecordPort create response title")
                && log.contains("wrong generated remote title"),
            "Expected gRPC client response title assertion:\n{log}"
        );
        println!(
            "Disposable gRPC client response regression rejected by the generated portable consumer title assertion."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_preview_selects_explicit_postgres_and_independent_client() {
        let plan = preview(true, false, false);
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["postgres_selected"], false);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        let selected = preview(false, true, false);
        assert_eq!(
            selected["positive"],
            serde_json::json!([
                "cargo",
                "test",
                "--locked",
                "-p",
                OWNER,
                "--no-default-features",
                "--features",
                "service,grpc-client",
                "--test",
                "remote_record_port",
                CASE,
                "--",
                "--exact",
                "--ignored"
            ])
        );
        assert_eq!(selected["consumer_sources"].as_array().unwrap().len(), 2);
        assert_eq!(selected["postgres_selected"], true);
    }

    #[test]
    fn tls_preview_is_opt_in_and_names_only_the_real_tls_case() {
        let plan = preview(true, false, true);
        assert_eq!(plan["profile"], "generated-remote-tls-api-tests-only");
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["postgres_selected"], false);
        assert_eq!(
            plan["positive"],
            serde_json::json!(preview_cargo(true, "test", TLS_CASE_ARGS))
        );
        assert!(
            plan["external_services"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value.as_str().unwrap().contains("OpenSSL"))
        );
        assert!(
            plan["negative"]["within_positive_case"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == "wrong hostname")
        );
        assert!(plan["negative"].get("command").is_none());
    }
}
