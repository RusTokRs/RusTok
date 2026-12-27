// Disposable Cargo registry fixture. No publish API, credential or remote
// registry mutation exists. Cargo reads a real file:// git index and .crate
// archives; the registry is never a source replacement for crates.io.
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};
use toml::{Table, Value};

pub(super) const REGISTRY: &str = "scaffold-fixture";
const REGISTRY_ENV: &str = "CARGO_REGISTRIES_SCAFFOLD_FIXTURE_INDEX";
const CRATES_IO: &str = "https://github.com/rust-lang/crates.io-index";

pub(super) struct Registry {
    index: PathBuf,
    downloads: PathBuf,
    pub(super) url: String,
}

fn git(path: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .current_dir(path)
        .args([
            "-c",
            "user.name=RusTok disposable package fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()?;
    ensure!(
        output.status.success(),
        "Fixture index git failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn file_url(path: &Path) -> Result<String> {
    let absolute = fs::canonicalize(path)?;
    let url = url::Url::from_directory_path(&absolute)
        .map_err(|_| anyhow::anyhow!("Fixture registry path is not a file URL"))?;
    Ok(url.as_str().trim_end_matches('/').to_string())
}

impl Registry {
    pub(super) fn new(root: &Path) -> Result<Self> {
        let index = root.join("index");
        let downloads = root.join("downloads");
        fs::create_dir_all(&index)?;
        fs::create_dir_all(&downloads)?;
        let url = file_url(&index)?;
        fs::write(
            index.join("config.json"),
            serde_json::to_vec(&json!({
                "dl": format!("{}/{{crate}}/{{version}}/download", file_url(&downloads)?)
            }))?,
        )?;
        git(&index, &["init", "-q"])?;
        let registry = Self {
            index,
            downloads,
            url,
        };
        registry.commit("initialize disposable local Cargo index")?;
        Ok(registry)
    }

    pub(super) fn configure(&self, command: &mut Command) {
        command
            .env(REGISTRY_ENV, &self.url)
            .env_remove("CARGO_REGISTRIES_SCAFFOLD_FIXTURE_TOKEN");
    }

    fn commit(&self, message: &str) -> Result<()> {
        git(&self.index, &["add", "."])?;
        git(&self.index, &["commit", "-qm", message])
    }

    fn index_path(&self, name: &str) -> Result<PathBuf> {
        ensure!(
            !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'-' | b'_')),
            "Invalid fixture registry name"
        );
        let relative = match name.len() {
            1 => format!("1/{name}"),
            2 => format!("2/{name}"),
            3 => format!("3/{}/{name}", &name[..1]),
            _ => format!("{}/{}/{name}", &name[..2], &name[2..4]),
        };
        Ok(self.index.join(relative))
    }

    fn records(&self, name: &str) -> Result<Vec<Json>> {
        let path = self.index_path(name)?;
        if !path.exists() {
            return Ok(Vec::new());
        }
        fs::read_to_string(path)?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    }

    fn write_records(&self, name: &str, records: &[Json]) -> Result<()> {
        let path = self.index_path(name)?;
        fs::create_dir_all(path.parent().context("index path has no parent")?)?;
        let lines = records
            .iter()
            .map(serde_json::to_string)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        fs::write(path, format!("{}\n", lines.join("\n")))?;
        Ok(())
    }

    fn download_path(&self, name: &str, version: &str) -> Result<PathBuf> {
        self.index_path(name)?;
        semver::Version::parse(version)?;
        Ok(self.downloads.join(name).join(version).join("download"))
    }

    /// Build Cargo's own .crate archive, then expose its real normalized
    /// package manifest and digest through the fixture-only index.
    pub(super) fn package(
        &self,
        command: &mut Command,
        source: &Path,
        name: &str,
        version: &str,
    ) -> Result<String> {
        self.configure(command);
        let manifest = source.join("Cargo.toml");
        let output = command
            .current_dir(source)
            .env("CARGO_TARGET_DIR", source.join("target"))
            .args([
                "--registry",
                REGISTRY,
                "--allow-dirty",
                "--no-verify",
                "--manifest-path",
            ])
            .arg(&manifest)
            .output()?;
        ensure!(
            output.status.success(),
            "Cargo package {name} {version} failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let archive = source
            .join("target/package")
            .join(format!("{name}-{version}.crate"));
        let bytes = fs::read(&archive)?;
        let checksum = hex::encode(Sha256::digest(&bytes));
        let normalized = archive_manifest(&bytes, name, version)?;
        ensure!(
            normalized["package"]["name"].as_str() == Some(name)
                && normalized["package"]["version"].as_str() == Some(version),
            "Cargo archive identity mismatch"
        );
        let entry = index_record(&normalized, &self.url, &checksum)?;
        let destination = self.download_path(name, version)?;
        ensure!(!destination.exists(), "Fixture version already published");
        fs::create_dir_all(destination.parent().unwrap())?;
        fs::write(destination, bytes)?;
        let mut records = self.records(name)?;
        ensure!(
            !records.iter().any(|entry| entry["vers"] == version),
            "Duplicate index version"
        );
        records.push(entry);
        self.write_records(name, &records)?;
        self.commit(&format!("fixture package {name} {version}"))?;
        println!("Local Cargo package {name} {version} sha256={checksum}");
        Ok(checksum)
    }

    pub(super) fn yank(&self, name: &str, version: &str) -> Result<()> {
        let mut records = self.records(name)?;
        let entry = records
            .iter_mut()
            .find(|r| r["vers"] == version)
            .context("Missing fixture version")?;
        ensure!(entry["yanked"] == false, "Fixture version already yanked");
        entry["yanked"] = json!(true);
        self.write_records(name, &records)?;
        self.commit(&format!("fixture yank {name} {version}"))
    }

    pub(super) fn corrupt_archive(&self, name: &str, version: &str) -> Result<()> {
        let path = self.download_path(name, version)?;
        let mut bytes = fs::read(&path)?;
        ensure!(!bytes.is_empty(), "Empty fixture package");
        let middle = bytes.len() / 2;
        bytes[middle] ^= 1;
        fs::write(path, bytes)?;
        Ok(())
    }
}

fn archive_manifest(bytes: &[u8], name: &str, version: &str) -> Result<Value> {
    let expected = format!("{name}-{version}/Cargo.toml");
    let mut archive = tar::Archive::new(GzDecoder::new(bytes));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path()?.as_ref() == Path::new(&expected) {
            let mut manifest = String::new();
            entry.read_to_string(&mut manifest)?;
            return Ok(toml::from_str(&manifest)?);
        }
    }
    anyhow::bail!("Cargo archive has no normalized manifest")
}

fn dependency_entries(
    table: &Table,
    target: Option<&str>,
    registry: &str,
    deps: &mut Vec<Json>,
) -> Result<()> {
    for (section, kind) in [
        ("dependencies", "normal"),
        ("dev-dependencies", "dev"),
        ("build-dependencies", "build"),
    ] {
        let Some(entries) = table.get(section).and_then(Value::as_table) else {
            continue;
        };
        for (name, value) in entries {
            let table = value
                .as_table()
                .context("Cargo normalized dependency is not a table")?;
            ensure!(
                !table.contains_key("path")
                    && !table.contains_key("git")
                    && !table.contains_key("workspace"),
                "Archive includes unresolved dependency {name}"
            );
            let version = table
                .get("version")
                .and_then(Value::as_str)
                .context("Missing archive dependency version")?;
            let source = table
                .get("registry-index")
                .and_then(Value::as_str)
                .unwrap_or(CRATES_IO);
            let mut entry = json!({
                "name": name, "req": version, "features": table.get("features").cloned().unwrap_or(Value::Array(vec![])),
                "optional": table.get("optional").and_then(Value::as_bool).unwrap_or(false),
                "default_features": table.get("default-features").and_then(Value::as_bool).unwrap_or(true),
                "target": target, "kind": kind,
                "registry": if source.trim_end_matches('/') == registry.trim_end_matches('/') { None } else { Some(source) }
            });
            if let Some(package) = table.get("package").and_then(Value::as_str) {
                entry["package"] = json!(package);
            }
            deps.push(entry);
        }
    }
    Ok(())
}

fn index_record(manifest: &Value, registry: &str, checksum: &str) -> Result<Json> {
    let table = manifest.as_table().context("Invalid normalized manifest")?;
    let mut deps = Vec::new();
    dependency_entries(table, None, registry, &mut deps)?;
    if let Some(targets) = table.get("target").and_then(Value::as_table) {
        for (target, table) in targets {
            dependency_entries(
                table
                    .as_table()
                    .context("Invalid target dependency table")?,
                Some(target),
                registry,
                &mut deps,
            )?;
        }
    }
    Ok(json!({
        "name": manifest["package"]["name"], "vers": manifest["package"]["version"],
        "deps": deps, "cksum": checksum, "features": {},
        "features2": manifest.get("features").cloned().unwrap_or(Value::Table(Table::new())),
        "yanked": false, "links": manifest["package"].get("links"),
        "rust_version": manifest["package"].get("rust-version"), "v": 2
    }))
}

fn inherited(value: &Value) -> bool {
    value.get("workspace").and_then(Value::as_bool) == Some(true)
}

fn dependency_table(value: Value) -> Result<Table> {
    match value {
        Value::String(version) => Ok(Table::from_iter([(
            "version".into(),
            Value::String(version),
        )])),
        Value::Table(table) => Ok(table),
        _ => anyhow::bail!("Invalid dependency specification"),
    }
}

fn materialize_dependencies(
    table: &mut Table,
    workspace: &Value,
    versions: &BTreeMap<String, String>,
) -> Result<()> {
    for section in ["dependencies", "build-dependencies", "dev-dependencies"] {
        let Some(deps) = table.get_mut(section).and_then(Value::as_table_mut) else {
            continue;
        };
        for (name, value) in deps {
            let mut spec = dependency_table(value.clone())?;
            if inherited(value) {
                let base = workspace["workspace"]["dependencies"]
                    .get(name)
                    .with_context(|| format!("Missing workspace dependency {name}"))?;
                let mut resolved = dependency_table(base.clone())?;
                spec.remove("workspace");
                for (key, item) in spec {
                    if key == "features" {
                        let mut combined = resolved
                            .remove("features")
                            .unwrap_or(Value::Array(vec![]))
                            .as_array()
                            .context("Invalid workspace features")?
                            .clone();
                        for f in item.as_array().context("Invalid inherited feature list")? {
                            if !combined.contains(f) {
                                combined.push(f.clone());
                            }
                        }
                        resolved.insert(key, Value::Array(combined));
                    } else {
                        resolved.insert(key, item);
                    }
                }
                spec = resolved;
            }
            let package = spec.get("package").and_then(Value::as_str).unwrap_or(name);
            if let Some(version) = versions.get(package) {
                spec.remove("path");
                spec.insert("version".into(), Value::String(format!("={version}")));
                spec.insert("registry".into(), Value::String(REGISTRY.into()));
            } else {
                ensure!(
                    !spec.contains_key("path")
                        && !spec.contains_key("git")
                        && !spec.contains_key("registry"),
                    "Unexpected external source in fixture dependency {name}"
                );
            }
            *value = Value::Table(spec);
        }
    }
    Ok(())
}

fn normalize(
    workspace: &Value,
    mut manifest: Value,
    version: &str,
    versions: &BTreeMap<String, String>,
) -> Result<String> {
    let root = manifest
        .as_table_mut()
        .context("Invalid source Cargo manifest")?;
    let package = root
        .get_mut("package")
        .and_then(Value::as_table_mut)
        .context("Missing package metadata")?;
    for (key, value) in package.iter_mut() {
        if inherited(value) {
            *value = workspace["workspace"]["package"]
                .get(key)
                .with_context(|| format!("Missing workspace package field {key}"))?
                .clone();
        }
    }
    package.insert("version".into(), Value::String(version.into()));
    package.insert(
        "publish".into(),
        Value::Array(vec![Value::String(REGISTRY.into())]),
    );
    if root.get("lints").is_some_and(inherited) {
        root.insert("lints".into(), workspace["workspace"]["lints"].clone());
    }
    root.insert("workspace".into(), Value::Table(Table::new()));
    materialize_dependencies(root, workspace, versions)?;
    if let Some(targets) = root.get_mut("target").and_then(Value::as_table_mut) {
        for (_, target) in targets {
            materialize_dependencies(
                target.as_table_mut().context("Invalid target table")?,
                workspace,
                versions,
            )?;
        }
    }
    Ok(toml::to_string_pretty(&manifest)?)
}

fn copy_source(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if [".git", ".cargo", "target", "Cargo.lock"]
            .iter()
            .any(|skip| name == *skip)
        {
            continue;
        }
        let path = target.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_source(&entry.path(), &path)?;
        } else {
            ensure!(
                kind.is_file(),
                "Fixture crate contains unsupported source entry"
            );
            fs::copy(entry.path(), path)?;
        }
    }
    Ok(())
}

pub(super) fn stage_source(
    workspace: &Value,
    source: &Path,
    stage: &Path,
    version: &str,
    versions: &BTreeMap<String, String>,
    lock: &Path,
) -> Result<()> {
    let manifest = toml::from_str(&fs::read_to_string(source.join("Cargo.toml"))?)?;
    copy_source(source, stage)?;
    fs::write(
        stage.join("Cargo.toml"),
        normalize(workspace, manifest, version, versions)?,
    )?;
    fs::copy(lock, stage.join("Cargo.lock"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn materialized_package_is_registry_only_and_keeps_features() {
        let workspace = toml::from_str("[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace.dependencies]\nlocal = { path = \"crates/local\", default-features = false, features = [\"base\"] }\n").unwrap();
        let manifest = toml::from_str("[package]\nname=\"example\"\nversion.workspace=true\nedition.workspace=true\n[dependencies]\nlocal={workspace=true, features=[\"extra\"]}\n").unwrap();
        let normalized: Value = toml::from_str(
            &normalize(
                &workspace,
                manifest,
                "0.1.1",
                &BTreeMap::from([("local".into(), "0.1.0".into())]),
            )
            .unwrap(),
        )
        .unwrap();
        let dep = &normalized["dependencies"]["local"];
        assert!(dep.get("path").is_none());
        assert_eq!(dep["registry"].as_str(), Some(REGISTRY));
        assert_eq!(dep["version"].as_str(), Some("=0.1.0"));
        assert_eq!(dep["features"].as_array().unwrap().len(), 2);
        assert_eq!(dep["default-features"].as_bool(), Some(false));
    }
}
