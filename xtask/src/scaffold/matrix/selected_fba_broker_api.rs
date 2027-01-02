use super::{
    GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo,
    selected_fba_public_projection_api as public, selected_public_projection_api as shared,
};
use anyhow::{Context, Result, ensure};
use std::{fs, net::SocketAddr, path::Path};
use toml::Value;

const CASE: &str = "postgres_generated_selected_fba_broker_projection_contract";
const SOURCE: &str = include_str!("selected_fba_broker_fixture.rs.in");
const TLS_IDENTITY: &str = include_str!("../fba/tls_identity.rs.in");
const ADDRESS: &str = "RUSTOK_SCAFFOLD_TEST_IGGY_ADDRESS";
const USERNAME: &str = "RUSTOK_SCAFFOLD_TEST_IGGY_USERNAME";
const PASSWORD: &str = "RUSTOK_SCAFFOLD_TEST_IGGY_PASSWORD";

fn test_args(manifest: &str, compile_only: bool) -> Vec<&str> {
    let mut args = vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--test",
        "broker_transport",
    ];
    if compile_only {
        args.push("--no-run");
    } else {
        args.extend([CASE, "--", "--exact", "--ignored"]);
    }
    args
}

pub(super) fn preview(offline: bool, postgres: bool, compile_only: bool) -> serde_json::Value {
    let manifest = "<disposable>/selected-fba-broker/Cargo.toml";
    serde_json::json!({
        "profile": "generated-selected-fba-broker-api-tests-only",
        "fixture": public::FIXTURE,
        "requires_postgres": !compile_only,
        "postgres_selected": postgres,
        "compile_only": compile_only,
        "external_services": if compile_only {
            Vec::<String>::new()
        } else {
            vec![
                format!("two separately created disposable PostgreSQL databases with pg_trgm via {GENERATED_POSTGRES_URL}"),
                format!("independent Iggy on an explicitly isolated loopback address via {ADDRESS}, {USERNAME}, {PASSWORD}"),
                "actual generated owner with ephemeral OpenSSL private CA".to_owned()
            ]
        },
        "providers": if compile_only {
            vec!["compile generated broker harness and verify selected provider features; no live provider selected"]
        } else {
            vec![
                "real selected Distribution Remote LocalizedIndex binding and PostgreSQL Index/Search",
                "actual broker-only OutboxRelay and persistent IggyModuleDelivery, with handler and cursor obligations in owner DB",
                "actual TLS owner and distinct fixture record and Index credentials"
            ]
        },
        "negative": if compile_only {
            serde_json::Value::Null
        } else {
            serde_json::json!({"in_case": "owner outage must leave broker cursor unacknowledged, both obligations pending and no projection rows"})
        },
        "locale_admission": if compile_only { None } else { Some("after durable broker completion, both public consumers refuse the French-only record under an English-only, absent, unbound or foreign Channel language projection; restoring French admission changes no delivery evidence") },
        "redelivery": if compile_only { None } else { Some("after durable completion and source retention, replay genuine sealed envelope via Iggy; cursor advances without another business effect") },
        "lock_resolution_graph": preview_cargo(offline, "tree", &port_api::external_graph(manifest)),
        "feature_graph": preview_cargo(offline, "tree", &shared::features_args(manifest)),
        "command": preview_cargo(offline, "test", &test_args(manifest, compile_only)),
        "runtime_verified": false
    })
}

pub(super) fn validate_broker_environment() -> Result<()> {
    let address = std::env::var(ADDRESS).context("Explicit disposable Iggy address required")?;
    let address: SocketAddr = address
        .parse()
        .context("Iggy address must be an isolated loopback socket")?;
    ensure!(
        address.ip().is_loopback() && address.port() != 0,
        "Iggy fixture must use a nonzero loopback socket"
    );
    for key in [USERNAME, PASSWORD] {
        ensure!(
            std::env::var(key).is_ok_and(|v| !v.is_empty()),
            "Explicit disposable Iggy credential required: {key}"
        );
    }
    Ok(())
}

fn harness_manifest(workspace: &Value) -> Result<String> {
    let mut manifest: Value = toml::from_str(&shared::harness_manifest(
        workspace,
        public::OWNER,
        public::SLUG,
        true,
    )?)?;
    let deps = manifest["dependencies"]
        .as_table_mut()
        .context("Missing dependencies")?;
    for (name, features) in [
        ("rustok-outbox", &["iggy"][..]),
        ("rustok-iggy", &["iggy"][..]),
        ("tempfile", &[][..]),
        ("chrono", &[][..]),
    ] {
        deps.insert(name.into(), shared::dependency(workspace, name, features)?);
    }
    Ok(toml::to_string_pretty(&manifest)?)
}

impl Matrix {
    pub(super) fn generated_selected_fba_broker_api_tests(
        &self,
        scratch: &Path,
        compile_only: bool,
    ) -> Result<()> {
        self.generate_with_matching_previews(public::FIXTURE)?;
        let harness = scratch.join("selected-fba-broker");
        fs::create_dir_all(harness.join("tests/support"))?;
        fs::create_dir(harness.join("src"))?;
        fs::write(harness.join("src/lib.rs"), "")?;
        fs::write(harness.join("tests/broker_transport.rs"), SOURCE)?;
        for (file, contents) in [
            ("projection.rs", public::SUPPORT),
            ("delivery.rs", public::DELIVERY),
            ("wire.rs", shared::WIRE),
            ("control.rs", shared::CONTROL),
            ("tls_identity.rs", TLS_IDENTITY),
        ] {
            fs::write(harness.join("tests/support").join(file), contents)?;
        }
        let workspace: Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        fs::write(harness.join("Cargo.toml"), harness_manifest(&workspace)?)?;
        fs::copy(self.source.join("Cargo.lock"), harness.join("Cargo.lock"))?;
        let manifest = harness.join("Cargo.toml");
        let manifest = manifest.to_str().context("Harness manifest is not UTF-8")?;
        self.assert_selected_fba_public_graph(manifest)?;
        let graph = self
            .cargo_process("tree")
            .args(shared::features_args(manifest))
            .output()?;
        ensure!(
            graph.status.success(),
            "Broker feature graph failed: {}",
            String::from_utf8_lossy(&graph.stderr)
        );
        let graph = String::from_utf8(graph.stdout)?;
        for required in [
            "rustok-outbox feature \"iggy\"",
            "rustok-iggy feature \"iggy\"",
        ] {
            ensure!(
                graph.contains(required),
                "Selected broker graph omitted {required}"
            );
        }

        let mut command = self.cargo_process("test");
        command.args(test_args(manifest, compile_only));
        if !compile_only {
            public::select_remote(&mut command)?;
            public::configure_tls_transport(&mut command, &harness)?;
        }
        let result = command.output()?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        if compile_only {
            ensure!(
                result.status.success() && log.contains("Executable tests/broker_transport.rs"),
                "Broker fixture compile failed:\n{log}"
            );
            println!("Generated broker API contract {CASE}: compiled ONLY; no runtime evidence.");
        } else {
            ensure!(
                result.status.success()
                    && log.contains(&format!("test {CASE} ... ok"))
                    && log.contains("test result: ok. 1 passed; 0 failed"),
                "Expected one successful actual Iggy broker case:\n{log}"
            );
            println!("Generated API contract {CASE}: 1 passed, 0 failed.");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_manifest_and_preview_are_explicit() {
        let workspace: Value = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let manifest: Value = toml::from_str(&harness_manifest(&workspace).unwrap()).unwrap();
        for name in ["rustok-iggy", "rustok-outbox"] {
            assert!(
                manifest["dependencies"][name]["features"]
                    .as_array()
                    .unwrap()
                    .contains(&Value::String("iggy".into()))
            );
        }
        let plan = preview(false, true, false);
        assert_eq!(plan["runtime_verified"], false);
        assert!(plan["command"].to_string().contains(CASE));
        assert!(plan["external_services"].to_string().contains(ADDRESS));
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["postgres_selected"], true);
        assert!(!plan["negative"].is_null());
        assert!(!plan["redelivery"].is_null());
        assert!(
            plan["locale_admission"]
                .as_str()
                .unwrap()
                .contains("English-only")
        );
        assert!(
            SOURCE.contains("settled broker facts must not grant an unadmitted Channel locale")
        );
        assert_eq!(
            plan["command"],
            serde_json::json!([
                "cargo",
                "test",
                "--locked",
                "--manifest-path",
                "<disposable>/selected-fba-broker/Cargo.toml",
                "--test",
                "broker_transport",
                CASE,
                "--",
                "--exact",
                "--ignored"
            ])
        );
        syn::parse_file(SOURCE).unwrap();
        syn::parse_file(TLS_IDENTITY).unwrap();
    }

    #[test]
    fn broker_compile_only_preview_has_no_runtime_requirements_or_claims() {
        for offline in [false, true] {
            let runtime = preview(offline, true, false);
            let compile = preview(offline, false, true);
            assert_eq!(compile["requires_postgres"], false);
            assert_eq!(compile["postgres_selected"], false);
            assert_eq!(compile["compile_only"], true);
            assert_eq!(compile["runtime_verified"], false);
            assert_eq!(compile["external_services"], serde_json::json!([]));
            assert!(compile["negative"].is_null());
            assert!(compile["redelivery"].is_null());
            assert!(compile["locale_admission"].is_null());
            assert_eq!(
                compile["lock_resolution_graph"],
                runtime["lock_resolution_graph"]
            );
            assert_eq!(compile["feature_graph"], runtime["feature_graph"]);
            let mut expected = vec!["cargo", "test"];
            if offline {
                expected.push("--offline");
            }
            expected.extend([
                "--locked",
                "--manifest-path",
                "<disposable>/selected-fba-broker/Cargo.toml",
                "--test",
                "broker_transport",
                "--no-run",
            ]);
            assert_eq!(compile["command"], serde_json::json!(expected));
        }
    }

    #[test]
    fn broker_cli_refuses_mixed_modes_and_unselected_runtime() {
        let profile = "--generated-selected-fba-broker-api-tests-only";
        for args in [
            [profile, "--compile-only", "--postgres"],
            [profile, "--postgres", "--compile-only"],
        ] {
            let args = args.map(str::to_owned);
            assert!(
                super::super::command(&args)
                    .unwrap_err()
                    .to_string()
                    .contains("select separate broker verification modes")
            );
        }
        assert!(
            super::super::command(&[profile.to_owned()])
                .unwrap_err()
                .to_string()
                .contains("requires explicit --postgres")
        );
        assert!(
            super::super::command(&[
                "--generated-api-tests-only".to_owned(),
                "--compile-only".to_owned()
            ])
            .unwrap_err()
            .to_string()
            .contains("limited to the selected FBA broker profile")
        );
    }
}
