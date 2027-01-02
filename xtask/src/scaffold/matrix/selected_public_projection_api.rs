use super::{GENERATED_POSTGRES_URL, Matrix, port_api, preview_cargo};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};
use toml::{Table, Value};

const OWNER: &str = "rustok-scaffold-matrix-projection-api";
const STOREFRONT: &str = "rustok-scaffold-matrix-projection-api-storefront";
const CASE: &str = "postgres_generated_selected_public_projection_contract";
const FIXTURE: &[&str] = &[
    "scaffold_matrix_projection_api",
    "--with-db",
    "--entity",
    "product",
    "--admin-resource",
    "Posts",
    "--ui",
    "storefront",
];
const SOURCE: &str = include_str!("selected_public_projection_fixture.rs.in");
const SUPPORT: &str = include_str!("selected_public_projection_support.rs.in");
pub(super) const WIRE: &str = include_str!("selected_public_projection_wire.rs.in");
pub(super) const CONTROL: &str = include_str!("selected_public_projection_control.rs.in");
const EXPECTED_FAILURE: &str = "generated actual mounted Index title";
const LOCALE_FAILURE: &str = "generated selected native Channel locale admission";
const LOCALE_MARKER: &str = r#"selected.locale = SiteLocaleAdmission::resolve(
        Some(admission),
        locale,
        Some(&request.locale),
        admission.default_locale(),
    );"#;

fn test_args(manifest: &str) -> Vec<&str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--test",
        "public_transport",
        CASE,
        "--",
        "--exact",
        "--ignored",
    ]
}

pub(super) fn features_args(manifest: &str) -> Vec<&str> {
    vec![
        "--locked",
        "--manifest-path",
        manifest,
        "--edges",
        "features",
        "--prefix",
        "none",
    ]
}

pub(super) fn preview(offline: bool, postgres: bool) -> serde_json::Value {
    let cargo = |command: &str, args: &[&str]| preview_cargo(offline, command, args);
    let manifest = "<disposable>/selected-public-projection/Cargo.toml";
    let positive = cargo("test", &test_args(manifest));
    serde_json::json!({
        "profile": "generated-selected-public-projection-api-tests-only",
        "fixture": FIXTURE,
        "requires_postgres": true,
        "postgres_selected": postgres,
        "external_services": [format!("explicit disposable PostgreSQL with CREATE DATABASE and pg_trgm via {GENERATED_POSTGRES_URL}")],
        "providers": ["selected rustok-distribution native generated owner", "actual PostgreSQL Index and Search projection sources and query ports", "actual Channel and database module settings", "explicit fixture effective policy and exact Channel language projection"],
        "delivery": "direct replay of persisted owner envelopes into actual registered listeners; not broker/relay or default host evidence",
        "lock_resolution_graph": cargo("tree", &port_api::external_graph(manifest)[1..]),
        "feature_graph": cargo("tree", &features_args(manifest)),
        "positive": positive,
        "negative": {"mutation": "replace generated mounted native response title mapping", "command": positive, "expected_failure": EXPECTED_FAILURE},
        "locale_negative": {"mutation": "bypass generated native Channel locale selection before real Index/Search dispatch", "command": positive, "expected_failure": LOCALE_FAILURE}
    })
}

fn rebase_path(value: &mut Value) {
    if let Some(table) = value.as_table_mut() {
        if let Some(Value::String(path)) = table.get_mut("path") {
            *path = format!("../ws/{path}");
        }
    }
}

pub(super) fn dependency(workspace: &Value, name: &str, features: &[&str]) -> Result<Value> {
    let mut value = workspace["workspace"]["dependencies"]
        .get(name)
        .with_context(|| format!("Missing workspace dependency {name}"))?
        .clone();
    if let Value::String(version) = value {
        value = Value::Table(Table::from_iter([(
            "version".into(),
            Value::String(version),
        )]));
    }
    rebase_path(&mut value);
    let table = value.as_table_mut().context("Dependency must be a table")?;
    if !features.is_empty() {
        let selected = table
            .entry("features")
            .or_insert_with(|| Value::Array(vec![]))
            .as_array_mut()
            .context("Dependency features must be an array")?;
        for feature in features {
            let feature = Value::String((*feature).into());
            if !selected.contains(&feature) {
                selected.push(feature);
            }
        }
    }
    Ok(value)
}

pub(super) fn harness_manifest(
    workspace: &Value,
    owner: &str,
    slug: &str,
    fba: bool,
) -> Result<String> {
    let distribution_feature = format!("mod-{slug}");
    let mut manifest: Table = toml::from_str(
        "[workspace]\n[package]\nname = \"scaffold-selected-public-projection\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )?;
    let mut deps = Table::new();
    for (name, features) in [
        ("rustok-distribution", &[distribution_feature.as_str()][..]),
        ("rustok-api", &["server"][..]),
        ("rustok-core", &[][..]),
        ("rustok-events", &[][..]),
        ("rustok-outbox-storage", &[][..]),
        ("rustok-migrations", &[][..]),
        ("rustok-channel", &[][..]),
        ("rustok-modules", &[][..]),
        ("rustok-index", &[][..]),
        ("rustok-search", &[][..]),
        ("rustok-test-utils", &["axum"][..]),
        ("sea-orm", &[][..]),
        ("sea-orm-migration", &[][..]),
        ("async-graphql", &[][..]),
        ("async-trait", &[][..]),
        ("uuid", &[][..]),
        ("serde", &[][..]),
        ("serde_json", &[][..]),
        ("tokio", &[][..]),
        ("axum", &[][..]),
        ("leptos", &["ssr"][..]),
        ("leptos_axum", &[][..]),
        ("any_spawner", &["tokio"][..]),
    ] {
        deps.insert(name.into(), dependency(workspace, name, features)?);
    }
    let storefront = format!("{owner}-storefront");
    let ports = format!("{owner}-ports");
    let owner_features: &[&str] = if fba {
        &["graphql", "service", "grpc-client"]
    } else {
        &["graphql"]
    };
    for (name, suffix, features) in [
        (owner, "", owner_features),
        (storefront.as_str(), "/storefront", &["ssr"][..]),
    ] {
        deps.insert(name.into(), path_dependency(owner, suffix, features));
    }
    if fba {
        deps.insert(
            "rustok-outbox".into(),
            dependency(workspace, "rustok-outbox", &[])?,
        );
        deps.insert(
            ports,
            path_dependency(owner, "/ports", &["grpc-client", "grpc-server"]),
        );
        deps.insert(
            "tonic".into(),
            dependency(workspace, "tonic", &["tls-ring", "tls-webpki-roots"])?,
        );
        // This external harness compiles the generated service source as its
        // own binary. The service explicitly selects rustls's AWS-LC provider.
        deps.insert("rustls".into(), dependency(workspace, "rustls", &[])?);
        // Compile the actual generated owner entrypoint as an independent executable.
        manifest.insert(
            "bin".into(),
            Value::Array(vec![Value::Table(Table::from_iter([
                (
                    "name".into(),
                    Value::String("generated-fba-owner-service".into()),
                ),
                (
                    "path".into(),
                    Value::String(format!("../ws/crates/modules/{owner}/src/bin/service.rs")),
                ),
            ]))]),
        );
    }
    manifest.insert("dependencies".into(), Value::Table(deps));
    if let Some(patches) = workspace.get("patch").and_then(|p| p.get("crates-io")) {
        let mut patches = patches.clone();
        for (_, entry) in patches
            .as_table_mut()
            .context("Crates.io patches must be a table")?
            .iter_mut()
        {
            rebase_path(entry);
        }
        manifest.insert(
            "patch".into(),
            Value::Table(Table::from_iter([("crates-io".into(), patches)])),
        );
    }
    Ok(toml::to_string_pretty(&manifest)?)
}

pub(super) fn path_dependency(owner: &str, suffix: &str, features: &[&str]) -> Value {
    Value::Table(Table::from_iter([
        (
            "path".into(),
            Value::String(format!("../ws/crates/modules/{owner}{suffix}")),
        ),
        ("default-features".into(), Value::Boolean(false)),
        (
            "features".into(),
            Value::Array(
                features
                    .iter()
                    .map(|f| Value::String((*f).into()))
                    .collect(),
            ),
        ),
    ]))
}

impl Matrix {
    pub(super) fn generated_selected_public_projection_api_tests(
        &self,
        scratch: &Path,
    ) -> Result<()> {
        self.generate_with_matching_previews(FIXTURE)?;
        // External integration crate: no distribution dev-dependencies or default host.
        let harness = scratch.join("selected-public-projection");
        fs::create_dir_all(harness.join("tests/support"))?;
        fs::create_dir(harness.join("src"))?;
        fs::write(harness.join("src/lib.rs"), "")?;
        fs::write(harness.join("tests/public_transport.rs"), SOURCE)?;
        fs::write(harness.join("tests/support/projection.rs"), SUPPORT)?;
        fs::write(harness.join("tests/support/wire.rs"), WIRE)?;
        fs::write(harness.join("tests/support/control.rs"), CONTROL)?;
        let workspace: Value =
            toml::from_str(&fs::read_to_string(self.source.join("Cargo.toml"))?)?;
        fs::write(
            harness.join("Cargo.toml"),
            harness_manifest(&workspace, OWNER, "scaffold_matrix_projection_api", false)?,
        )?;
        fs::copy(self.source.join("Cargo.lock"), harness.join("Cargo.lock"))?;
        let manifest = harness.join("Cargo.toml");
        let manifest = manifest
            .to_str()
            .context("Harness manifest path is not UTF-8")?;
        let tree = self
            .cargo_process("tree")
            .args(&port_api::external_graph(manifest)[1..])
            .output()?;
        ensure!(
            tree.status.success(),
            "Selected projection graph failed: {}",
            String::from_utf8_lossy(&tree.stderr)
        );
        let graph = String::from_utf8(tree.stdout)?;
        for required in [
            OWNER,
            STOREFRONT,
            "rustok-distribution",
            "rustok-index",
            "rustok-search",
            "rustok-channel",
        ] {
            ensure!(
                graph
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(required)),
                "Selected projection graph omitted {required}"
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
            .args(features_args(manifest))
            .output()?;
        ensure!(
            features.status.success(),
            "Selected projection feature graph failed: {}",
            String::from_utf8_lossy(&features.stderr)
        );
        ensure!(
            !String::from_utf8(features.stdout)?.contains("feature \"test-transport-fallback\""),
            "Selected projection graph enabled non-durable test transport fallback"
        );
        println!(
            "Selected native distribution graph contains real projection providers and excludes default host/optional owners."
        );
        let args = test_args(manifest);
        self.generated_api_case(CASE, &args)?;
        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join("storefront/src/transport/native_server_adapter.rs");
        let original = fs::read_to_string(&path)?;
        let marker = "title: record.title,";
        ensure!(
            original.matches(marker).count() == 1,
            "Expected one native storefront title mapping"
        );
        fs::write(
            &path,
            original.replace(
                marker,
                "title: String::from(\"wrong actual provider title\"),",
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
                && log.contains(EXPECTED_FAILURE)
                && log.contains("wrong actual provider title"),
            "Expected generated mounted title assertion against real projection:\n{log}"
        );
        println!(
            "Generated selected projection transport regression rejected by real Index response assertion."
        );

        let path = self
            .source
            .join("crates/modules")
            .join(OWNER)
            .join("src/services/record/public_list.rs");
        let original = fs::read_to_string(&path)?;
        ensure!(
            original.matches(LOCALE_MARKER).count() == 1,
            "Expected one native public locale selection marker"
        );
        fs::write(
            &path,
            original.replace(
                LOCALE_MARKER,
                "selected.locale = locale.unwrap_or(admission.default_locale()).to_owned();",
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
                && log.contains(LOCALE_FAILURE),
            "Expected real projection locale admission assertion:\n{log}"
        );
        println!(
            "Generated selected projection locale bypass rejected by real Index response assertion."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_projection_preview_is_explicit_and_postgres_only() {
        let plan = preview(true, false);
        assert_eq!(plan["requires_postgres"], true);
        assert_eq!(plan["postgres_selected"], false);
        assert_eq!(plan["positive"], plan["negative"]["command"]);
        assert_eq!(plan["positive"], plan["locale_negative"]["command"]);
        assert_eq!(plan["locale_negative"]["expected_failure"], LOCALE_FAILURE);
        assert!(include_str!("../persistence/public_list.rs.in").contains(LOCALE_MARKER));
        assert!(SOURCE.contains(LOCALE_FAILURE));
        assert!(
            plan["positive"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("--ignored"))
        );
        assert!(
            plan["positive"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("--offline"))
        );
    }
    #[test]
    fn selected_projection_dependencies_keep_workspace_features_and_rebase_paths() {
        let source: Value = toml::from_str("[workspace.dependencies]\nfoo = { path = \"crates/foo\", default-features = false, features = [\"one\"] }\nbar = \"1.0\"").unwrap();
        let foo = dependency(&source, "foo", &["one", "two"]).unwrap();
        assert_eq!(foo["path"].as_str(), Some("../ws/crates/foo"));
        assert_eq!(foo["default-features"].as_bool(), Some(false));
        assert_eq!(foo["features"].as_array().unwrap().len(), 2);
        assert_eq!(
            dependency(&source, "bar", &["ssr"]).unwrap()["version"].as_str(),
            Some("1.0")
        );
        let workspace: Value = toml::from_str(include_str!("../../../../Cargo.toml")).unwrap();
        let rendered: Value = toml::from_str(
            &harness_manifest(&workspace, OWNER, "scaffold_matrix_projection_api", false).unwrap(),
        )
        .unwrap();
        let distribution = &rendered["dependencies"]["rustok-distribution"];
        assert_eq!(distribution["default-features"].as_bool(), Some(false));
        assert_eq!(
            distribution["features"].as_array().unwrap(),
            &[Value::String("mod-scaffold_matrix_projection_api".into())]
        );
        assert_eq!(
            rendered["patch"]["crates-io"]["fluent-bundle"]["path"].as_str(),
            Some("../ws/crates/utils/fluent-bundle-vendored")
        );
        syn::parse_file(SOURCE).expect("selected projection fixture must be valid Rust");
        syn::parse_file(SUPPORT).expect("selected projection support must be valid Rust");
        syn::parse_file(WIRE).expect("wire support must be valid Rust");
        syn::parse_file(CONTROL).expect("control support must be valid Rust");
    }
}
