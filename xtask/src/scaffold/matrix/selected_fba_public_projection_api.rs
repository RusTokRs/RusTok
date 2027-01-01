use super::{
    GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo,
    selected_public_projection_api as shared,
};
use anyhow::{Context, Result, ensure};
use std::{fs, net::TcpListener, path::Path, process::Command};
use toml::Value;

pub(super) const SLUG: &str = "scaffold_matrix_fba_projection_api";
pub(super) const OWNER: &str = "rustok-scaffold-matrix-fba-projection-api";
pub(super) const PORTS: &str = "rustok-scaffold-matrix-fba-projection-api-ports";
pub(super) const STOREFRONT: &str = "rustok-scaffold-matrix-fba-projection-api-storefront";
const CASE: &str = "postgres_generated_selected_fba_public_projection_contract";
const TLS_CASE: &str = "postgres_generated_selected_fba_public_tls_projection_contract";
const TLS_IDENTITY: &str = include_str!("../fba/tls_identity.rs.in");
pub(super) const FIXTURE: &[&str] = &[
    "scaffold_matrix_fba_projection_api",
    "--with-db",
    "--entity",
    "product",
    "--fba-resource",
    "Posts",
    "--ui",
    "storefront",
];
const SOURCE: &str = include_str!("selected_fba_public_projection_fixture.rs.in");
pub(super) const SUPPORT: &str = include_str!("selected_fba_public_projection_support.rs.in");
pub(super) const DELIVERY: &str = include_str!("selected_fba_public_projection_delivery.rs.in");
const EXPECTED_FAILURE: &str = "generated actual FBA mounted Index title";
const WRONG_TITLE: &str = "wrong selected FBA provider title";
const LOCALE_FAILURE: &str = "generated selected FBA Channel locale admission";
const LOCALE_MARKER: &str = r#"let locale = SiteLocaleAdmission::resolve(
        Some(admission),
        locale,
        Some(&request.locale),
        admission.default_locale(),
    );"#;

fn test_args(manifest: &str, tls: bool) -> Vec<&str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--test",
        "public_transport",
        if tls { TLS_CASE } else { CASE },
        "--",
        "--exact",
        "--ignored",
    ]
}

pub(super) fn preview(offline: bool, postgres: bool, tls: bool) -> serde_json::Value {
    let manifest = "<disposable>/selected-fba-public-projection/Cargo.toml";
    let cargo = |command: &str, args: &[&str]| preview_cargo(offline, command, args);
    let positive = cargo("test", &test_args(manifest, tls));
    let mut external = vec![format!("two separately created PostgreSQL databases, pg_trgm, via {GENERATED_POSTGRES_URL}"), "supervised generated owner gRPC service on isolated loopback, distinct record and Index credentials".into()];
    if tls {
        external.push("OpenSSL ephemeral private CA and replacement owner TLS identity".into());
    }
    serde_json::json!({
        "profile": if tls { "generated-selected-fba-public-tls-projection-api-tests-only" } else { "generated-selected-fba-public-projection-api-tests-only" },
        "fixture": FIXTURE,
        "requires_postgres": true,
        "postgres_selected": postgres,
        "external_services": external,
        "providers": ["selected Distribution FBA Remote LocalizedIndex binding", "actual PostgreSQL Index/Search, encrypted scoped cursor codec and Channel", "actual generated owner service and durable owner envelopes", "explicit fixture effective policy, exact Channel locale projection and key material"],
        "delivery": "real owner Outbox relay, acknowledged in-process dispatch to both registered listeners, downtime retry and duplicate redelivery; not a separate broker or default host",
        "lock_resolution_graph": cargo("tree", &port_api::external_graph(manifest)[1..]),
        "feature_graph": cargo("tree", &shared::features_args(manifest)),
        "positive": positive,
        "negative": if tls { serde_json::json!({"in_case": "wrong CA rejects live owner and leaves Outbox pending; retired CA refuses public detail and projection reads after rotation"}) } else { serde_json::json!({"mutation": "replace generated FBA mounted title mapping", "command": positive, "expected_failure": EXPECTED_FAILURE}) },
        "locale_negative": if tls { serde_json::Value::Null } else { serde_json::json!({"mutation":"bypass generated FBA Channel locale selection before actual remote projection dispatch", "command":positive, "expected_failure":LOCALE_FAILURE}) }
    })
}

// Lease a loopback address before setting the child process's environment. The
// test owns and supervises the service; a startup collision fails the case.
// Never mutate the Tokio test process environment or use ambient credentials.
pub(super) fn select_remote(command: &mut Command) -> Result<()> {
    let address = TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    command
        .env("SCAFFOLD_MATRIX_FBA_PROJECTION_API_INDEX_PROVIDER", "grpc")
        .env(
            "SCAFFOLD_MATRIX_FBA_PROJECTION_API_INDEX_ENDPOINT",
            format!("http://{address}"),
        )
        .env(
            "SCAFFOLD_MATRIX_FBA_PROJECTION_API_INDEX_ALLOW_INSECURE_LOOPBACK",
            "true",
        )
        .env(
            "SCAFFOLD_MATRIX_FBA_PROJECTION_API_GRPC_ACTOR",
            uuid::Uuid::new_v4().to_string(),
        )
        .env(
            "SCAFFOLD_MATRIX_FBA_PROJECTION_API_INDEX_TOKEN",
            format!("fixture-index-{}", uuid::Uuid::new_v4().simple()),
        )
        .env(
            "SCAFFOLD_MATRIX_FBA_PROJECTION_API_GRPC_TOKEN",
            format!("fixture-record-{}", uuid::Uuid::new_v4().simple()),
        )
        .env_remove("SCAFFOLD_MATRIX_FBA_PROJECTION_API_INDEX_CA_CERT_PATH")
        .env("RUSTOK_SELECTED_FBA_LOOPBACK", address.to_string());
    Ok(())
}

pub(super) fn configure_tls_transport(command: &mut Command, harness: &Path) -> Result<()> {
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

fn harness_manifest(workspace: &Value) -> Result<String> {
    let mut manifest: Value =
        toml::from_str(&shared::harness_manifest(workspace, OWNER, SLUG, true)?)?;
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
    pub(super) fn assert_selected_fba_public_graph(&self, manifest: &str) -> Result<()> {
        let tree = self
            .cargo_process("tree")
            .args(&port_api::external_graph(manifest)[1..])
            .output()?;
        ensure!(
            tree.status.success(),
            "Selected FBA graph failed: {}",
            String::from_utf8_lossy(&tree.stderr)
        );
        let graph = String::from_utf8(tree.stdout)?;
        for required in [
            OWNER,
            PORTS,
            STOREFRONT,
            "rustok-distribution",
            "rustok-index",
            "rustok-search",
            "rustok-channel",
            "rustok-outbox",
        ] {
            ensure!(
                graph
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(required)),
                "Selected FBA graph omitted {required}"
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
            ],
        )?;
        let features = self
            .cargo_process("tree")
            .args(shared::features_args(manifest))
            .output()?;
        ensure!(
            features.status.success(),
            "Selected FBA feature graph failed: {}",
            String::from_utf8_lossy(&features.stderr)
        );
        let features = String::from_utf8(features.stdout)?;
        ensure!(
            !features.contains("feature \"test-transport-fallback\""),
            "Selected FBA graph enabled non-durable fallback"
        );
        for feature in ["grpc-client", "grpc-server"] {
            ensure!(
                features.contains(&format!("{PORTS} feature \"{feature}\"")),
                "Selected FBA graph omitted {feature}"
            );
        }
        println!(
            "Selected FBA graph contains actual Index/Search and generated gRPC service/client, without unrelated owners or default host."
        );
        Ok(())
    }

    pub(super) fn generated_selected_fba_public_projection_api_tests(
        &self,
        scratch: &Path,
        tls: bool,
    ) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        let harness = scratch.join("selected-fba-public-projection");
        fs::create_dir_all(harness.join("tests/support"))?;
        fs::create_dir(harness.join("src"))?;
        fs::write(harness.join("src/lib.rs"), "")?;
        fs::write(harness.join("tests/public_transport.rs"), SOURCE)?;
        fs::write(harness.join("tests/support/projection.rs"), SUPPORT)?;
        fs::write(harness.join("tests/support/delivery.rs"), DELIVERY)?;
        fs::write(harness.join("tests/support/tls_identity.rs"), TLS_IDENTITY)?;
        fs::write(harness.join("tests/support/wire.rs"), shared::WIRE)?;
        fs::write(harness.join("tests/support/control.rs"), shared::CONTROL)?;
        let workspace: Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        fs::write(harness.join("Cargo.toml"), harness_manifest(&workspace)?)?;
        fs::copy(self.source.join("Cargo.lock"), harness.join("Cargo.lock"))?;
        let manifest = harness.join("Cargo.toml");
        let manifest = manifest
            .to_str()
            .context("Harness manifest path is not UTF-8")?;
        self.assert_selected_fba_public_graph(manifest)?;
        let case = if tls { TLS_CASE } else { CASE };
        let args = test_args(manifest, tls);
        let mut command = self.cargo_process("test");
        command.args(&args);
        select_remote(&mut command)?;
        if tls {
            configure_tls_transport(&mut command, &harness)?;
        }
        let positive = command.output()?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&positive.stdout),
            String::from_utf8_lossy(&positive.stderr)
        );
        ensure!(
            positive.status.success()
                && log.contains(&format!("test {case} ... ok"))
                && log.contains("test result: ok. 1 passed; 0 failed"),
            "Expected one successful selected FBA API case:\n{log}"
        );
        println!("Generated API contract {case}: 1 passed, 0 failed.");
        if tls {
            return Ok(());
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
            "Expected one mounted FBA title mapping"
        );
        fs::write(
            &path,
            original.replace(marker, &format!("title: String::from(\"{WRONG_TITLE}\"),")),
        )?;
        let result = (|| {
            let mut command = self.cargo_process("test");
            command.args(&args);
            select_remote(&mut command)?;
            Ok::<_, anyhow::Error>(command.output()?)
        })();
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
                && log.contains(EXPECTED_FAILURE)
                && log.contains(WRONG_TITLE),
            "Expected mounted FBA title regression assertion:\n{log}"
        );
        println!(
            "Generated selected FBA transport regression rejected by real remote Index response."
        );
        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join("src/services/record/public_list.rs");
        let original = fs::read_to_string(&path)?;
        ensure!(
            original.matches(LOCALE_MARKER).count() == 1,
            "Expected one FBA public locale selection marker"
        );
        fs::write(
            &path,
            original.replace(
                LOCALE_MARKER,
                "let locale = locale.unwrap_or(admission.default_locale()).to_owned();",
            ),
        )?;
        let result = (|| {
            let mut command = self.cargo_process("test");
            command.args(&args);
            select_remote(&mut command)?;
            Ok::<_, anyhow::Error>(command.output()?)
        })();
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
                && log.contains(LOCALE_FAILURE),
            "Expected selected FBA real remote Index locale assertion:\n{log}"
        );
        println!("Generated selected FBA locale bypass rejected by real remote Index response.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_fba_projection_manifest_and_preview() {
        let workspace: Value = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let manifest: Value = toml::from_str(&harness_manifest(&workspace).unwrap()).unwrap();
        let owner = &manifest["dependencies"][OWNER];
        assert_eq!(owner["features"].as_array().unwrap().len(), 3);
        assert_eq!(
            manifest["bin"][0]["path"].as_str(),
            Some(
                "../ws/crates/modules/rustok-scaffold-matrix-fba-projection-api/src/bin/service.rs"
            )
        );
        let plan = preview(false, false, false);
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        assert_eq!(plan["positive"], plan["locale_negative"]["command"]);
        assert_eq!(plan["locale_negative"]["expected_failure"], LOCALE_FAILURE);
        assert!(include_str!("../fba/storefront_reader.rs.in").contains(LOCALE_MARKER));
        assert!(SOURCE.contains(LOCALE_FAILURE));
        syn::parse_file(SOURCE).unwrap();
        syn::parse_file(SUPPORT).unwrap();
        syn::parse_file(DELIVERY).unwrap();
        assert!(manifest["dependencies"].get("rustok-outbox").is_some());
        assert!(manifest["dependencies"].get("tempfile").is_some());
        syn::parse_file(TLS_IDENTITY).unwrap();
        let tls = preview(false, true, true);
        assert_eq!(
            tls["profile"],
            "generated-selected-fba-public-tls-projection-api-tests-only"
        );
        assert!(tls["positive"].to_string().contains(TLS_CASE));
        assert!(tls["locale_negative"].is_null());
        assert!(
            tls["negative"]["in_case"]
                .as_str()
                .unwrap()
                .contains("Outbox pending")
        );
        assert!(plan["delivery"].as_str().unwrap().contains("acknowledged"));
        assert!(
            plan["delivery"]
                .as_str()
                .unwrap()
                .contains("not a separate broker")
        );
    }
}
