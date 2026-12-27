use super::{
    Matrix,
    local_package_registry::{REGISTRY, Registry},
    port_api,
    remote_package_api::{PACKAGE_DIRS, output},
    remote_port_api::{OWNER, PORTS},
    remote_release_api as release,
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use toml::Value;

pub(super) fn consumer_manifest(
    workspace: &Value,
    versions: &BTreeMap<String, String>,
    requirement: &str,
) -> Result<String> {
    let mut manifest: Value = toml::from_str(&release::manifest(workspace, false)?)?;
    let root = manifest
        .as_table_mut()
        .context("Invalid consumer manifest")?;
    // In contrast with the earlier independent path consumer, this package
    // must not use any checkout patches or paths, even for locale providers.
    root.remove("patch");
    let deps = root
        .get_mut("dependencies")
        .and_then(Value::as_table_mut)
        .unwrap();
    for (name, version) in [
        ("rustok-api", format!("={}", versions["rustok-api"])),
        (PORTS, requirement.to_owned()),
    ] {
        let dep = deps
            .get_mut(name)
            .and_then(Value::as_table_mut)
            .context("Missing registry dependency")?;
        dep.remove("path");
        dep.insert("registry".into(), Value::String(REGISTRY.into()));
        dep.insert("version".into(), Value::String(version));
    }
    for (name, dep) in deps {
        ensure!(
            dep.get("path").is_none() && dep.get("git").is_none(),
            "Consumer contains checkout source {name}"
        );
    }
    Ok(toml::to_string_pretty(&manifest)?)
}

fn locked_version(lock: &Path, registry: &Registry, name: &str) -> Result<String> {
    let lock: Value = toml::from_str(&fs::read_to_string(lock)?)?;
    let packages = lock["package"]
        .as_array()
        .context("Invalid consumer lockfile")?;
    let expected_source = format!("registry+{}", registry.url);
    let mut matches = packages.iter().filter(|p| {
        p["name"].as_str() == Some(name)
            && p.get("source")
                .and_then(Value::as_str)
                .is_some_and(|s| s.trim_end_matches('/') == expected_source.trim_end_matches('/'))
    });
    let version = matches
        .next()
        .and_then(|p| p["version"].as_str())
        .with_context(|| format!("Missing registry-resolved {name}"))?
        .to_owned();
    ensure!(
        matches.next().is_none(),
        "Ambiguous locked fixture package {name}"
    );
    // The consumer uses one actual, registry-sourced copy, not a duplicate
    // path or crates.io dependency that happens to have a matching name.
    ensure!(
        packages
            .iter()
            .filter(|p| p["name"].as_str() == Some(name))
            .count()
            == 1,
        "Multiple package sources for {name}"
    );
    Ok(version)
}

pub(super) fn write_probe(
    path: &Path,
    workspace: &Value,
    versions: &BTreeMap<String, String>,
    exact: &str,
) -> Result<()> {
    fs::create_dir_all(path.join("src"))?;
    fs::write(
        path.join("Cargo.toml"),
        consumer_manifest(workspace, versions, &format!("={exact}"))?,
    )?;
    fs::write(path.join("src/main.rs"), "fn main() {}\n")?;
    Ok(())
}

impl Matrix {
    pub(super) fn registry_command(
        &self,
        registry: &Registry,
        subcommand: &str,
        directory: &Path,
    ) -> Command {
        let mut command = self.cargo_process(subcommand);
        registry.configure(&mut command);
        command.current_dir(directory);
        command
    }

    pub(super) fn registry_consumer_graph(
        &self,
        registry: &Registry,
        consumer: &Path,
        versions: &BTreeMap<String, String>,
        expected: &str,
    ) -> Result<()> {
        let lock = consumer.join("Cargo.lock");
        ensure!(
            locked_version(&lock, registry, PORTS)? == expected,
            "Wrong locked port package"
        );
        for (name, _) in PACKAGE_DIRS {
            ensure!(
                locked_version(&lock, registry, name)? == versions[*name],
                "Wrong foundational package version"
            );
        }
        let graph = output(
            self.registry_command(registry, "tree", consumer).args([
                "--locked",
                "--edges",
                "normal,build",
                "--prefix",
                "none",
                "--format",
                "{p}|{f}",
            ]),
            "registry consumer graph",
        )?;
        let graph = String::from_utf8(graph.stdout)?;
        release::verify_port_features(&graph, "grpc-client", "grpc-server")?;
        let normal = graph
            .lines()
            .map(|l| l.split('|').next().unwrap_or(l))
            .collect::<Vec<_>>()
            .join("\n");
        port_api::assert_absent(
            &normal,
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
        println!(
            "Registry consumer locked {PORTS} {expected}; no checkout/owner/storage dependencies."
        );
        Ok(())
    }
}
