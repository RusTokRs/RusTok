use super::{
    GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo, selected_fba_admin_api as admin,
    selected_public_projection_api as shared,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::{collections::BTreeSet, fs, path::Path, process::Command};
use toml::Value as Toml;
const CASE: &str = "postgres_selected_next_admin_graphql_client";
const LEPTOS_CASE: &str = "transport::same_uuid_retry_preserves_prior_uncertainty";
const SCRIPT: &str = include_str!("selected_next_admin_client.mjs.in");
const SOURCE: &str = include_str!("selected_next_admin_fixture.rs.in");
const BRIDGE: &str = include_str!("selected_next_admin_bridge.rs.in");
pub(super) const SERVER: &str = include_str!("selected_next_http_server.rs.in");
const NEXT: &str = "apps/next-admin";
const TRANSPORT: &str = "packages/scaffold-matrix-fba-projection-api/src/transport.ts";
const FAILURE: &str = "generated Next actual owner title";
const WRONG: &str = "wrong generated Next title";
pub(super) const ROOT_DEPS: &[&str] = &["@apollo/client", "graphql", "rxjs"];

fn args(manifest: &str) -> Vec<&str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--test",
        "next_admin",
        CASE,
        "--",
        "--exact",
        "--ignored",
    ]
}

pub(super) fn preview(offline: bool, postgres: bool) -> Value {
    let manifest = "<disposable>/selected-next-admin/Cargo.toml";
    let command = preview_cargo(offline, "test", &args(manifest));
    let mut npm = vec![
        "npm",
        "ci",
        "--ignore-scripts",
        "--no-audit",
        "--no-fund",
        "--omit=optional",
        "--cache",
        "<matrix-target>/next-npm-cache",
    ];
    if offline {
        npm.push("--offline");
    }
    json!({
        "profile":"generated-selected-next-admin-api-tests-only",
        "fixture":admin::FIXTURE, "requires_postgres":true, "postgres_selected":postgres,
        "external_services":[format!("two exclusively created PostgreSQL databases via {GENERATED_POSTGRES_URL}"),"generated gRPC service, loopback GraphQL fixture bridge, Node 24+ with npm"],
        "node_install": {"command":npm,"roots":ROOT_DEPS,"lock":"exact mandatory closure from apps/next-admin/package-lock.json; no UI host or optional peer packages"},
        "providers":["unmodified generated Next Admin transport and actual host Apollo graphqlRequest", "selected Distribution remote owner gateway", "explicit injected request and delegation authority at loopback bridge"],
        "replay":"commit responses discarded by bridge; exact UUID and payload on automatic retry and same-tab journal reconstruction for create/edit/publication; denied resumed create retains original operation until authorized replay",
        "lock_resolution_graph":preview_cargo(offline,"tree",&port_api::external_graph(manifest)[1..]),
        "feature_graph":preview_cargo(offline,"tree",&shared::features_args(manifest)),
        "positive":command,
        "affected_leptos_unit":preview_cargo(offline,"test",&super::mounted_api::test_args(admin::ADMIN, LEPTOS_CASE)),"negative":{"command":command,"mutation":"alter only generated Next decoded response title","expected_failure":FAILURE}
    })
}

// The real host lock is the dependency authority. Include only top-level
// mandatory npm edges and required peers; reject a nested/optional shape
// instead of approximating a newer dependency resolution.
pub(super) fn focused_lock(lock: &Value) -> Result<(Value, Value)> {
    let original = lock["packages"]
        .as_object()
        .context("Missing Next npm lock packages")?;
    let mut roots = Map::new();
    for name in ROOT_DEPS {
        let key = format!("node_modules/{name}");
        let version = original
            .get(&key)
            .and_then(|p| p["version"].as_str())
            .with_context(|| format!("Missing locked version {name}"))?;
        roots.insert((*name).into(), json!(version));
    }
    let package = json!({"name":"scaffold-next-api-client","version":"0.0.0","private":true,"dependencies":roots});
    let mut packages = Map::new();
    packages.insert(
        "".into(),
        json!({"name":"scaffold-next-api-client","version":"0.0.0","dependencies":roots}),
    );
    let mut pending = ROOT_DEPS.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        let path = format!("node_modules/{name}");
        let entry = original
            .get(&path)
            .with_context(|| format!("Missing locked package {name}"))?;
        ensure!(
            entry["resolved"].as_str().is_some() && entry["integrity"].as_str().is_some(),
            "Expected pinned registry package {name}"
        );
        for key in ["dependencies", "peerDependencies"] {
            if let Some(deps) = entry.get(key).and_then(Value::as_object) {
                for dep in deps.keys() {
                    if key == "peerDependencies"
                        && entry["peerDependenciesMeta"][dep]["optional"].as_bool() == Some(true)
                    {
                        continue;
                    }
                    ensure!(
                        !original.contains_key(&format!("{path}/node_modules/{dep}")),
                        "Nested mandatory resolution for {name}/{dep} is not supported"
                    );
                    pending.push(dep.clone());
                }
            }
        }
        // npm ci validates peer/version consistency itself. No scripts run.
        let mut entry = entry.clone();
        let map = entry.as_object_mut().context("Invalid locked package")?;
        map.remove("dev");
        map.remove("devOptional");
        map.remove("optional");
        packages.insert(path, entry);
    }
    Ok((
        package,
        json!({"name":"scaffold-next-api-client","version":"0.0.0","lockfileVersion":3,"requires":true,"packages":packages}),
    ))
}

impl Matrix {
    pub(super) fn install_next_client_deps(
        &self,
        scratch: &Path,
        host_path: &str,
        script: &str,
    ) -> Result<()> {
        let host = self.source.join(host_path);
        let install = scratch.join("node-client");
        fs::create_dir(&install)?;
        let lock: Value = serde_json::from_slice(&fs::read(host.join("package-lock.json"))?)?;
        let (package, lock) = focused_lock(&lock)?;
        fs::write(
            install.join("package.json"),
            serde_json::to_vec_pretty(&package)?,
        )?;
        fs::write(
            install.join("package-lock.json"),
            serde_json::to_vec_pretty(&lock)?,
        )?;
        let mut npm = Command::new("npm");
        npm.current_dir(&install).args([
            "ci",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--omit=optional",
        ]);
        npm.arg("--cache").arg(self.target.join("next-npm-cache"));
        if self.offline {
            npm.arg("--offline");
        }
        let out = npm
            .output()
            .context("Node/npm required for generated client profile")?;
        ensure!(
            out.status.success(),
            "Focused npm installation failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        fs::rename(install.join("node_modules"), host.join("node_modules"))?;
        fs::write(host.join("scaffold-next-api-client.mjs"), script)?;
        println!("Installed only locked Next Apollo transport dependency closure.");
        Ok(())
    }

    pub(super) fn generated_selected_next_admin_api_tests(&self, scratch: &Path) -> Result<()> {
        self.generate_with_matching_previews(admin::FIXTURE)?;
        self.install_next_client_deps(scratch, NEXT, SCRIPT)?;
        let harness = scratch.join("selected-next-admin");
        fs::create_dir_all(harness.join("tests/support"))?;
        fs::create_dir(harness.join("src"))?;
        fs::write(harness.join("src/lib.rs"), "")?;
        fs::write(harness.join("tests/next_admin.rs"), SOURCE)?;
        fs::write(harness.join("tests/support/admin.rs"), admin::SUPPORT)?;
        fs::write(harness.join("tests/support/wire.rs"), admin::WIRE)?;
        fs::write(harness.join("tests/support/bridge.rs"), BRIDGE)?;
        fs::write(harness.join("tests/support/server.rs"), SERVER)?;
        let workspace: Toml = toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        fs::write(harness.join("Cargo.toml"), admin::manifest(&workspace)?)?;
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
            "Generated Next actual owner contract failed:\n{log}"
        );
        println!("Generated API contract {CASE}: 1 passed, 0 failed.");
        // One actual generated Leptos unit exercises uncertainty preservation
        // in the selected client; no full admin/UI library suite.
        let tree = self
            .cargo_process("tree")
            .args(super::mounted_api::tree_args(admin::ADMIN))
            .output()?;
        ensure!(
            tree.status.success(),
            "Scoped Leptos graph: {}",
            String::from_utf8_lossy(&tree.stderr)
        );
        port_api::assert_absent(
            &String::from_utf8(tree.stdout)?,
            &[
                "rustok-server",
                "rustok-distribution",
                "rustok-admin",
                "rustok-storefront",
                "rustok-blog",
                "rustok-forum",
                "rustok-product",
            ],
        )?;
        let unit = self
            .cargo_process("test")
            .args(super::mounted_api::test_args(admin::ADMIN, LEPTOS_CASE))
            .output()?;
        let log = format!(
            "{}\n{}",
            String::from_utf8_lossy(&unit.stdout),
            String::from_utf8_lossy(&unit.stderr)
        );
        ensure!(
            unit.status.success()
                && log.contains(&format!("test {LEPTOS_CASE} ... ok"))
                && log.contains("test result: ok. 1 passed; 0 failed"),
            "Expected exact generated Leptos retry guard:\n{log}"
        );
        println!("Generated Leptos uncertainty retry unit: 1 passed, 0 failed.");

        let path = self.source.join(NEXT).join(TRANSPORT);
        let original = fs::read_to_string(&path)?;
        let marker = "return result;";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected unique decoded response mapping"
        );
        fs::write(
            &path,
            original.replace(
                marker,
                &format!("return {{ ...result, title: '{WRONG}' }} as T;"),
            ),
        )?;
        let result = run();
        fs::write(path, original)?;
        let (ok, log) = result?;
        ensure!(
            !ok && log.contains(&format!("test {CASE} ... FAILED"))
                && log.contains("test result: FAILED. 0 passed; 1 failed")
                && log.contains(FAILURE)
                && log.contains(WRONG),
            "Expected exact Next owner response regression:\n{log}"
        );
        println!("Generated Next actual owner response regression rejected.");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn next_admin_preview_and_locked_client_closure() {
        let lock: Value = serde_json::from_str(include_str!(
            "../../../../apps/next-admin/package-lock.json"
        ))
        .unwrap();
        let (package, reduced) = focused_lock(&lock).unwrap();
        assert_eq!(package["dependencies"].as_object().unwrap().len(), 3);
        assert!(
            reduced["packages"]
                .get("node_modules/@apollo/client")
                .is_some()
        );
        assert!(reduced["packages"].get("node_modules/next").is_none());
        assert!(reduced["packages"].get("node_modules/react").is_none());
        assert!(reduced["packages"].as_object().unwrap().len() < 25);
        let plan = preview(false, false);
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        syn::parse_file(SOURCE).unwrap();
        syn::parse_file(BRIDGE).unwrap();
        syn::parse_file(SERVER).unwrap();
    }
}
