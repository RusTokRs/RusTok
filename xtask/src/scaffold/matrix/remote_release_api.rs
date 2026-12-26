use super::{
    GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo,
    remote_port_api::{FIXTURE, OWNER, PORTS},
    selected_public_projection_api as shared,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use toml::{Table, Value};

pub(super) const OWNER_BIN: &str = "rustok-scaffold-matrix-remote-port-api-service";
pub(super) const CLIENT_BIN: &str = "scaffold-release-consumer";
const CASE: &str = "postgres_generated_remote_release_artifact_contract";
pub(super) const CLIENT: &str = include_str!("remote_release_client.rs.in");
pub(super) const SUPERVISOR: &str = include_str!("remote_release_supervisor.rs.in");
const OWNER_GRAPH: &[&str] = &[
    "-p",
    OWNER,
    "--no-default-features",
    "--features",
    "service",
    "--edges",
    "normal,build",
    "--prefix",
    "none",
    "--format",
    "{p}",
];
const OWNER_BUILD: &[&str] = &[
    "--locked",
    "--release",
    "-p",
    OWNER,
    "--no-default-features",
    "--features",
    "service",
    "--bin",
    OWNER_BIN,
    "--message-format=json-render-diagnostics",
];

fn client_build(manifest: &str) -> Vec<&str> {
    vec![
        "--locked",
        "--release",
        "--manifest-path",
        manifest,
        "--bin",
        CLIENT_BIN,
        "--message-format=json-render-diagnostics",
    ]
}

fn test_args(manifest: &str) -> Vec<&str> {
    vec![
        "--locked",
        "--release",
        "--manifest-path",
        manifest,
        "--test",
        "release_artifacts",
        CASE,
        "--",
        "--exact",
        "--ignored",
    ]
}

pub(super) fn preview(offline: bool, postgres: bool) -> Json {
    let consumer = "<disposable>/release-consumer/Cargo.toml";
    let supervisor = "<disposable>/release-supervisor/Cargo.toml";
    json!({
        "profile": "generated-remote-release-api-tests-only",
        "fixture": FIXTURE, "requires_postgres": true, "postgres_selected": postgres,
        "external_services": [format!("disposable PostgreSQL via {GENERATED_POSTGRES_URL}"), "OpenSSL ephemeral private CA, supervised loopback TLS"],
        "owner_graph": preview_cargo(offline, "tree", OWNER_GRAPH),
        "consumer_graph": preview_cargo(offline, "tree", &port_api::external_graph(consumer)),
        "owner_release": preview_cargo(offline, "build", OWNER_BUILD),
        "consumer_release": preview_cargo(offline, "build", &client_build(consumer)),
        "positive": preview_cargo(offline, "test", &test_args(supervisor)),
        "artifacts": "Cargo-identified release executables, isolated runtime directories, byte-count and SHA-256 manifest, no runtime Cargo or source lookup",
        "negative": ["tampered artifact refused before spawn", "owner rejects unmigrated DB", "retired CA and credential denied after redeployment"],
        "boundary": "isolated release artifacts only; not remote cloud deployment, signed registry package or production PKI"
    })
}

pub(super) fn manifest(workspace: &Value, supervisor: bool) -> Result<String> {
    let name = if supervisor {
        "scaffold-release-supervisor"
    } else {
        CLIENT_BIN
    };
    let mut result: Table = toml::from_str(&format!(
        "[workspace]\n[package]\nname = {name:?}\nversion = \"0.0.0\"\nedition = \"2024\"\n"
    ))?;
    let mut deps = Table::new();
    let names = if supervisor {
        &[
            "rustok-core",
            "rustok-migrations",
            "rustok-test-utils",
            "rustok-outbox-storage",
            "sea-orm",
            "sea-orm-migration",
            "uuid",
            "tokio",
            "serde_json",
            "tempfile",
            "sha2",
            "hex",
        ][..]
    } else {
        &["rustok-api", "uuid", "tokio", "serde_json"][..]
    };
    for name in names {
        deps.insert((*name).into(), shared::dependency(workspace, name, &[])?);
    }
    if supervisor {
        deps.insert(OWNER.into(), shared::path_dependency(OWNER, "", &[]));
    } else {
        deps.insert(
            PORTS.into(),
            shared::path_dependency(OWNER, "/ports", &["grpc-client"]),
        );
    }
    result.insert("dependencies".into(), Value::Table(deps));
    // External crates do not inherit patches from the owner's workspace.
    if let Some(patches) = workspace.get("patch").and_then(|v| v.get("crates-io")) {
        let mut patches = patches.clone();
        for (_, entry) in patches
            .as_table_mut()
            .context("Invalid workspace patches")?
        {
            if let Some(Value::String(path)) = entry.as_table_mut().and_then(|t| t.get_mut("path"))
            {
                *path = format!("../ws/{path}");
            }
        }
        result.insert(
            "patch".into(),
            Value::Table(Table::from_iter([("crates-io".into(), patches)])),
        );
    }
    Ok(toml::to_string_pretty(&result)?)
}

pub(super) fn verify_port_features(graph: &str, required: &str, forbidden: &str) -> Result<()> {
    let mut resolved = std::collections::BTreeSet::new();
    for line in graph.lines() {
        let Some((package, features)) = line.split_once('|') else {
            continue;
        };
        if package.split_whitespace().next() == Some(PORTS) {
            resolved.extend(
                features
                    .trim_end_matches(" (*)")
                    .split(',')
                    .filter(|f| !f.is_empty()),
            );
        }
    }
    ensure!(
        resolved.contains(required) && !resolved.contains(forbidden),
        "Release feature boundary requires {required}, forbids {forbidden}; actual: {resolved:?}"
    );
    println!("Release port features: {resolved:?}");
    Ok(())
}

pub(super) fn sha256(path: &Path) -> Result<String> {
    Ok(hex::encode(Sha256::digest(fs::read(path)?)))
}

pub(super) fn stage(executable: &Path, path: &Path) -> Result<Json> {
    let source_digest = sha256(executable)?;
    fs::create_dir_all(path.parent().context("Artifact has no parent")?)?;
    fs::copy(executable, path)?;
    ensure!(
        sha256(path)? == source_digest,
        "Release artifact changed during staging"
    );
    Ok(json!({"sha256": source_digest, "size": fs::metadata(path)?.len()}))
}

impl Matrix {
    /// Resolve the copied workspace lock once, then build the exact named
    /// binary from Cargo's executable artifact message, never from a guessed
    /// target path or a debug executable left by another profile.
    fn build_release_artifact(&self, args: &[&str], name: &str) -> Result<PathBuf> {
        self.build_named_artifact(self.cargo_process("build").args(args), name, "release")
    }

    pub(super) fn build_named_artifact(
        &self,
        command: &mut std::process::Command,
        name: &str,
        profile: &str,
    ) -> Result<PathBuf> {
        let result = command.output()?;
        ensure!(
            result.status.success(),
            "Cargo build {name} failed:\n{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        let mut matches = Vec::new();
        for line in String::from_utf8(result.stdout)?.lines() {
            let Ok(artifact) = serde_json::from_str::<Json>(line) else {
                continue;
            };
            if artifact["reason"] == "compiler-artifact"
                && artifact["target"]["name"] == name
                && artifact["target"]["kind"] == json!(["bin"])
            {
                if let Some(path) = artifact["executable"].as_str() {
                    matches.push(fs::canonicalize(path)?);
                }
            }
        }
        ensure!(
            matches.len() == 1,
            "Expected exactly one named Cargo executable {name}"
        );
        let path = matches.pop().unwrap();
        ensure!(
            path.starts_with(fs::canonicalize(&self.target)?.join(profile)),
            "Unexpected Cargo artifact profile location"
        );
        println!("Built {profile} executable {name}");
        Ok(path)
    }

    fn release_graph(&self, args: &[&str]) -> Result<String> {
        let output = self.cargo_process("tree").args(args).output()?;
        ensure!(
            output.status.success(),
            "Release graph failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?)
    }

    pub(super) fn generated_remote_release_api_tests(&self, scratch: &Path) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        let workspace: Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        let generated = self.source.join("crates/modules").join(OWNER);
        let consumer = scratch.join("release-consumer");
        let supervisor = scratch.join("release-supervisor");
        for (path, is_supervisor) in [(&consumer, false), (&supervisor, true)] {
            fs::create_dir_all(path.join("src"))?;
            fs::write(
                path.join("Cargo.toml"),
                manifest(&workspace, is_supervisor)?,
            )?;
            fs::copy(self.source.join("Cargo.lock"), path.join("Cargo.lock"))?;
        }
        fs::copy(
            generated.join("tests/record/port_consumer.rs"),
            consumer.join("src/lib.rs"),
        )?;
        fs::write(consumer.join("src/main.rs"), CLIENT)?;
        fs::write(supervisor.join("src/lib.rs"), "")?;
        fs::create_dir_all(supervisor.join("tests/support"))?;
        fs::write(supervisor.join("tests/release_artifacts.rs"), SUPERVISOR)?;
        for file in ["fixtures.rs", "tls_identity.rs"] {
            fs::copy(
                generated.join("tests/record").join(file),
                supervisor.join("tests/support").join(file),
            )?;
        }

        let owner_graph = self.release_graph(OWNER_GRAPH)?;
        port_api::assert_absent(
            &owner_graph,
            &[
                "rustok-server",
                "rustok-distribution",
                "rustok-admin",
                "rustok-storefront",
                "rustok-blog",
                "rustok-product",
                "async-graphql",
                "leptos",
                "rustok-index",
                "rustok-search",
            ],
        )?;
        let consumer_manifest = consumer.join("Cargo.toml");
        let consumer_manifest = consumer_manifest
            .to_str()
            .context("Invalid consumer manifest path")?;
        let args = port_api::external_graph(consumer_manifest);
        self.release_graph(&args[1..])?;
        let graph = self.release_graph(&args)?;
        ensure!(
            graph
                .lines()
                .any(|l| l.split_whitespace().next() == Some(PORTS)),
            "Missing independent port consumer"
        );
        port_api::assert_absent(
            &graph,
            &[
                OWNER,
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
        // Report actual resolved production features, not feature-edge labels:
        // root feature forwarding may be absent from a forward-edge tree.
        let features = self.release_graph(&[
            "--locked",
            "--manifest-path",
            consumer_manifest,
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}|{f}",
        ])?;
        verify_port_features(&features, "grpc-client", "grpc-server")?;
        let owner_features = self.release_graph(&[
            "--locked",
            "-p",
            OWNER,
            "--no-default-features",
            "--features",
            "service",
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}|{f}",
        ])?;
        verify_port_features(&owner_features, "grpc-server", "grpc-client")?;
        println!("Release graphs admit independent server-only and client-only binaries.");
        let owner_binary = self.build_release_artifact(OWNER_BUILD, OWNER_BIN)?;
        let consumer_binary =
            self.build_release_artifact(&client_build(consumer_manifest), CLIENT_BIN)?;
        let bundle = scratch.join("release-deployment");
        let owner = stage(
            &owner_binary,
            &bundle
                .join("owner")
                .join(format!("owner{}", std::env::consts::EXE_SUFFIX)),
        )?;
        let client = stage(
            &consumer_binary,
            &bundle
                .join("consumer")
                .join(format!("consumer{}", std::env::consts::EXE_SUFFIX)),
        )?;
        let evidence = json!({"profile": "release", "owner": owner, "consumer": client, "owner_lock_sha256":sha256(&self.source.join("Cargo.lock"))?, "consumer_lock_sha256":sha256(&consumer.join("Cargo.lock"))?});
        fs::write(
            bundle.join("manifest.json"),
            serde_json::to_vec_pretty(&evidence)?,
        )?;
        println!("Release artifacts: {evidence}");
        let supervisor_manifest = supervisor.join("Cargo.toml");
        let supervisor_manifest = supervisor_manifest
            .to_str()
            .context("Invalid supervisor manifest path")?;
        self.release_graph(&port_api::external_graph(supervisor_manifest)[1..])?;
        let graph = self.release_graph(&port_api::external_graph(supervisor_manifest))?;
        port_api::assert_absent(
            &graph,
            &[
                "rustok-server",
                "rustok-distribution",
                "rustok-admin",
                "rustok-storefront",
                "rustok-blog",
                "rustok-product",
                "async-graphql",
                "leptos",
            ],
        )?;
        let result = self
            .cargo_process("test")
            .args(test_args(supervisor_manifest))
            .env("RUSTOK_SCAFFOLD_RELEASE_BUNDLE", fs::canonicalize(&bundle)?)
            .output()?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        ensure!(
            result.status.success()
                && log.contains(&format!("test {CASE} ... ok"))
                && log.contains("test result: ok. 1 passed; 0 failed"),
            "Release artifact runtime failed:\n{log}"
        );
        println!("Generated API contract {CASE}: 1 passed, 0 failed.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_release_manifests_and_preview() {
        let workspace: Value = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let client: Value = toml::from_str(&manifest(&workspace, false).unwrap()).unwrap();
        let supervisor: Value = toml::from_str(&manifest(&workspace, true).unwrap()).unwrap();
        assert!(client["dependencies"].get(OWNER).is_none());
        assert!(client["dependencies"].get("sea-orm").is_none());
        assert_eq!(
            client["dependencies"][PORTS]["features"][0].as_str(),
            Some("grpc-client")
        );
        assert!(supervisor["dependencies"].get(OWNER).is_some());
        assert!(supervisor["dependencies"].get(PORTS).is_none());
        let plan = preview(false, true);
        assert!(plan["owner_release"].to_string().contains("--release"));
        assert!(plan["consumer_release"].to_string().contains("--locked"));
        assert!(plan["positive"].to_string().contains(CASE));
        verify_port_features(
            &format!("{PORTS} v0.1.0|default,grpc-server"),
            "grpc-server",
            "grpc-client",
        )
        .unwrap();
        assert!(
            verify_port_features(
                &format!("{PORTS} v0.1.0|grpc-server,grpc-client (*)"),
                "grpc-server",
                "grpc-client"
            )
            .is_err()
        );
        syn::parse_file(CLIENT).unwrap();
        syn::parse_file(SUPERVISOR).unwrap();
    }
}
