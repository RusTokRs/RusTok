use crate::manifest_io::load_manifest_from;
use anyhow::{Context, Result, ensure};
use rustok_manifest::ModuleSpec;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Component, Path};
use toml::Value;

const SERVICE_BIN: &str = "src/bin/service.rs";
const GRPC_FEATURES: [&str; 2] = ["grpc-client", "grpc-server"];

/// Checks declared dependencies and source placement. Runtime profiles need separate evidence.
pub(crate) fn lint(workspace: &Path, slug: &str) -> Result<()> {
    let (owners, registered) = declared_layout_owners(workspace)?;
    let owner = owners.get(slug).with_context(|| {
        format!("Unknown native path module '{slug}' in declared module profiles")
    })?;
    let owner_path = owner.path.as_deref().map(Path::new).filter(|path| {
        owner.source == "path"
            && !path.as_os_str().is_empty()
            && path
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
    });
    let owner_path =
        owner_path.with_context(|| format!("Module '{slug}' must have a local owner path"))?;
    let owner_root = workspace.join(owner_path);
    let ports_path = owner_path.join("ports");
    let ports_root = workspace.join(&ports_path);
    match fs::symlink_metadata(&ports_root) {
        Ok(metadata) => ensure!(
            metadata.is_dir(),
            "{} must be a directory",
            ports_root.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!(
                "Module '{slug}' is missing its canonical FBA package at {}",
                ports_path.display()
            );
        }
        Err(error) => {
            return Err(error).with_context(|| format!("Cannot inspect {}", ports_root.display()));
        }
    }

    let resolved_ports = ports_root.canonicalize()?;
    ensure!(
        resolved_ports.starts_with(workspace.canonicalize()?),
        "FBA package path escapes the workspace"
    );
    let owner_manifest = read_manifest(&owner_root.join("Cargo.toml"))?;
    let ports_manifest = read_manifest(&ports_root.join("Cargo.toml"))?;
    let workspace_manifest = read_manifest(&workspace.join("Cargo.toml"))?;
    let workspace_table = workspace_manifest
        .get("workspace")
        .context("Root Cargo.toml is missing [workspace]")?;
    ensure!(
        workspace_table.get("members").is_some_and(
            |members| strings(members).any(|member| Path::new(member) == ports_path.as_path())
        ),
        "Register {} explicitly in Cargo workspace.members",
        ports_path.display()
    );

    let owner_name = owner.crate_name.as_str();
    let ports_name = format!("{owner_name}-ports");
    ensure!(
        !registered.contains(&ports_name)
            && !owners.values().any(|module| {
                module
                    .path
                    .as_deref()
                    .is_some_and(|path| Path::new(path) == ports_path)
            })
            && !ports_root.join("rustok-module.toml").exists(),
        "The FBA ports package belongs to '{slug}' and must not have a separate module identity"
    );
    ensure!(
        !owner_root.join("transport/Cargo.toml").exists(),
        "Move the former nested transport package into the canonical FBA layout"
    );
    ensure!(
        ports_root.join("src/lib.rs").is_file(),
        "Missing FBA source {}",
        ports_root.join("src/lib.rs").display()
    );
    ensure!(
        ports_manifest.get("bin").is_none()
            && !ports_root.join("src/bin").exists()
            && !ports_root.join("src/main.rs").exists(),
        "Standalone binaries belong to the owner, not its ports package"
    );

    let registered_owners: HashSet<&str> = registered.iter().map(String::as_str).collect();
    let catalog = workspace_table.get("dependencies");
    check_manifests(
        owner_name,
        &owner_manifest,
        &ports_manifest,
        catalog,
        &registered_owners,
        Some(&owner_root),
    )?;
    let (ports_key, definition, inherited) =
        owner_ports_dependency(&owner_manifest, catalog, &ports_name)?;
    let base = if inherited { workspace } else { &owner_root };
    let declared_path = definition
        .get("path")
        .and_then(Value::as_str)
        .context("The owner must depend on its local ports package by path")?;
    ensure!(
        base.join(declared_path).canonicalize()? == resolved_ports,
        "The owner dependency '{ports_key}' must refer to {}",
        ports_path.display()
    );

    let grpc = GRPC_FEATURES
        .iter()
        .any(|feature| has_feature(&ports_manifest, feature))
        || ports_root.join("proto").exists()
        || ports_root.join("build.rs").exists()
        || ports_root.join("src/grpc").exists();
    if grpc {
        ensure!(
            GRPC_FEATURES
                .iter()
                .all(|feature| has_feature(&ports_manifest, feature)),
            "FBA gRPC ports must declare both 'grpc-client' and 'grpc-server' features"
        );
        ensure!(
            ports_root.join("build.rs").is_file()
                && ports_root.join("src/grpc").is_dir()
                && has_proto(&ports_root.join("proto"))?,
            "FBA gRPC ports require build.rs, src/grpc/ and an owner schema under proto/"
        );
    }
    check_service(&owner_manifest, &owner_root, grpc.then_some(ports_key))?;
    Ok(())
}

/// Static package inventory, independent of which profile is selected for
/// a deployment. Profile-only native owners must not escape the same lint.
fn declared_layout_owners(
    workspace: &Path,
) -> Result<(BTreeMap<String, ModuleSpec>, HashSet<String>)> {
    let mut paths = vec![workspace.join("modules.toml")];
    for entry in fs::read_dir(workspace)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if (name.starts_with("modules.") && name.ends_with(".toml"))
            || name == "modules.toml.example"
        {
            if entry.path() != workspace.join("modules.toml") {
                paths.push(entry.path());
            }
        }
    }
    paths.sort();
    paths.dedup();
    let mut owners = BTreeMap::new();
    let mut registered = HashSet::new();
    for path in paths {
        let profile = load_manifest_from(&path)?;
        for (slug, spec) in profile.modules {
            registered.insert(spec.crate_name.clone());
            if spec.source == "path" {
                merge_native_identity(&mut owners, slug, spec)
                    .with_context(|| format!("Conflicting native owner in {}", path.display()))?;
            }
        }
    }
    Ok((owners, registered))
}

fn merge_native_identity(
    owners: &mut BTreeMap<String, ModuleSpec>,
    slug: String,
    spec: ModuleSpec,
) -> Result<()> {
    if let Some(existing) = owners.get(&slug) {
        ensure!(
            existing.crate_name == spec.crate_name && existing.path == spec.path,
            "Native module '{slug}' has conflicting package or path declarations"
        );
    } else {
        owners.insert(slug, spec);
    }
    Ok(())
}

fn read_manifest(path: &Path) -> Result<Value> {
    let source =
        fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))?;
    toml::from_str(&source).with_context(|| format!("Invalid TOML in {}", path.display()))
}

fn check_manifests(
    owner_name: &str,
    owner: &Value,
    ports: &Value,
    catalog: Option<&Value>,
    registered_owners: &HashSet<&str>,
    owner_root: Option<&Path>,
) -> Result<()> {
    let ports_name = format!("{owner_name}-ports");
    for (manifest, name) in [(owner, owner_name), (ports, ports_name.as_str())] {
        ensure!(
            manifest
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(Value::as_str)
                == Some(name),
            "FBA Cargo package must be named '{name}'"
        );
    }

    for section in dependency_scopes(owner) {
        for kind in ["dependencies", "build-dependencies"] {
            for (key, dependency) in dependencies(section, kind) {
                let (package, definition) = resolve_dependency(key, dependency, catalog)?;
                // MP-05 explicitly retains these historical schema helpers in
                // the single Flex owner. This is not a serving dependency and
                // is not a general exemption for foreign owner roots.
                if package == "flex"
                    && kind == "dependencies"
                    && std::ptr::eq(section, owner)
                    && let Some(root) = owner_root
                    && let Some(migration) = historical_flex_donor_migration(owner_name)
                    && is_migrations_only_flex_dependency(owner, key, dependency, definition)
                {
                    verify_historical_flex_source(root, migration)?;
                    continue;
                }
                ensure!(
                    !registered_owners.contains(package) && package != "rustok-server",
                    "Owner '{owner_name}' declares a dependency on runtime '{package}'; bind its public ports instead"
                );
            }
        }
    }

    let default_ports_features = enabled_features(ports, "default");
    ensure!(
        GRPC_FEATURES
            .iter()
            .all(|feature| !default_ports_features.contains(feature)),
        "FBA gRPC features must be opt-in"
    );
    for section in dependency_scopes(ports) {
        for kind in ["dependencies", "build-dependencies", "dev-dependencies"] {
            for (key, dependency) in dependencies(section, kind) {
                let (package, definition) = resolve_dependency(key, dependency, catalog)?;
                ensure!(
                    package != owner_name
                        && !registered_owners.contains(package)
                        && !matches!(
                            package,
                            "rustok-server"
                                | "rustok-runtime"
                                | "sea-orm"
                                | "sea-orm-migration"
                                | "sqlx"
                                | "postgres"
                                | "tokio-postgres"
                                | "diesel"
                                | "rusqlite"
                        ),
                    "FBA ports must not depend on runtime or storage package '{package}'"
                );
                if package == "rustok-api" {
                    let runtime_features = ["runtime", "server"];
                    ensure!(
                        [definition, dependency].into_iter().all(|dep| dep
                            .get("features")
                            .into_iter()
                            .flat_map(strings)
                            .all(|feature| !runtime_features.contains(&feature)))
                            && ports
                                .get("features")
                                .and_then(Value::as_table)
                                .into_iter()
                                .flat_map(|features| features.values())
                                .flat_map(strings)
                                .all(|feature| {
                                    let Some((dep, enabled)) = feature.split_once('/') else {
                                        return true;
                                    };
                                    dep.trim_end_matches('?') != key
                                        || !runtime_features.contains(&enabled)
                                }),
                        "FBA ports must use rustok-api without its runtime or server features"
                    );
                }
                if kind != "dev-dependencies"
                    && matches!(
                        package,
                        "tonic"
                            | "tonic-prost"
                            | "prost"
                            | "prost-types"
                            | "protoc-bin-vendored"
                            | "tonic-prost-build"
                            | "tonic-build"
                            | "prost-build"
                    )
                {
                    ensure!(
                        dependency.get("optional").and_then(Value::as_bool) == Some(true)
                            && !default_ports_features.iter().any(|feature| {
                                let feature = feature.strip_prefix("dep:").unwrap_or(feature);
                                feature
                                    .split('/')
                                    .next()
                                    .unwrap_or(feature)
                                    .trim_end_matches('?')
                                    == key
                            }),
                        "FBA gRPC dependency '{key}' must be optional and disabled by default"
                    );
                }
            }
        }
    }
    Ok(())
}

/// Existing schema prerequisites accepted in MP-05. Topic values now use the
/// selected native contract, leaving Forum only its historical trigger DDL.
fn historical_flex_donor_migration(owner: &str) -> Option<&'static str> {
    match owner {
        "rustok-auth" => Some("m20260716_000001_create_flex_field_definition_cache_generation.rs"),
        "rustok-product" => Some("m20260716_000002_add_product_field_cache_generation_trigger.rs"),
        "rustok-commerce" => Some("m20260716_000003_add_order_field_cache_generation_trigger.rs"),
        "rustok-forum" => Some("m20260716_000004_add_topic_field_cache_generation_trigger.rs"),
        _ => None,
    }
}

fn is_migrations_only_flex_dependency(
    owner: &Value,
    key: &str,
    dependency: &Value,
    definition: &Value,
) -> bool {
    if key != "flex"
        || dependency.get("workspace").and_then(Value::as_bool) != Some(true)
        || definition.get("path").and_then(Value::as_str) != Some("crates/modules/flex")
        || definition.get("default-features").and_then(Value::as_bool) != Some(false)
        || dependency.get("default-features").and_then(Value::as_bool) == Some(true)
    {
        return false;
    }
    let features: HashSet<_> = [definition, dependency]
        .into_iter()
        .filter_map(|value| value.get("features"))
        .flat_map(strings)
        .collect();
    if features != HashSet::from(["migrations"]) {
        return false;
    }
    // Cargo feature unification must not turn the schema edge into attached,
    // server, service or another future implementation feature, including weak
    // activation and inactive opt-in profiles.
    owner
        .get("features")
        .and_then(Value::as_table)
        .into_iter()
        .flat_map(|features| features.values())
        .flat_map(strings)
        .all(|feature| {
            feature.split_once('/').is_none_or(|(dependency, enabled)| {
                dependency.trim_end_matches('?') != key || enabled == "migrations"
            })
        })
}

/// Tokenize rather than grep: comments and strings are not references, and
/// grouped use trees, qualified paths and macro tokens cannot hide a Flex
/// identifier. Only the named historical migration may refer to
/// `flex::cache_generation`; newly introduced references fail closed.
fn flex_source_is_ddl_only(tokens: proc_macro2::TokenStream, allow_ddl: bool) -> bool {
    use proc_macro2::TokenTree;
    let tokens: Vec<_> = tokens.into_iter().collect();
    for (i, token) in tokens.iter().enumerate() {
        match token {
            TokenTree::Group(group) if !flex_source_is_ddl_only(group.stream(), allow_ddl) => {
                return false;
            }
            TokenTree::Ident(name) if name == "flex" || name == "r#flex" => {
                let is_ddl = allow_ddl
                    && matches!(tokens.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == ':')
                    && matches!(tokens.get(i + 2), Some(TokenTree::Punct(p)) if p.as_char() == ':')
                    && matches!(tokens.get(i + 3), Some(TokenTree::Ident(name)) if name == "cache_generation");
                if !is_ddl {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

/// A source file can opt into test-only Rust compilation with the exact inner
/// attribute `#![cfg(test)]`. Unlike a directory name or an outer item
/// attribute, that protects the entire file even if it is referenced elsewhere.
/// Do not accept `cfg_attr`, compound conditions, or a serving-profile alias.
fn rust_source_is_test_only(tokens: &proc_macro2::TokenStream) -> bool {
    use proc_macro2::{Delimiter, TokenTree};
    let mut tokens = tokens.clone().into_iter();
    let (Some(TokenTree::Punct(hash)), Some(TokenTree::Punct(bang)), Some(TokenTree::Group(attr))) =
        (tokens.next(), tokens.next(), tokens.next())
    else {
        return false;
    };
    if hash.as_char() != '#' || bang.as_char() != '!' || attr.delimiter() != Delimiter::Bracket {
        return false;
    }
    let mut attr = attr.stream().into_iter();
    let (Some(TokenTree::Ident(cfg)), Some(TokenTree::Group(condition))) =
        (attr.next(), attr.next())
    else {
        return false;
    };
    if cfg != "cfg" || condition.delimiter() != Delimiter::Parenthesis || attr.next().is_some() {
        return false;
    }
    let mut condition = condition.stream().into_iter();
    matches!(condition.next(), Some(TokenTree::Ident(test)) if test == "test")
        && condition.next().is_none()
}

fn verify_historical_flex_source(root: &Path, migration: &str) -> Result<()> {
    let approved = root.join("src/migrations").join(migration);
    ensure!(
        approved.is_file(),
        "Missing approved historical Flex migration {}",
        approved.display()
    );
    fn visit(path: &Path, approved: &Path) -> Result<()> {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                visit(&path, approved)?;
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                ensure!(
                    kind.is_file(),
                    "Cannot verify non-regular Rust source {}",
                    path.display()
                );
                let source = fs::read_to_string(&path)?;
                let tokens: proc_macro2::TokenStream = source.parse().map_err(|error| {
                    anyhow::anyhow!("Cannot tokenize {}: {error}", path.display())
                })?;
                ensure!(
                    rust_source_is_test_only(&tokens)
                        || flex_source_is_ddl_only(tokens, path == approved),
                    "Historical Flex migration dependency is used outside the approved DDL boundary in {}; bind the public contract instead",
                    path.display()
                );
            }
        }
        Ok(())
    }
    visit(&root.join("src"), &approved)
}

fn check_service(owner: &Value, root: &Path, grpc_ports_key: Option<&str>) -> Result<()> {
    let mut service = owner
        .get("bin")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|bin| bin.get("path").and_then(Value::as_str) == Some(SERVICE_BIN));
    let bin = service.next();
    if bin.is_none() && !root.join(SERVICE_BIN).exists() && !has_feature(owner, "service") {
        return Ok(());
    }
    let bin =
        bin.context("Declare the standalone service at src/bin/service.rs in owner [[bin]]")?;
    ensure!(
        service.next().is_none()
            && root.join(SERVICE_BIN).is_file()
            && owner
                .get("package")
                .and_then(|package| package.get("autobins"))
                .and_then(Value::as_bool)
                == Some(false)
            && bin
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| !name.is_empty())
            && bin
                .get("required-features")
                .is_some_and(|value| strings(value).eq(["service"])),
        "The owner service requires an explicit [[bin]] name, path = \"src/bin/service.rs\", required-features = [\"service\"] and package.autobins = false"
    );
    ensure!(
        has_feature(owner, "service") && !enabled_features(owner, "default").contains("service"),
        "The owner must declare an opt-in 'service' feature"
    );
    if let Some(key) = grpc_ports_key {
        ensure!(
            enabled_features(owner, "service").contains(format!("{key}/grpc-server").as_str()),
            "The owner 'service' feature must enable '{key}/grpc-server'"
        );
    }
    Ok(())
}

fn owner_ports_dependency<'a>(
    owner: &'a Value,
    catalog: Option<&'a Value>,
    ports_name: &str,
) -> Result<(&'a str, &'a Value, bool)> {
    for (key, dependency) in dependencies(owner, "dependencies") {
        let (package, definition) = resolve_dependency(key, dependency, catalog)?;
        if package == ports_name {
            if dependency.get("optional").and_then(Value::as_bool) == Some(true) {
                // Migration-only owners need not link their public operation
                // types just to apply a schema. Every actual implementation
                // profile must still activate its own contract.
                let defaults = enabled_features(owner, "default");
                ensure!(
                    has_feature(owner, "migrations")
                        && defaults.contains("migrations")
                        && !activates_dependency(&enabled_features(owner, "migrations"), key),
                    "Optional owner ports require a separate migration-only profile"
                );
                for profile in ["default", "server", "runtime", "attached", "service"] {
                    if has_feature(owner, profile) {
                        ensure!(
                            activates_dependency(&enabled_features(owner, profile), key),
                            "Owner implementation profile '{profile}' must activate its ports package '{key}'"
                        );
                    }
                }
            }
            return Ok((
                key,
                definition,
                dependency.get("workspace").and_then(Value::as_bool) == Some(true),
            ));
        }
    }
    anyhow::bail!("Owner [dependencies] must include '{ports_name}'")
}

fn dependency_scopes(manifest: &Value) -> impl Iterator<Item = &Value> {
    std::iter::once(manifest).chain(
        manifest
            .get("target")
            .and_then(Value::as_table)
            .into_iter()
            .flat_map(|targets| targets.values()),
    )
}

fn dependencies<'a>(scope: &'a Value, kind: &str) -> impl Iterator<Item = (&'a str, &'a Value)> {
    scope
        .get(kind)
        .and_then(Value::as_table)
        .into_iter()
        .flatten()
        .map(|(key, dependency)| (key.as_str(), dependency))
}

fn resolve_dependency<'a>(
    key: &'a str,
    dependency: &'a Value,
    catalog: Option<&'a Value>,
) -> Result<(&'a str, &'a Value)> {
    let definition = if dependency.get("workspace").and_then(Value::as_bool) == Some(true) {
        catalog
            .and_then(|table| table.get(key))
            .with_context(|| format!("Missing inherited Cargo dependency '{key}'"))?
    } else {
        dependency
    };
    Ok((
        definition
            .get("package")
            .and_then(Value::as_str)
            .unwrap_or(key),
        definition,
    ))
}

fn has_feature(manifest: &Value, feature: &str) -> bool {
    manifest
        .get("features")
        .and_then(|table| table.get(feature))
        .is_some_and(Value::is_array)
}

fn enabled_features<'a>(manifest: &'a Value, root: &'a str) -> HashSet<&'a str> {
    let features = manifest.get("features");
    let mut pending = vec![root];
    let mut visited = HashSet::new();
    while let Some(feature) = pending.pop() {
        if visited.insert(feature)
            && let Some(next) = features.and_then(|table| table.get(feature))
        {
            pending.extend(strings(next));
        }
    }
    visited
}

/// Only explicit dependency activation counts. A weak `dep?/feature`
/// expression enables a feature if the dependency is already selected; it
/// cannot make this optional dependency available by itself.
fn activates_dependency(features: &HashSet<&str>, key: &str) -> bool {
    features.iter().any(|feature| {
        feature.strip_prefix("dep:") == Some(key)
            || feature.split_once('/').is_some_and(|(dep, _)| dep == key)
    })
}

fn strings(value: &Value) -> impl Iterator<Item = &str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn has_proto(dir: &Path) -> Result<bool> {
    if !dir.is_dir() {
        return Ok(false);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() && entry.path().extension().is_some_and(|ext| ext == "proto")
            || kind.is_dir() && has_proto(&entry.path())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = r#"
[package]
name = "rustok-sample"
autobins = false

[dependencies]
owner-contract = { package = "rustok-sample-ports", path = "ports" }
"#;
    const PORTS: &str = "[package]\nname = \"rustok-sample-ports\"\n";
    const CATALOG: &str = r#"
private-owner = { package = "rustok-peer", path = "crates/modules/rustok-peer" }
"#;

    #[test]
    fn profile_only_identity_is_included_and_conflicts_are_rejected() {
        let entry = |path: &str| -> ModuleSpec {
            toml::from_str(&format!(
                "crate = \"rustok-profile-seller\"\nsource = \"path\"\npath = \"{path}\"\n"
            ))
            .unwrap()
        };
        let mut owners = BTreeMap::new();
        merge_native_identity(&mut owners, "seller".into(), entry("crates/modules/seller"))
            .unwrap();
        assert_eq!(owners["seller"].crate_name, "rustok-profile-seller");
        merge_native_identity(&mut owners, "seller".into(), entry("crates/modules/seller"))
            .unwrap();
        assert!(
            merge_native_identity(
                &mut owners,
                "seller".into(),
                entry("crates/modules/substitute")
            )
            .is_err()
        );
    }

    #[test]
    fn ports_dependency_is_local_and_base_builds_need_no_grpc() {
        let owner = toml::from_str(OWNER).unwrap();
        let ports = toml::from_str(PORTS).unwrap();
        check_manifests("rustok-sample", &owner, &ports, None, &HashSet::new(), None).unwrap();
        let (key, definition, inherited) =
            owner_ports_dependency(&owner, None, "rustok-sample-ports").unwrap();
        assert_eq!(key, "owner-contract");
        assert_eq!(
            definition.get("path").and_then(Value::as_str),
            Some("ports")
        );
        assert!(!inherited);
    }

    #[test]
    fn optional_ports_are_allowed_only_for_a_real_migration_only_split() {
        let owner = OWNER.replace("path = \"ports\"", "path = \"ports\", optional = true");
        let owner = format!(
            "{owner}\n[features]\ndefault = [\"server\"]\nmigrations = []\nattached = [\"migrations\", \"dep:owner-contract\"]\nserver = [\"attached\"]\nservice = [\"server\", \"owner-contract/grpc-server\"]\n"
        );
        let valid = toml::from_str(&owner).unwrap();
        assert!(owner_ports_dependency(&valid, None, "rustok-sample-ports").is_ok());

        for (original, replacement, message) in [
            (
                "attached = [\"migrations\", \"dep:owner-contract\"]",
                "attached = [\"migrations\"]",
                "default",
            ),
            (
                "dep:owner-contract",
                "owner-contract?/grpc-server",
                "default",
            ),
            (
                "service = [\"server\", \"owner-contract/grpc-server\"]",
                "service = [\"migrations\"]",
                "service",
            ),
            (
                "migrations = []",
                "migrations = [\"dep:owner-contract\"]",
                "migration-only",
            ),
        ] {
            let invalid = toml::from_str(&owner.replace(original, replacement)).unwrap();
            assert!(
                owner_ports_dependency(&invalid, None, "rustok-sample-ports")
                    .unwrap_err()
                    .to_string()
                    .contains(message)
            );
        }
    }

    #[test]
    fn inherited_target_dependency_cannot_link_foreign_runtime() {
        let owners = HashSet::from(["rustok-sample", "rustok-peer"]);
        let catalog = toml::from_str(CATALOG).unwrap();
        let owner = toml::from_str(OWNER).unwrap();
        let ports = toml::from_str(&format!(
            "{PORTS}\n[target.'cfg(unix)'.build-dependencies]\nprivate-owner.workspace = true\n"
        ))
        .unwrap();
        assert!(
            check_manifests(
                "rustok-sample",
                &owner,
                &ports,
                Some(&catalog),
                &owners,
                None
            )
            .unwrap_err()
            .to_string()
            .contains("rustok-peer")
        );
        let owner = toml::from_str(&format!(
            "{OWNER}\n[target.'cfg(unix)'.dependencies]\nprivate-owner.workspace = true\n"
        ))
        .unwrap();
        let ports = toml::from_str(PORTS).unwrap();
        assert!(
            check_manifests(
                "rustok-sample",
                &owner,
                &ports,
                Some(&catalog),
                &owners,
                None
            )
            .unwrap_err()
            .to_string()
            .contains("bind its public ports")
        );
    }

    #[test]
    fn historical_flex_schema_edge_requires_exact_features_and_canonical_owner() {
        let catalog: Value = toml::from_str(
            r#"
flex = { path = "crates/modules/flex", default-features = false }
"#,
        )
        .unwrap();
        let source = format!(
            r#"{OWNER}
flex = {{ workspace = true, features = ["migrations"] }}

[features]
default = ["server"]
server = ["flex/migrations"]
"#
        );
        let check = |source: &str, catalog: &Value| {
            let owner: Value = toml::from_str(source).unwrap();
            let (key, dep) = dependencies(&owner, "dependencies")
                .find(|(key, _)| *key == "flex")
                .unwrap();
            let (_, definition) = resolve_dependency(key, dep, Some(catalog)).unwrap();
            is_migrations_only_flex_dependency(&owner, key, dep, definition)
        };
        assert!(check(&source, &catalog));
        for invalid in [
            source.replace("flex/migrations", "flex/attached"),
            source.replace("flex/migrations", "flex?/server"),
            source.replace("flex/migrations", "flex/default"),
            source.replace(
                "features = [\"migrations\"]",
                "features = [\"migrations\", \"service\"]",
            ),
            source.replace("features = [\"migrations\"]", "features = []"),
            source.replace(
                "workspace = true",
                "workspace = true, default-features = true",
            ),
        ] {
            assert!(!check(&invalid, &catalog), "{invalid}");
        }
        let default_enabled: Value =
            toml::from_str("flex = { path = \"crates/modules/flex\" }").unwrap();
        assert!(!check(&source, &default_enabled));
        assert!(historical_flex_donor_migration("rustok-auth").is_some());
        assert!(historical_flex_donor_migration("rustok-product").is_some());
        assert!(historical_flex_donor_migration("rustok-commerce").is_some());
        assert!(historical_flex_donor_migration("rustok-forum").is_some());
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/modules/rustok-forum");
        verify_historical_flex_source(
            &root,
            historical_flex_donor_migration("rustok-forum").unwrap(),
        )
        .unwrap();
        assert!(historical_flex_donor_migration("rustok-sample").is_none());
    }

    #[test]
    fn historical_flex_schema_source_cannot_hide_serving_usage() {
        let approved =
            "use flex :: cache_generation::{create_field_definition_cache_generation_table};";
        assert!(flex_source_is_ddl_only(approved.parse().unwrap(), true));
        assert!(!flex_source_is_ddl_only(approved.parse().unwrap(), false));
        for source in [
            "use flex::{AttachedEntityRef};",
            "fn f() { flex::prepare_attached_values_update(); }",
            "use ::flex as owner;",
            "extern crate flex as owner;",
            "use {flex::{attached}};",
            "some_macro!(flex::attached);",
            "fn f() { r#flex::attached(); }",
        ] {
            assert!(
                !flex_source_is_ddl_only(source.parse().unwrap(), true),
                "{source}"
            );
            assert!(
                !flex_source_is_ddl_only(source.parse().unwrap(), false),
                "{source}"
            );
        }
        assert!(flex_source_is_ddl_only(
            r#"// flex::attached
            const LABEL: &str = "flex::attached";
            use flex_ports::FlexAttachedSchemaReadPort;"#
                .parse()
                .unwrap(),
            false
        ));
    }

    #[test]
    fn exact_inner_test_cfg_does_not_admit_serving_flex_references() {
        let fixture = "#![cfg(test)] use flex::FlexVersionedSchemaReadService;";
        assert!(rust_source_is_test_only(&fixture.parse().unwrap()));
        for serving in [
            "#[cfg(test)] use flex::FlexVersionedSchemaReadService; fn f() { flex::attached(); }",
            "#![cfg(any(test, feature = \"server\"))] use flex::AttachedEntityRef;",
            "#![cfg_attr(test, cfg(test))] use flex::AttachedEntityRef;",
            "#![cfg(not(test))] use flex::AttachedEntityRef;",
            "// #![cfg(test)]\n use flex::AttachedEntityRef;",
            "const C: &str = \"#![cfg(test)]\"; use flex::AttachedEntityRef;",
        ] {
            let tokens = serving.parse().unwrap();
            assert!(!rust_source_is_test_only(&tokens), "{serving}");
            assert!(!flex_source_is_ddl_only(tokens, false), "{serving}");
        }
        let product = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/modules/rustok-product");
        verify_historical_flex_source(
            &product,
            historical_flex_donor_migration("rustok-product").unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn base_ports_profile_rejects_grpc_through_default_alias() {
        let owner = toml::from_str(OWNER).unwrap();
        let ports = toml::from_str(&format!(
            "{PORTS}\n[features]\ndefault = [\"combined\"]\ncombined = [\"grpc-client\"]\ngrpc-client = []\n"
        ))
        .unwrap();
        assert!(
            check_manifests("rustok-sample", &owner, &ports, None, &HashSet::new(), None)
                .unwrap_err()
                .to_string()
                .contains("opt-in")
        );
    }
}
