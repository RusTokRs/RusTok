use super::{
    GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo, selected_fba_admin_api as admin,
    selected_next_admin_api::SERVER, selected_public_projection_api as shared,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, path::Path};
use toml::Value as Toml;

const CASE: &str = "postgres_selected_standalone_record_form";
const WORKER: &str = "standalone_record_form_worker";
const SOURCE: &str = include_str!("selected_standalone_form_fixture.rs.in");
const BRIDGE: &str = include_str!("selected_standalone_form_bridge.rs.in");
const CLIENT: &str = include_str!("selected_standalone_form_client.rs.in");
const FAILURE: &str = "standalone publication intent reaches the actual owner";

fn manifest(workspace: &Toml) -> Result<String> {
    let mut manifest: Toml = toml::from_str(&admin::manifest(workspace)?)?;
    manifest["package"]["name"] = Toml::String("scaffold-selected-standalone-form".into());
    let deps = manifest["dependencies"]
        .as_table_mut()
        .context("Missing dependencies")?;
    for (name, features) in [
        ("rustok-auth-ui", &["ssr"][..]),
        ("rustok-ui-transport", &[][..]),
        ("base64", &[][..]),
        ("url", &[][..]),
    ] {
        deps.insert(name.into(), shared::dependency(workspace, name, features)?);
    }
    Ok(toml::to_string_pretty(&manifest)?)
}
fn args(manifest: &str) -> Vec<&str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--test",
        "standalone_form",
        CASE,
        "--",
        "--exact",
        "--ignored",
    ]
}
pub(super) fn preview(offline: bool, postgres: bool) -> Value {
    let manifest = "<disposable>/selected-standalone-form/Cargo.toml";
    let command = preview_cargo(offline, "test", &args(manifest));
    json!({
        "profile":"generated-selected-standalone-form-api-tests-only",
        "fixture":admin::FIXTURE,
        "requires_postgres":true,"postgres_selected":postgres,
        "external_services":[format!("two exclusively created PostgreSQL databases via {GENERATED_POSTGRES_URL}"),"actual supervised gRPC owner, loopback GraphQL fixture bridge"],
        "providers":["actual generated Leptos URL-encoded record form handler","canonical Rust GraphQL HTTP adapter","actual selected Distribution remote gateway and owner","explicit fixture-verified cookie session projection (not production login)"],
        "worker":{"name":WORKER,"supervision":"same test executable child, exact ignored case, explicit loopback GraphQL endpoint and scoped fixture credentials; no process-global environment mutation"},
        "lock_resolution_graph":preview_cargo(offline,"tree",&port_api::external_graph(manifest)[1..]),
        "feature_graph":preview_cargo(offline,"tree",&shared::features_args(manifest)),
        "positive":command,
        "negative":{"command":command,"mutation":"flip only emitted form publish/withdraw command","expected_failure":FAILURE}
    })
}
impl Matrix {
    pub(super) fn generated_selected_standalone_form_api_tests(
        &self,
        scratch: &Path,
    ) -> Result<()> {
        self.generate_with_matching_previews(admin::FIXTURE)?;
        let harness = scratch.join("selected-standalone-form");
        fs::create_dir_all(harness.join("tests/support"))?;
        fs::create_dir(harness.join("src"))?;
        fs::write(harness.join("src/lib.rs"), "")?;
        fs::write(harness.join("tests/standalone_form.rs"), SOURCE)?;
        fs::write(harness.join("tests/support/admin.rs"), admin::SUPPORT)?;
        fs::write(harness.join("tests/support/wire.rs"), admin::WIRE)?;
        fs::write(harness.join("tests/support/bridge.rs"), BRIDGE)?;
        fs::write(harness.join("tests/support/client.rs"), CLIENT)?;
        fs::write(harness.join("tests/support/server.rs"), SERVER)?;
        let workspace: Toml = toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        fs::write(harness.join("Cargo.toml"), manifest(&workspace)?)?;
        fs::copy(self.source.join("Cargo.lock"), harness.join("Cargo.lock"))?;
        let manifest = harness.join("Cargo.toml");
        let manifest = manifest.to_str().context("Harness manifest is not UTF-8")?;
        self.assert_selected_admin_graph(manifest)?;
        let run = || -> Result<(bool, String)> {
            let mut command = self.cargo_process("test");
            command.args(args(manifest));
            admin::configure(&mut command)?;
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
        ensure!(
            ok && log.contains(&format!("test {CASE} ... ok"))
                && log.contains("test result: ok. 1 passed; 0 failed"),
            "Generated standalone form owner contract failed:\n{log}"
        );
        println!("Generated API contract {CASE}: 1 passed, 0 failed.");

        let path = self
            .source
            .join("crates/modules")
            .join(admin::OWNER)
            .join("admin/src/transport/form.rs");
        let original = fs::read_to_string(&path)?;
        let marker = "published: command == \"publish\"";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one generated form publication intent"
        );
        fs::write(
            &path,
            original.replace(marker, "published: command == \"withdraw\""),
        )?;
        let negative = run();
        fs::write(path, original)?;
        let (ok, log) = negative?;
        ensure!(
            !ok && log.contains(&format!("test {CASE} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(FAILURE),
            "Expected exact standalone form publication regression:\n{log}"
        );
        println!("Generated standalone form publication regression rejected.");
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standalone_form_preview_and_fixture_are_scoped() {
        let workspace: Toml = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let manifest: Toml = toml::from_str(&manifest(&workspace).unwrap()).unwrap();
        assert_eq!(
            manifest["dependencies"]["rustok-auth-ui"]["features"][0].as_str(),
            Some("ssr")
        );
        assert!(manifest["dependencies"].get("rustok-server").is_none());
        let preview = preview(true, true);
        assert_eq!(preview["positive"], preview["negative"]["command"]);
        assert_eq!(preview["worker"]["name"], WORKER);
        for source in [SOURCE, BRIDGE, CLIENT, SERVER] {
            syn::parse_file(source).unwrap();
        }
    }
}
