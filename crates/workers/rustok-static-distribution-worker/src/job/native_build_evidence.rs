//! Evidence from the actual selected offline Cargo build, never a successful
//! test assertion or a claim that every dependency was linked at runtime.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use serde::{Deserialize, Serialize};

use super::{
    MAX_CARGO_LOCK_BYTES, StaticDistributionJobError, WORKSPACE_LOCK_FILE, digest_bytes,
    read_bounded_regular,
};

pub(super) const MAX_CARGO_TRANSCRIPT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct CompiledPackage {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) source: String,
    pub(crate) checksum: Option<String>,
    pub(crate) features: BTreeSet<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct NativeBuildObservation {
    pub(crate) cargo_args: Vec<String>,
    pub(crate) transcript_digest: String,
    pub(crate) packages: Vec<CompiledPackage>,
}

#[derive(Deserialize)]
struct CargoMessage {
    reason: String,
    package_id: Option<String>,
    manifest_path: Option<String>,
    target: Option<CargoTarget>,
    features: Option<Vec<String>>,
    executable: Option<String>,
    success: Option<bool>,
}

#[derive(Deserialize)]
struct CargoTarget {
    name: String,
    kind: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct LockedIdentity {
    name: String,
    version: String,
    source: String,
}

fn rejected() -> StaticDistributionJobError {
    StaticDistributionJobError::InvalidInput(
        "native Cargo build evidence differs from the reviewed build".into(),
    )
}

fn text_field<'a>(
    package: &'a toml::Table,
    field: &str,
) -> Result<&'a str, StaticDistributionJobError> {
    package
        .get(field)
        .and_then(toml::Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(rejected)
}

fn is_hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn lock_inventory(
    bytes: &[u8],
) -> Result<BTreeMap<LockedIdentity, Option<String>>, StaticDistributionJobError> {
    let lock = std::str::from_utf8(bytes)
        .map_err(|_| rejected())?
        .parse::<toml::Table>()
        .map_err(|_| rejected())?;
    let packages = lock
        .get("package")
        .and_then(toml::Value::as_array)
        .ok_or_else(rejected)?;
    let mut locked = BTreeMap::new();
    for package in packages {
        let package = package.as_table().ok_or_else(rejected)?;
        let source = package
            .get("source")
            .and_then(toml::Value::as_str)
            .unwrap_or("workspace");
        let checksum = package.get("checksum").and_then(toml::Value::as_str);
        let key = LockedIdentity {
            name: text_field(package, "name")?.into(),
            version: text_field(package, "version")?.into(),
            source: source.into(),
        };
        if locked.insert(key, checksum.map(str::to_owned)).is_some() {
            // Cargo cannot distinguish two identical identities by a checksum.
            return Err(rejected());
        }
    }
    Ok(locked)
}

fn package_identity(
    workspace: &Path,
    package_id: &str,
    manifest_path: &str,
) -> Result<LockedIdentity, StaticDistributionJobError> {
    let (source, fragment) = package_id.rsplit_once('#').ok_or_else(rejected)?;
    if let Some(_path) = source.strip_prefix("path+file://") {
        // Workspace package IDs may omit the name; resolve it from the
        // admitted local package manifest, not a target's display name.
        let path = Path::new(manifest_path)
            .canonicalize()
            .map_err(super::io_error)?;
        if !path.starts_with(workspace)
            || path.file_name().and_then(|n| n.to_str()) != Some("Cargo.toml")
        {
            return Err(rejected());
        }
        let manifest = read_bounded_regular(&path, 1024 * 1024)?;
        let manifest = std::str::from_utf8(&manifest)
            .map_err(|_| rejected())?
            .parse::<toml::Table>()
            .map_err(|_| rejected())?;
        let name = text_field(
            manifest
                .get("package")
                .and_then(toml::Value::as_table)
                .ok_or_else(rejected)?,
            "name",
        )?;
        let version = if let Some((declared, version)) = fragment.rsplit_once('@') {
            if declared != name {
                return Err(rejected());
            }
            version
        } else {
            fragment
        };
        return Ok(LockedIdentity {
            name: name.into(),
            version: version.into(),
            source: "workspace".into(),
        });
    }
    // The current reviewed native source uses registry or workspace inputs.
    // Do not silently drop git revisions or guess an opaque Cargo package ID.
    if !source.starts_with("registry+https://") || source.contains(['@', '?', '#']) {
        return Err(rejected());
    }
    let (name, version) = fragment.rsplit_once('@').ok_or_else(rejected)?;
    Ok(LockedIdentity {
        name: name.into(),
        version: version.into(),
        source: source.into(),
    })
}

pub(super) fn observe_build(
    workspace: &Path,
    binary: &Path,
    features: &[String],
    cargo_args: Vec<String>,
    lock_digest: &str,
    transcript: &[u8],
) -> Result<NativeBuildObservation, StaticDistributionJobError> {
    if transcript.is_empty() || transcript.len() as u64 > MAX_CARGO_TRANSCRIPT_BYTES {
        return Err(rejected());
    }
    let workspace = workspace.canonicalize().map_err(super::io_error)?;
    let binary = binary.canonicalize().map_err(super::io_error)?;
    let lock = read_bounded_regular(&workspace.join(WORKSPACE_LOCK_FILE), MAX_CARGO_LOCK_BYTES)?;
    if digest_bytes(&lock) != lock_digest {
        return Err(rejected());
    }
    let locked = lock_inventory(&lock)?;
    let requested: BTreeSet<_> = features.iter().cloned().collect();
    let mut compiled = BTreeMap::<LockedIdentity, BTreeSet<String>>::new();
    let mut root = false;
    let mut finished = false;
    for line in transcript
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let message: CargoMessage = serde_json::from_slice(line).map_err(|_| rejected())?;
        if finished {
            return Err(rejected());
        }
        match message.reason.as_str() {
            "compiler-artifact" => {
                let package = package_identity(
                    &workspace,
                    message.package_id.as_deref().ok_or_else(rejected)?,
                    message.manifest_path.as_deref().ok_or_else(rejected)?,
                )?;
                let checksum = locked.get(&package).ok_or_else(rejected)?;
                if package.source != "workspace"
                    && !checksum.as_ref().is_some_and(|s| is_hex_digest(s))
                {
                    return Err(rejected());
                }
                let features = message
                    .features
                    .ok_or_else(rejected)?
                    .into_iter()
                    .collect::<BTreeSet<_>>();
                let target = message.target.ok_or_else(rejected)?;
                if target.name == "rustok-server" && target.kind.iter().any(|k| k == "bin") {
                    if root
                        || package.name != "rustok-server"
                        || package.source != "workspace"
                        || !requested.is_subset(&features)
                        || features.contains("default")
                        || Path::new(message.executable.as_deref().ok_or_else(rejected)?)
                            .canonicalize()
                            .map_err(super::io_error)?
                            != binary
                    {
                        return Err(rejected());
                    }
                    root = true;
                }
                compiled.entry(package).or_default().extend(features);
            }
            "build-finished" => {
                if message.success != Some(true) {
                    return Err(rejected());
                }
                finished = true;
            }
            "compiler-message" | "build-script-executed" => {}
            _ => return Err(rejected()),
        }
    }
    if !root || !finished || compiled.is_empty() {
        return Err(rejected());
    }
    let packages = compiled
        .into_iter()
        .map(|(key, features)| {
            let checksum = locked.get(&key).cloned().flatten();
            CompiledPackage {
                name: key.name,
                version: key.version,
                source: key.source,
                checksum,
                features,
            }
        })
        .collect();
    Ok(NativeBuildObservation {
        cargo_args,
        transcript_digest: digest_bytes(transcript),
        packages,
    })
}
