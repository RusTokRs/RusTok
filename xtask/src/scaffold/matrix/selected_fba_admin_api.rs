use super::{
    GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo,
    selected_fba_public_projection_api::select_remote, selected_public_projection_api as shared,
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command};
use toml::Value;

pub(super) const OWNER: &str = "rustok-scaffold-matrix-fba-projection-api";
pub(super) const SLUG: &str = "scaffold_matrix_fba_projection_api";
pub(super) const ADMIN: &str = "rustok-scaffold-matrix-fba-projection-api-admin";
pub(super) const PORTS: &str = "rustok-scaffold-matrix-fba-projection-api-ports";
const CASE: &str = "postgres_selected_remote_admin_transport";
const TLS_CASE: &str = "postgres_selected_remote_admin_tls_transport";
const TLS_SOURCE: &str = include_str!("selected_fba_admin_tls_fixture.rs.in");
const TLS_IDENTITY: &str = include_str!("../fba/tls_identity.rs.in");
pub(super) const FIXTURE: &[&str] = &[
    SLUG,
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
const SOURCE: &str = include_str!("selected_fba_admin_fixture.rs.in");
pub(super) const SUPPORT: &str = include_str!("selected_fba_admin_support.rs.in");
pub(super) const WIRE: &str = include_str!("selected_fba_admin_wire.rs.in");
const FAILURE: &str = "generated remote admin mounted title";
const WRONG_TITLE: &str = "wrong remote admin title";

pub(super) fn manifest(workspace: &Value) -> Result<String> {
    let mut manifest: Value =
        toml::from_str(&shared::harness_manifest(workspace, OWNER, SLUG, true)?)?;
    manifest["package"]["name"] = Value::String("scaffold-selected-remote-admin".into());
    let deps = manifest["dependencies"]
        .as_table_mut()
        .context("Missing dependencies")?;
    for name in [
        format!("{OWNER}-storefront"),
        "rustok-index".into(),
        "rustok-search".into(),
        "rustok-outbox".into(),
        "rustok-channel".into(),
    ] {
        deps.remove(&name);
    }
    deps.insert(
        ADMIN.into(),
        shared::path_dependency(OWNER, "/admin", &["ssr"]),
    );
    deps.get_mut("rustok-core")
        .context("Missing core dependency")?
        .as_table_mut()
        .context("Core dependency must be a table")?
        .insert(
            "features".into(),
            Value::Array(vec![Value::String("server".into())]),
        );
    Ok(toml::to_string_pretty(&manifest)?)
}

fn args(manifest: &str, tls: bool) -> Vec<&str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--test",
        if tls {
            "admin_tls_transport"
        } else {
            "admin_transport"
        },
        if tls { TLS_CASE } else { CASE },
        "--",
        "--exact",
        "--ignored",
    ]
}

pub(super) fn preview(offline: bool, postgres: bool, tls: bool) -> serde_json::Value {
    let manifest = "<disposable>/selected-fba-admin/Cargo.toml";
    let command = preview_cargo(offline, "test", &args(manifest, tls));
    let negative = if tls {
        serde_json::json!({"within_positive_case": ["missing/empty/malformed/oversized CA file", "explicit wrong CA", "immutable existing policy snapshot", "retired CA after owner restart", "no new owner receipt or publication fact"]})
    } else {
        serde_json::json!({"command": command, "mutation":"replace mounted admin response title", "expected_failure":FAILURE})
    };
    let mut external = vec![
        format!("two separately created PostgreSQL databases via {GENERATED_POSTGRES_URL}"),
        "supervised actual gRPC service with distinct admin, Index and record credentials".into(),
    ];
    if tls {
        external.push("OpenSSL ephemeral private CA and actual TLS owner identity".into());
    }
    serde_json::json!({
        "profile": if tls { "generated-selected-fba-tls-api-tests-only" } else { "generated-selected-fba-admin-api-tests-only" },
        "fixture": FIXTURE, "requires_postgres": true, "postgres_selected": postgres,
        "external_services": external,
        "providers": ["selected Distribution Remote admin gateway", "real database module settings", "explicit fixture delegation and request authority", "generated GraphQL and mounted HTTP"],
        "lock_resolution_graph": preview_cargo(offline, "tree", &port_api::external_graph(manifest)[1..]),
        "feature_graph": preview_cargo(offline, "tree", &shared::features_args(manifest)),
        "positive": command,
        "negative": negative
    })
}

pub(super) fn configure(command: &mut Command) -> Result<()> {
    select_remote(command)?;
    command.env(
        "SCAFFOLD_MATRIX_FBA_PROJECTION_API_ADMIN_TOKEN",
        format!("fixture-admin-{}", uuid::Uuid::new_v4().simple()),
    );
    Ok(())
}

fn configure_tls(command: &mut Command, harness: &Path) -> Result<()> {
    configure(command)?;
    let address = command
        .get_envs()
        .find(|(name, _)| *name == "RUSTOK_SELECTED_FBA_LOOPBACK")
        .and_then(|(_, value)| value)
        .and_then(std::ffi::OsStr::to_str)
        .context("Missing TLS loopback address")?
        .to_owned();
    command
        .env(
            "SCAFFOLD_MATRIX_FBA_PROJECTION_API_INDEX_ENDPOINT",
            format!("https://{address}"),
        )
        .env_remove("SCAFFOLD_MATRIX_FBA_PROJECTION_API_INDEX_ALLOW_INSECURE_LOOPBACK")
        .env(
            "SCAFFOLD_MATRIX_FBA_PROJECTION_API_INDEX_CA_CERT_PATH",
            harness.join("fixture-trust.pem"),
        );
    Ok(())
}

fn tls_manifest(workspace: &Value) -> Result<String> {
    let mut manifest: Value = toml::from_str(&manifest(workspace)?)?;
    manifest["dependencies"]
        .as_table_mut()
        .context("Missing dependencies")?
        .insert(
            "tempfile".into(),
            shared::dependency(workspace, "tempfile", &[])?,
        );
    Ok(toml::to_string_pretty(&manifest)?)
}

impl Matrix {
    pub(super) fn assert_selected_admin_graph(&self, manifest: &str) -> Result<()> {
        let graph = self
            .cargo_process("tree")
            .args(&port_api::external_graph(manifest)[1..])
            .output()?;
        ensure!(
            graph.status.success(),
            "Remote admin graph: {}",
            String::from_utf8_lossy(&graph.stderr)
        );
        let graph = String::from_utf8(graph.stdout)?;
        for name in [OWNER, ADMIN, PORTS, "rustok-distribution", "rustok-modules"] {
            ensure!(
                graph
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(name)),
                "Missing {name}"
            );
        }
        port_api::assert_absent(
            &graph,
            &[
                "rustok-server",
                "rustok-admin",
                "rustok-storefront",
                "rustok-blog",
                "rustok-forum",
                "rustok-product",
                "rustok-accounting",
                "rustok-scaffold-matrix-fba-projection-api-storefront",
            ],
        )?;
        let features = self
            .cargo_process("tree")
            .args(shared::features_args(manifest))
            .output()?;
        ensure!(
            features.status.success(),
            "Remote admin feature graph: {}",
            String::from_utf8_lossy(&features.stderr)
        );
        let features = String::from_utf8(features.stdout)?;
        ensure!(
            !features.contains("feature \"test-transport-fallback\""),
            "Non-durable transport selected"
        );
        for feature in ["grpc-client", "grpc-server"] {
            ensure!(
                features.contains(&format!("{PORTS} feature \"{feature}\"")),
                "Missing {feature}"
            );
        }
        Ok(())
    }

    pub(super) fn generated_selected_fba_admin_api_tests(
        &self,
        scratch: &Path,
        tls: bool,
    ) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        let harness = scratch.join("selected-fba-admin");
        fs::create_dir_all(harness.join("tests/support"))?;
        fs::create_dir(harness.join("src"))?;
        fs::write(harness.join("src/lib.rs"), "")?;
        if tls {
            fs::write(harness.join("tests/admin_tls_transport.rs"), TLS_SOURCE)?;
            fs::write(harness.join("tests/support/tls_identity.rs"), TLS_IDENTITY)?;
        } else {
            fs::write(harness.join("tests/admin_transport.rs"), SOURCE)?;
        }
        fs::write(harness.join("tests/support/admin.rs"), SUPPORT)?;
        fs::write(harness.join("tests/support/wire.rs"), WIRE)?;
        let workspace: Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        fs::write(
            harness.join("Cargo.toml"),
            if tls {
                tls_manifest(&workspace)?
            } else {
                manifest(&workspace)?
            },
        )?;
        fs::copy(self.source.join("Cargo.lock"), harness.join("Cargo.lock"))?;
        let manifest = harness.join("Cargo.toml");
        let manifest = manifest.to_str().context("Harness manifest is not UTF-8")?;
        self.assert_selected_admin_graph(manifest)?;
        let run = || -> Result<(bool, String)> {
            let mut command = self.cargo_process("test");
            command.args(args(manifest, tls));
            if tls {
                configure_tls(&mut command, &harness)?;
            } else {
                configure(&mut command)?;
            }
            let out = command.output()?;
            Ok((
                out.status.success(),
                format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                ),
            ))
        };
        let (ok, log) = run()?;
        let case = if tls { TLS_CASE } else { CASE };
        ensure!(
            ok && log.contains(&format!("test {case} ... ok"))
                && log.contains("test result: ok. 1 passed; 0 failed"),
            "Remote admin contract failed:\n{log}"
        );
        println!("Generated API contract {case}: 1 passed, 0 failed.");
        if tls {
            println!(
                "Selected Distribution Index and Admin private CA contract passed; wrong trust, snapshot and durable replay verified."
            );
            return Ok(());
        }
        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join("admin/src/transport/native_server_adapter/runtime.rs");
        let original = fs::read_to_string(&path)?;
        let marker = "title: record.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one mounted title mapping"
        );
        fs::write(
            &path,
            original.replace(marker, &format!("title: String::from(\"{WRONG_TITLE}\"),")),
        )?;
        let negative = run();
        fs::write(path, original)?;
        let (ok, log) = negative?;
        ensure!(
            !ok && log.contains(&format!("test {CASE} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(FAILURE)
                && log.contains(WRONG_TITLE),
            "Expected exact remote mounted title assertion:\n{log}"
        );
        println!("Generated remote admin response regression rejected.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_admin_manifest_and_preview() {
        let workspace: Value = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let manifest: Value = toml::from_str(&manifest(&workspace).unwrap()).unwrap();
        assert!(manifest["dependencies"].get(ADMIN).is_some());
        assert_eq!(
            manifest["dependencies"]["rustok-core"]["features"][0].as_str(),
            Some("server")
        );
        assert!(
            manifest["dependencies"]
                .get("rustok-scaffold-matrix-fba-projection-api-storefront")
                .is_none()
        );
        assert!(manifest["dependencies"].get("rustok-outbox").is_none());
        assert_eq!(
            manifest["bin"][0]["path"].as_str(),
            Some(
                "../ws/crates/modules/rustok-scaffold-matrix-fba-projection-api/src/bin/service.rs"
            )
        );
        let plan = preview(false, false, false);
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        syn::parse_file(SOURCE).unwrap();
        syn::parse_file(SUPPORT).unwrap();
        syn::parse_file(WIRE).unwrap();
    }

    #[test]
    fn selected_tls_admin_manifest_and_preview() {
        let workspace: Value = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let manifest: Value = toml::from_str(&tls_manifest(&workspace).unwrap()).unwrap();
        assert!(manifest["dependencies"].get("tempfile").is_some());
        assert!(manifest["dependencies"].get("rustls").is_some());
        let plan = preview(true, false, true);
        assert_eq!(plan["profile"], "generated-selected-fba-tls-api-tests-only");
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["postgres_selected"], false);
        assert!(
            plan["positive"]
                .as_array()
                .unwrap()
                .iter()
                .any(|arg| arg == TLS_CASE)
        );
        assert!(
            plan["negative"]["within_positive_case"]
                .as_array()
                .unwrap()
                .iter()
                .any(|arg| arg == "explicit wrong CA")
        );
        syn::parse_file(TLS_SOURCE).unwrap();
        syn::parse_file(TLS_IDENTITY).unwrap();
    }
}
