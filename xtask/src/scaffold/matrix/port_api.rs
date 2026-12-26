use super::Matrix;
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

const OWNER: &str = "rustok-scaffold-matrix-port-api";
const PORTS: &str = "rustok-scaffold-matrix-port-api-ports";
const CASE: &str = "embedded_record_port_preserves_authority_revision_and_replay";
const POSTGRES_CASE: &str = "postgres_embedded_record_port_preserves_authority_revision_and_replay";
const FIXTURE: &[&str] = &[
    "scaffold_matrix_port_api",
    "--with-db",
    "--entity",
    "record",
    "--local-records",
    "--fba-resource",
    "Posts",
    "--fba-embedded",
];
const TEST_ARGS: &[&str] = &[
    "--locked",
    "-p",
    OWNER,
    "--no-default-features",
    "--test",
    "embedded_record_port",
    CASE,
    "--",
    "--exact",
];
const OWNER_GRAPH: &[&str] = &[
    "-p",
    OWNER,
    "--no-default-features",
    "--edges",
    "normal,build,dev",
    "--prefix",
    "none",
    "--format",
    "{p}",
];

fn postgres_test_args() -> Vec<&'static str> {
    let mut args = TEST_ARGS
        .iter()
        .map(|arg| if *arg == CASE { POSTGRES_CASE } else { *arg })
        .collect::<Vec<_>>();
    args.push("--ignored");
    args
}

pub(super) fn external_graph(manifest: &str) -> Vec<&str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--edges",
        "normal,build",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]
}

pub(super) fn preview(offline: bool, postgres: bool) -> serde_json::Value {
    let cargo = |subcommand: &str, args: &[&str]| {
        let mut command = vec!["cargo".to_owned(), subcommand.to_owned()];
        if offline {
            command.push("--offline".to_owned());
        }
        command.extend(args.iter().map(|arg| (*arg).to_owned()));
        command
    };
    let manifest = "<disposable>/portable-consumer/Cargo.toml";
    serde_json::json!({
        "profile": "generated-port-api-tests-only",
        "fixture": FIXTURE,
        "providers": ["migrated embedded owner RecordPort", "explicit service actor and tenant allowlist", "owner receipts and local records"],
        "database": if postgres { "disposable in-memory SQLite and one exclusively created PostgreSQL database" } else { "disposable in-memory SQLite" },
        "external_services": if postgres { vec![format!("explicit disposable PostgreSQL with CREATE DATABASE via {}", super::GENERATED_POSTGRES_URL)] } else { Vec::new() },
        "consumer_source": "tests/record/port_consumer.rs",
        "consumer_check": cargo("check", &["--manifest-path", manifest]),
        "consumer_graph": cargo("tree", &external_graph(manifest)),
        "owner_graph": cargo("tree", OWNER_GRAPH),
        "positive": cargo("test", TEST_ARGS),
        "postgres_positive": if postgres { vec![cargo("test", &postgres_test_args())] } else { Vec::new() },
        "negative": { "mutation": "replace owner returned title in disposable source", "command": cargo("test", TEST_ARGS), "expected_failure": "generated RecordPort create response title" }
    })
}

pub(super) fn assert_absent(graph: &str, forbidden: &[&str]) -> Result<()> {
    for package in forbidden {
        ensure!(
            !graph
                .lines()
                .any(|line| line.split_whitespace().next() == Some(*package)),
            "Portable consumer graph resolved forbidden dependency {package}"
        );
    }
    Ok(())
}

impl Matrix {
    /// Reuse the actual generated consumer function, not a second smoke
    /// implementation. It is compiled as a separate crate with only the
    /// published port and foundational argument types.
    pub(super) fn check_generated_port_consumer(
        &self,
        scratch: &Path,
        owner: &str,
        ports: &str,
    ) -> Result<()> {
        self.check_port_consumer(scratch, owner, ports, false)
    }

    pub(super) fn check_generated_remote_port_consumer(
        &self,
        scratch: &Path,
        owner: &str,
        ports: &str,
    ) -> Result<()> {
        self.check_port_consumer(scratch, owner, ports, true)
    }

    fn check_port_consumer(
        &self,
        scratch: &Path,
        owner: &str,
        ports: &str,
        remote: bool,
    ) -> Result<()> {
        let consumer = scratch.join(if remote {
            "remote-consumer"
        } else {
            "portable-consumer"
        });
        fs::create_dir(&consumer)?;
        fs::create_dir(consumer.join("src"))?;
        fs::copy(self.source.join("Cargo.lock"), consumer.join("Cargo.lock"))?;
        let workspace: toml::Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        let uuid = workspace["workspace"]["dependencies"]["uuid"]["version"]
            .as_str()
            .context("Workspace uuid version is missing")?;
        let features = if remote {
            ", features = [\"grpc-client\"]"
        } else {
            ""
        };
        let mut manifest = format!(
            "[workspace]\n[package]\nname = \"scaffold-port-consumer\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[dependencies]\n{ports} = {{ path = \"../ws/crates/modules/{owner}/ports\", default-features = false{features} }}\nrustok-api = {{ path = \"../ws/crates/libs/rustok-api\", default-features = false }}\nuuid = {{ version = \"{uuid}\", features = [\"v4\"] }}\n"
        );
        if remote {
            let tonic = workspace["workspace"]["dependencies"]["tonic"]
                .as_str()
                .context("Workspace tonic version is missing")?;
            manifest.push_str(&format!(
                "tonic = {{ version = {tonic:?}, default-features = false, features = [\"tls-ring\"] }}\n"
            ));
        }
        // A path dependency does not inherit workspace patches from its own workspace.
        if let Some(patches) = workspace
            .get("patch")
            .and_then(|patch| patch.get("crates-io"))
        {
            for name in ["fluent-bundle", "fluent-syntax"] {
                if let Some(path) = patches
                    .get(name)
                    .and_then(|entry| entry.get("path"))
                    .and_then(toml::Value::as_str)
                {
                    if !manifest.contains("[patch.crates-io]") {
                        manifest.push_str("\n[patch.crates-io]\n");
                    }
                    let path = toml::Value::String(format!("../ws/{path}"));
                    manifest.push_str(&format!("{name} = {{ path = {path} }}\n"));
                }
            }
        }
        fs::write(consumer.join("Cargo.toml"), manifest)?;
        let source = self
            .source
            .join("crates/modules")
            .join(owner)
            .join("tests/record/port_consumer.rs");
        fs::copy(&source, consumer.join("src/lib.rs"))?;
        if remote {
            fs::copy(
                source.with_file_name("remote_consumer.rs"),
                consumer.join("src/remote_consumer.rs"),
            )?;
            use std::io::Write as _;
            fs::OpenOptions::new()
                .append(true)
                .open(consumer.join("src/lib.rs"))?
                .write_all(b"\npub mod remote_consumer;\n")?;
        }
        let manifest = consumer.join("Cargo.toml");
        let manifest = manifest
            .to_str()
            .context("Consumer manifest path is not UTF-8")?;
        self.cargo("check", &["--manifest-path", manifest])?;
        let tree = self
            .cargo_process("tree")
            .args(external_graph(manifest))
            .output()?;
        ensure!(
            tree.status.success(),
            "Cannot resolve portable consumer dependencies: {}",
            String::from_utf8_lossy(&tree.stderr)
        );
        let graph = String::from_utf8(tree.stdout)?;
        ensure!(
            graph
                .lines()
                .any(|line| line.split_whitespace().next() == Some(ports)),
            "Consumer omitted published port"
        );
        assert_absent(
            &graph,
            &[
                owner,
                "sea-orm",
                "sqlx",
                "sqlx-core",
                "rustok-core",
                "rustok-runtime",
                "rustok-outbox-storage",
                "async-graphql",
                "leptos",
                "rustok-server",
            ],
        )?;
        if remote {
            ensure!(
                graph
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some("tonic")),
                "Remote consumer omitted gRPC transport"
            );
            let features = self
                .cargo_process("tree")
                .args([
                    "--locked",
                    "--manifest-path",
                    manifest,
                    "--edges",
                    "features",
                    "--prefix",
                    "none",
                ])
                .output()?;
            ensure!(
                features.status.success(),
                "Remote consumer feature graph failed"
            );
            let features = String::from_utf8(features.stdout)?;
            ensure!(
                features
                    .lines()
                    .any(|line| line.contains(&format!("{ports} feature \"grpc-client\""))),
                "Independent consumer omitted gRPC client feature"
            );
            ensure!(
                !features
                    .lines()
                    .any(|line| line.contains(&format!("{ports} feature \"grpc-server\""))),
                "Independent remote consumer selected owner-side gRPC server"
            );
            println!(
                "Independent generated gRPC RecordPort consumer compiles without owner, storage or host packages."
            );
        } else {
            assert_absent(&graph, &["tonic", "prost", "axum"])?;
            println!(
                "Independent generated RecordPort consumer compiles without owner, storage, host or network adapters."
            );
        }
        Ok(())
    }

    pub(super) fn generated_port_api_tests(&self, scratch: &Path, postgres: bool) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        let owner = self.source.join("crates/modules").join(OWNER);
        for path in [
            "src/graphql",
            "src/bin/service.rs",
            "ports/src/grpc",
            "admin",
            "storefront",
        ] {
            ensure!(
                !owner.join(path).exists(),
                "Port-only scaffold unexpectedly generated {path}"
            );
        }
        let graph = self.cargo_process("tree").args(OWNER_GRAPH).output()?;
        ensure!(
            graph.status.success(),
            "Generated owner graph failed: {}",
            String::from_utf8_lossy(&graph.stderr)
        );
        let graph = String::from_utf8(graph.stdout)?;
        assert_absent(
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
            ],
        )?;
        self.check_generated_port_consumer(scratch, OWNER, PORTS)?;
        self.generated_api_case(CASE, TEST_ARGS)?;
        if postgres {
            self.generated_api_case(POSTGRES_CASE, &postgres_test_args())?;
        }
        let repository = owner.join("src/services/record/repository/mod.rs");
        let original = fs::read_to_string(&repository)
            .context("Read the generated owner repository for the disposable negative control")?;
        let marker = "title: chosen.title.clone(),";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one owner title mapping"
        );
        fs::write(
            &repository,
            original.replace(
                marker,
                "title: String::from(\"wrong generated port response title\"),",
            ),
        )?;
        let broken = self.cargo_process("test").args(TEST_ARGS).output();
        fs::write(repository, original)?;
        let broken = broken?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&broken.stdout),
            String::from_utf8_lossy(&broken.stderr)
        );
        ensure!(
            !broken.status.success()
                && log.contains(&format!("test {CASE} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains("generated RecordPort create response title")
                && log.contains("wrong generated port response title"),
            "Expected the generated RecordPort title assertion to fail:\n{log}"
        );
        println!(
            "Disposable RecordPort response regression rejected by the generated consumer title assertion."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_api_preview_selects_named_owner_and_consumer() {
        let plan = preview(true, false);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        assert_eq!(
            plan["positive"],
            serde_json::json!([
                "cargo",
                "test",
                "--offline",
                "--locked",
                "-p",
                OWNER,
                "--no-default-features",
                "--test",
                "embedded_record_port",
                CASE,
                "--",
                "--exact"
            ])
        );
        assert_eq!(plan["external_services"], serde_json::json!([]));
        assert_eq!(plan["consumer_source"], "tests/record/port_consumer.rs");
        assert_eq!(plan["postgres_positive"], serde_json::json!([]));
    }

    #[test]
    fn portable_api_postgres_preview_runs_only_explicit_ignored_contract() {
        let plan = preview(false, true);
        assert_eq!(
            plan["postgres_positive"],
            serde_json::json!([[
                "cargo",
                "test",
                "--locked",
                "-p",
                OWNER,
                "--no-default-features",
                "--test",
                "embedded_record_port",
                POSTGRES_CASE,
                "--",
                "--exact",
                "--ignored"
            ]])
        );
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        assert_eq!(plan["external_services"].as_array().unwrap().len(), 1);
        assert!(
            plan["external_services"][0]
                .as_str()
                .unwrap()
                .contains(super::super::GENERATED_POSTGRES_URL)
        );
    }
}
