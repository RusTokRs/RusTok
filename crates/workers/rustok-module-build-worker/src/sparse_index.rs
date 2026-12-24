//! Derive the pinned Cargo's sparse index entries from checksum-verified
//! published manifests. Provider index bytes are not execution inputs.
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use toml::Value;

use crate::{offline_cache::CacheError, policy::LockedPackageId};

type Table = toml::map::Map<String, Value>;

const MAX_INDEX_BYTES: usize = 32 * 1024 * 1024;
const MAX_DEPENDENCIES: usize = 32_768;
const MAX_FEATURE_ITEMS: usize = 32_768;
const MAX_TEXT_BYTES: usize = 512;
const MAX_TARGET_BYTES: usize = 8 * 1024;

// Cargo's current sparse cache encoding: cache version 3, index schema version
// 2 (u32 little endian), NUL-terminated revision, then version/JSON pairs.
// This is a private offline cache, not a remote HTTP ETag or registry mirror.
const CACHE_HEADER: &[u8] = b"\x03\x02\x00\x00\x00etag: \"rustok-locked\"\0";

#[derive(Debug, Serialize)]
pub(crate) struct IndexRecord {
    name: String,
    vers: String,
    deps: Vec<IndexDependency>,
    cksum: String,
    features: BTreeMap<String, Vec<String>>,
    features2: BTreeMap<String, Vec<String>>,
    // All versions are already admitted by the immutable lock. Mark every
    // synthetic entry yanked so it cannot authorize a new resolution; do
    // not claim the live registry's mutable suspension/publication state.
    yanked: bool,
    links: Option<String>,
    rust_version: Option<String>,
    v: u32,
}

#[derive(Debug, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct IndexDependency {
    name: String,
    req: String,
    features: Vec<String>,
    optional: bool,
    default_features: bool,
    target: Option<String>,
    kind: &'static str,
    // In this profile every dependency comes from the same crates.io source.
    // Explicit alternative registry metadata cannot be represented.
    package: Option<String>,
}

impl IndexRecord {
    pub(crate) fn from_manifest(
        manifest: &Value,
        package: &LockedPackageId,
        checksum: &str,
    ) -> Result<Self, CacheError> {
        let table = manifest.as_table().ok_or(CacheError::Unverified)?;
        let package_table = table
            .get("package")
            .and_then(Value::as_table)
            .ok_or(CacheError::Unverified)?;
        if string(package_table.get("name").ok_or(CacheError::Unverified)?)? != package.name
            || string(package_table.get("version").ok_or(CacheError::Unverified)?)?
                != package.version
            || checksum.len() != 64
            || !checksum
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(CacheError::Unverified);
        }

        let mut deps = Vec::new();
        collect_dependencies(table, None, &mut deps)?;
        if let Some(targets) = table.get("target") {
            for (target, value) in targets.as_table().ok_or(CacheError::Unverified)? {
                if target.is_empty()
                    || target.len() > MAX_TARGET_BYTES
                    || target.chars().any(char::is_control)
                {
                    return Err(CacheError::Unverified);
                }
                collect_dependencies(
                    value.as_table().ok_or(CacheError::Unverified)?,
                    Some(target),
                    &mut deps,
                )?;
            }
        }
        deps.sort_unstable();
        // Repeated (aliased name, target, kind) records are ambiguous to the
        // resolver even if all remaining fields are equal.
        let mut unique = BTreeSet::new();
        for dep in &deps {
            let target_key = dep.target.as_deref().map(target_key);
            if !unique.insert((dep.name.clone(), target_key, dep.kind)) {
                return Err(CacheError::Unverified);
            }
        }

        let mut features = BTreeMap::new();
        let mut features2 = BTreeMap::new();
        let mut feature_items = 0_usize;
        if let Some(value) = table.get("features") {
            for (name, value) in value.as_table().ok_or(CacheError::Unverified)? {
                validate_text(name)?;
                let values = strings(value)?;
                feature_items = feature_items
                    .checked_add(1 + values.len())
                    .ok_or(CacheError::ResourceLimit)?;
                if feature_items > MAX_FEATURE_ITEMS {
                    return Err(CacheError::ResourceLimit);
                }
                if values
                    .iter()
                    .any(|value| value.starts_with("dep:") || value.contains("?/"))
                {
                    features2.insert(name.clone(), values);
                } else {
                    features.insert(name.clone(), values);
                }
            }
        }

        let links = package_table
            .get("links")
            .map(string)
            .transpose()?
            .map(str::to_owned);
        if package_table.contains_key("rust_version") {
            return Err(CacheError::Unverified);
        }
        let rust_version = package_table
            .get("rust-version")
            .map(string)
            .transpose()?
            .map(str::to_owned);
        if let Some(version) = &rust_version {
            // Cargo's MSRV accepts a partial numeric version, not a range or
            // registry-provided version selector.
            let parts = version.split('.').collect::<Vec<_>>();
            if parts.is_empty()
                || parts.len() > 3
                || parts
                    .iter()
                    .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
                || semver::VersionReq::parse(version).is_err()
            {
                return Err(CacheError::Unverified);
            }
        }
        Ok(Self {
            name: package.name.clone(),
            vers: package.version.clone(),
            deps,
            cksum: checksum.to_owned(),
            features,
            features2,
            yanked: true,
            links,
            rust_version,
            v: 2,
        })
    }
}

fn collect_dependencies(
    table: &Table,
    target: Option<&str>,
    deps: &mut Vec<IndexDependency>,
) -> Result<(), CacheError> {
    for (key, alias, kind) in [
        ("dependencies", "dependencies", "normal"),
        ("dev-dependencies", "dev_dependencies", "dev"),
        ("build-dependencies", "build_dependencies", "build"),
    ] {
        let Some(value) = one_field(table, key, alias)? else {
            continue;
        };
        for (name, dependency) in value.as_table().ok_or(CacheError::Unverified)? {
            if deps.len() >= MAX_DEPENDENCIES {
                return Err(CacheError::ResourceLimit);
            }
            validate_name(name)?;
            let (req, features, optional, default_features, package) = match dependency {
                Value::String(req) => (req.as_str(), Vec::new(), false, true, None),
                Value::Table(fields) => {
                    // Do not silently drop new semantics, workspace inheritance,
                    // artifact/public deps or source replacement.
                    for field in fields.keys() {
                        if !matches!(
                            field.as_str(),
                            "version"
                                | "features"
                                | "optional"
                                | "default-features"
                                | "default_features"
                                | "package"
                                | "registry"
                                | "registry-index"
                                | "registry_index"
                        ) {
                            return Err(CacheError::Unverified);
                        }
                    }
                    let registry = fields.get("registry");
                    let registry_index = one_field(fields, "registry-index", "registry_index")?;
                    if registry.is_some() && registry_index.is_some() {
                        return Err(CacheError::Unverified);
                    }
                    if let Some(registry) = registry
                        && string(registry)? != "crates-io"
                    {
                        return Err(CacheError::Unverified);
                    }
                    if let Some(index) = registry_index
                        && !matches!(
                            string(index)?,
                            "https://github.com/rust-lang/crates.io-index"
                                | "sparse+https://index.crates.io/"
                        )
                    {
                        return Err(CacheError::Unverified);
                    }
                    let req = string(fields.get("version").ok_or(CacheError::Unverified)?)?;
                    let features = fields
                        .get("features")
                        .map(strings)
                        .transpose()?
                        .unwrap_or_default();
                    let optional = boolean(fields.get("optional"), false)?;
                    let default_features = boolean(
                        one_field(fields, "default-features", "default_features")?,
                        true,
                    )?;
                    let package = fields
                        .get("package")
                        .map(string)
                        .transpose()?
                        .map(str::to_owned);
                    if let Some(package) = &package {
                        validate_name(package)?;
                    }
                    (req, features, optional, default_features, package)
                }
                _ => return Err(CacheError::Unverified),
            };
            validate_text(req)?;
            let req = semver::VersionReq::parse(req)
                .map_err(|_| CacheError::Unverified)?
                .to_string();
            deps.push(IndexDependency {
                name: name.clone(),
                req,
                features,
                optional,
                default_features,
                target: target.map(str::to_owned),
                kind,
                package,
            });
        }
    }
    Ok(())
}

/// Cargo ignores whitespace between legal cfg tokens. Only use that
/// equivalence to reject duplicate declarations; keep the original
/// authenticated predicate in the emitted record for Cargo to parse.
fn target_key(text: &str) -> String {
    if !text
        .trim_start()
        .strip_prefix("cfg")
        .is_some_and(|rest| rest.trim_start().starts_with('('))
    {
        return text.to_owned();
    }
    let mut quoted = false;
    let mut escape = false;
    let mut normalized = String::new();
    for ch in text.chars() {
        if quoted {
            normalized.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                quoted = false;
            }
        } else if ch == '"' {
            quoted = true;
            normalized.push(ch);
        } else if !ch.is_ascii_whitespace() {
            normalized.push(ch);
        }
    }
    normalized
}

fn one_field<'a>(
    table: &'a Table,
    canonical: &str,
    alias: &str,
) -> Result<Option<&'a Value>, CacheError> {
    if canonical == alias {
        return Ok(table.get(canonical));
    }
    match (table.get(canonical), table.get(alias)) {
        (Some(_), Some(_)) => Err(CacheError::Unverified),
        (value @ Some(_), None) | (None, value) => Ok(value),
    }
}

fn boolean(value: Option<&Value>, default: bool) -> Result<bool, CacheError> {
    value
        .map(|value| value.as_bool().ok_or(CacheError::Unverified))
        .transpose()
        .map(|value| value.unwrap_or(default))
}

fn strings(value: &Value) -> Result<Vec<String>, CacheError> {
    let values = value.as_array().ok_or(CacheError::Unverified)?;
    if values.len() > MAX_FEATURE_ITEMS {
        return Err(CacheError::ResourceLimit);
    }
    values
        .iter()
        .map(|value| string(value).map(str::to_owned))
        .collect()
}

fn string(value: &Value) -> Result<&str, CacheError> {
    let value = value.as_str().ok_or(CacheError::Unverified)?;
    validate_text(value)?;
    Ok(value)
}

fn validate_text(value: &str) -> Result<(), CacheError> {
    if value.is_empty() || value.len() > MAX_TEXT_BYTES || value.chars().any(char::is_control) {
        return Err(CacheError::Unverified);
    }
    Ok(())
}

fn validate_name(value: &str) -> Result<(), CacheError> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(CacheError::Unverified);
    }
    Ok(())
}

pub(crate) struct SparseCacheBuilder {
    bytes: Vec<u8>,
    versions: BTreeSet<semver::Version>,
    name: Option<String>,
}

impl SparseCacheBuilder {
    pub(crate) fn new() -> Self {
        Self {
            bytes: CACHE_HEADER.to_vec(),
            versions: BTreeSet::new(),
            name: None,
        }
    }

    pub(crate) fn push(&mut self, record: &IndexRecord) -> Result<(), CacheError> {
        if let Some(name) = &self.name
            && name != &record.name
        {
            // The crates.io lowercased index key cannot identify two spellings.
            return Err(CacheError::Unverified);
        }
        self.name = Some(record.name.clone());
        let mut version =
            semver::Version::parse(&record.vers).map_err(|_| CacheError::Unverified)?;
        version.build = semver::BuildMetadata::EMPTY;
        if !self.versions.insert(version) {
            return Err(CacheError::Unverified);
        }
        let json = serde_json::to_vec(record).map_err(|_| CacheError::Unverified)?;
        let length = self
            .bytes
            .len()
            .checked_add(record.vers.len())
            .and_then(|n| n.checked_add(json.len()))
            .and_then(|n| n.checked_add(2))
            .ok_or(CacheError::ResourceLimit)?;
        if length > MAX_INDEX_BYTES {
            return Err(CacheError::ResourceLimit);
        }
        self.bytes.extend_from_slice(record.vers.as_bytes());
        self.bytes.push(0);
        self.bytes.extend_from_slice(&json);
        self.bytes.push(0);
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<Vec<u8>, CacheError> {
        if self.versions.is_empty() {
            return Err(CacheError::Unverified);
        }
        Ok(self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(name: &str, version: &str) -> LockedPackageId {
        LockedPackageId {
            name: name.into(),
            version: version.into(),
            source: Some("registry+https://github.com/rust-lang/crates.io-index".into()),
        }
    }

    #[test]
    fn derive_renamed_optional_weak_target_and_legacy_dependencies() {
        let manifest: Value = toml::from_str(
            r#"
[package]
name = "middle"
version = "1.0.0"
rust-version = "1.93"

[features]
default = []
enable = ["dep:renamed", "renamed?/extra"]
plain = ["renamed/extra"]

[dependencies.renamed]
package = "leaf"
version = "1.0"
optional = true
default-features = false
features = ["one"]

[target.'cfg(unix)'.dev_dependencies]
other = { version = "2", default_features = false }

[build-dependencies]
build_helper = "3"
"#,
        )
        .unwrap();
        let record =
            IndexRecord::from_manifest(&manifest, &identity("middle", "1.0.0"), &"a".repeat(64))
                .unwrap();
        assert_eq!(
            record.features2["enable"],
            ["dep:renamed", "renamed?/extra"]
        );
        assert_eq!(record.features["plain"], ["renamed/extra"]);
        let renamed = record
            .deps
            .iter()
            .find(|dep| dep.name == "renamed")
            .unwrap();
        assert_eq!(renamed.package.as_deref(), Some("leaf"));
        assert_eq!(renamed.req, "^1.0");
        assert!(renamed.optional && !renamed.default_features);
        assert_eq!(renamed.features, ["one"]);
        let dev = record.deps.iter().find(|dep| dep.name == "other").unwrap();
        assert_eq!(dev.kind, "dev");
        assert_eq!(dev.target.as_deref(), Some("cfg(unix)"));
        assert!(!dev.default_features);
        assert_eq!(
            record
                .deps
                .iter()
                .find(|dep| dep.name == "build_helper")
                .unwrap()
                .kind,
            "build"
        );
        let mut builder = SparseCacheBuilder::new();
        builder.push(&record).unwrap();
        assert!(builder.push(&record).is_err());
        let bytes = builder.finish().unwrap();
        assert!(bytes.starts_with(CACHE_HEADER));
        assert!(bytes.ends_with(&[0]));
    }

    #[test]
    fn unsupported_semantic_fields_and_ambiguous_spellings_fail_closed() {
        for declaration in [
            r#"dep = { version = "1", workspace = true }"#,
            r#"dep = { version = "1", artifact = "bin" }"#,
            r#"dep = { version = "1", default-features = true, default_features = false }"#,
            r#"dep = { version = "1", registry = "other-registry" }"#,
        ] {
            let manifest: Value = toml::from_str(&format!(
                "[package]\nname='middle'\nversion='1.0.0'\n[dependencies]\n{declaration}\n"
            ))
            .unwrap();
            assert!(
                IndexRecord::from_manifest(
                    &manifest,
                    &identity("middle", "1.0.0"),
                    &"a".repeat(64)
                )
                .is_err()
            );
        }
    }

    #[test]
    fn equivalent_cfg_spellings_cannot_create_ambiguous_dependency_rows() {
        let manifest: Value = toml::from_str(
            r#"
[package]
name = "middle"
version = "1.0.0"
[target.'cfg(target_os="linux")'.dependencies]
leaf = "1"
[target.'cfg(target_os = "linux")'.dependencies]
leaf = "2"
"#,
        )
        .unwrap();
        assert!(
            IndexRecord::from_manifest(&manifest, &identity("middle", "1.0.0"), &"a".repeat(64))
                .is_err()
        );
    }

    /// Compare our derived semantics, not synthetic publication state or
    /// legacy encoding splits, against real registry records in a local cache.
    #[test]
    #[ignore = "requires a prewarmed crates.io sparse registry corpus"]
    fn generated_records_match_real_registry_manifest_semantics() {
        use sha2::{Digest, Sha256};
        use std::{fs, io::Read, path::PathBuf};
        let home = PathBuf::from(std::env::var("RUSTOK_TEST_CARGO_HOME").unwrap());
        let index = home.join("registry/index/index.crates.io-1949cf8c6b5b557f/.cache");
        let archives = home.join("registry/cache/index.crates.io-1949cf8c6b5b557f");
        let mut count = 0;
        for entry in fs::read_dir(archives).unwrap() {
            let entry = entry.unwrap();
            if !entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "crate")
            {
                continue;
            }
            let bytes = fs::read(entry.path()).unwrap();
            let checksum = hex::encode(Sha256::digest(&bytes));
            let mut archive =
                tar::Archive::new(flate2::read::MultiGzDecoder::new(bytes.as_slice()));
            let mut manifest = None;
            for item in archive.entries().unwrap() {
                let mut item = item.unwrap();
                let path = item.path().unwrap();
                if path.components().count() == 2
                    && path.file_name().is_some_and(|name| name == "Cargo.toml")
                {
                    let mut text = String::new();
                    (&mut item)
                        .take(1024 * 1024 + 1)
                        .read_to_string(&mut text)
                        .unwrap();
                    assert!(text.len() <= 1024 * 1024);
                    manifest = Some(toml::from_str::<Value>(&text).unwrap());
                    break;
                }
            }
            let manifest = manifest.unwrap();
            let package = manifest.get("package").and_then(Value::as_table).unwrap();
            let name = package["name"].as_str().unwrap();
            let version = package["version"].as_str().unwrap();
            let lower = name.to_ascii_lowercase();
            let path = match lower.len() {
                1 => format!("1/{lower}"),
                2 => format!("2/{lower}"),
                3 => format!("3/{}/{lower}", &lower[..1]),
                _ => format!("{}/{}/{lower}", &lower[..2], &lower[2..4]),
            };
            let file = fs::read(index.join(path)).unwrap();
            assert_eq!(&file[..5], &CACHE_HEADER[..5]);
            let mut parts = file[5..].split(|byte| *byte == 0);
            parts.next().unwrap();
            let mut expected = None;
            while let Some(candidate) = parts.next() {
                if candidate.is_empty() {
                    break;
                }
                let data = parts.next().unwrap();
                if candidate == version.as_bytes() {
                    expected = Some(serde_json::from_slice::<serde_json::Value>(data).unwrap());
                    break;
                }
            }
            let expected = expected.unwrap();
            let record = IndexRecord::from_manifest(&manifest, &identity(name, version), &checksum)
                .unwrap_or_else(|error| panic!("{name} {version}: {error}"));
            let derived = serde_json::to_value(record).unwrap();
            assert_eq!(
                resolution_semantics(derived),
                resolution_semantics(expected),
                "{name} {version}"
            );
            count += 1;
        }
        assert!(count >= 10, "non-vacuous real corpus");
        tracing::info!(
            count,
            "Verified exact resolution semantics for cached crate versions"
        );
    }

    fn target_semantics(target: &serde_json::Value) -> serde_json::Value {
        target
            .as_str()
            .map(|text| serde_json::Value::String(target_key(text)))
            .unwrap_or_else(|| target.clone())
    }

    #[test]
    fn target_parity_normalization_preserves_quoted_values() {
        use serde_json::json;
        assert_eq!(
            target_semantics(&json!(r#"cfg(target_arch = "wasm32")"#)),
            target_semantics(&json!(r#"cfg(target_arch="wasm32")"#))
        );
        assert_ne!(
            target_semantics(&json!(r#"cfg(foo="a b")"#)),
            target_semantics(&json!(r#"cfg(foo="ab")"#))
        );
    }

    fn resolution_semantics(value: serde_json::Value) -> serde_json::Value {
        use serde_json::{Value as Json, json};
        let mut features = BTreeMap::<String, Vec<String>>::new();
        for key in ["features", "features2"] {
            if let Some(map) = value.get(key).and_then(Json::as_object) {
                for (name, values) in map {
                    features.entry(name.clone()).or_default().extend(
                        values
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| v.as_str().unwrap().to_owned()),
                    );
                }
            }
        }
        for values in features.values_mut() {
            values.sort_unstable();
            values.dedup();
        }
        let mut deps = value["deps"].as_array().unwrap().iter().map(|dep| {
            let mut features = dep["features"].as_array().unwrap().to_vec();
            features.sort_unstable_by(|a,b| a.as_str().cmp(&b.as_str()));
            features.dedup();
            json!({
                "name":dep["name"],"req":semver::VersionReq::parse(dep["req"].as_str().unwrap()).unwrap().to_string(),
                "features":features,"optional":dep["optional"],"default_features":dep["default_features"],
                "target":target_semantics(&dep["target"]),"kind":dep["kind"].as_str().unwrap_or("normal"),"package":dep["package"],"registry":dep["registry"]
            })
        }).collect::<Vec<_>>();
        deps.sort_unstable_by_key(|v| v.to_string());
        json!({"name":value["name"],"vers":value["vers"],"cksum":value["cksum"],"deps":deps,"features":features,"links":value["links"],"rust_version":value["rust_version"]})
    }
}
