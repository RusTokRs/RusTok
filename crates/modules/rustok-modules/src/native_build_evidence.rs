//! Reference to a signed native build-evidence referrer. The signature of the
//! server and the signature of its evidence are distinct OCI subjects. Neither
//! reference is a release admission or a claim that deployment tests passed.

use crate::{NativeServerPublicationError, OciArtifactReference};
use serde::{Deserialize, Serialize};

pub const NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE: &str =
    "application/vnd.rustok.native-server.build-evidence+json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerBuildEvidenceReference {
    pub artifact: OciArtifactReference,
    pub signature: OciArtifactReference,
}

impl NativeServerBuildEvidenceReference {
    /// Check transport coordinates only. A release verifier must still hash
    /// the actual evidence referrer, verify its signature under policy and
    /// check its contents against the independently verified server receipt.
    pub fn validate_for(
        &self,
        server: &OciArtifactReference,
        server_signature: &OciArtifactReference,
    ) -> Result<(), NativeServerPublicationError> {
        let all = [server, server_signature, &self.artifact, &self.signature];
        for (index, reference) in all.iter().enumerate() {
            if reference.validate().is_err()
                || reference.registry != server.registry
                || reference.repository != server.repository
                || all[..index]
                    .iter()
                    .any(|prior| prior.digest == reference.digest)
            {
                return Err(NativeServerPublicationError::InvalidCommand);
            }
        }
        Ok(())
    }
}

/// Parse the exact server-attached artifact descriptor. A valid descriptor
/// alone is not a signature or a proof of the layer's bytes.
pub fn native_server_build_evidence_descriptor(
    server: &OciArtifactReference,
    evidence: &OciArtifactReference,
    server_manifest: &[u8],
    evidence_manifest: &[u8],
) -> Result<crate::NativeServerSignatureDescriptor, NativeServerPublicationError> {
    crate::native_server_signature::native_server_referrer_descriptor(
        server,
        evidence,
        server_manifest,
        evidence_manifest,
        NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
        MAX_NATIVE_SERVER_BUILD_EVIDENCE_BYTES,
    )
}

use crate::{
    NativeServerPublicationReceipt,
    trust::{is_sha256_digest, sha256_digest},
};
use rustok_build::{BuildExecutionPlan, BuildRuntimeMode};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const MAX_NATIVE_SERVER_BUILD_EVIDENCE_BYTES: u64 = 64 * 1024 * 1024;

/// The same fixed, offline command is used to compile and validate evidence.
pub fn native_server_build_cargo_args(
    plan: &BuildExecutionPlan,
    target: &str,
) -> Result<Vec<String>, NativeServerPublicationError> {
    if plan.runtime_mode != BuildRuntimeMode::Full
        || plan.cargo_package != "rustok-server"
        || plan.cargo_profile != "release"
        || !plan.cargo_no_default_features
        || plan.cargo_target.as_deref() != Some(target)
    {
        return Err(NativeServerPublicationError::InvalidCommand);
    }
    let mut args = [
        "build",
        "--locked",
        "--offline",
        "--release",
        "--message-format=json",
        "-p",
        "rustok-server",
        "--bin",
        "rustok-server",
        "--target",
        target,
    ]
    .map(str::to_owned)
    .to_vec();
    rustok_build::execution::append_cargo_selection(&mut args, true, &plan.cargo_features);
    Ok(args)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    contract: String,
    server: OciArtifactReference,
    server_signature: OciArtifactReference,
    sbom: Value,
    provenance: Value,
}

/// Bind signed evidence bytes to the independent server receipt and the
/// owner's exact build plan. This validates identity and evidence shape;
/// it does not decide dependency policy, completeness of runtime tests, or
/// release admission. The caller must separately verify the OCI referrer
/// and its signature with current authority.
pub fn validate_native_server_build_evidence(
    receipt: &NativeServerPublicationReceipt,
    plan: &BuildExecutionPlan,
    bytes: &[u8],
) -> Result<(), NativeServerPublicationError> {
    let rejected = || NativeServerPublicationError::VerificationRejected;
    if bytes.is_empty() || bytes.len() as u64 > MAX_NATIVE_SERVER_BUILD_EVIDENCE_BYTES {
        return Err(rejected());
    }
    receipt.inventory.validate().map_err(|_| rejected())?;
    let doc: Document = serde_json::from_slice(bytes).map_err(|_| rejected())?;
    let identity = &receipt.inventory.identity;
    let server = &receipt.command.artifact;
    let signature = &receipt.command.signature;
    let file = &receipt.inventory.files[0];
    let bare = |digest: &str| digest.strip_prefix("sha256:").map(str::to_owned);
    if doc.contract != "rustok.native-server.build-evidence"
        || doc.server != *server
        || doc.server_signature != *signature
        || doc.sbom["bomFormat"] != "CycloneDX"
        || doc.sbom["specVersion"] != "1.6"
        || doc.sbom["metadata"]["component"]["name"] != "rustok-server"
        || doc.sbom["metadata"]["component"]["bom-ref"] != server.digest
        || doc.sbom["metadata"]["component"]["hashes"]
            != json!([{ "alg": "SHA-256", "content": bare(&file.digest) }])
        || doc.provenance["_type"] != "https://in-toto.io/Statement/v1"
        || doc.provenance["predicateType"] != "https://slsa.dev/provenance/v1"
        || doc.provenance["subject"]
            != json!([
                {"name": server.canonical(), "digest":{"sha256": bare(&server.digest)}},
                {"name": "rustok-server", "digest":{"sha256": bare(&file.digest)}}
            ])
    {
        return Err(rejected());
    }
    let build = &doc.provenance["predicate"]["buildDefinition"];
    let internal = &build["internalParameters"];
    let transcript = internal["compiler_transcript_digest"]
        .as_str()
        .filter(|d| is_sha256_digest(d))
        .ok_or_else(rejected)?;
    if build["buildType"] != "https://rustok.dev/build-types/native-candidate-server"
        || build["externalParameters"]["identity"]
            != serde_json::to_value(identity).map_err(|_| rejected())?
        || build["externalParameters"]["shipped_files"]
            != serde_json::to_value(&receipt.inventory.files).map_err(|_| rejected())?
        || build["externalParameters"]["cargo_args"]
            != json!(native_server_build_cargo_args(plan, &identity.target)?)
        || internal["server_signature"]
            != serde_json::to_value(signature).map_err(|_| rejected())?
        || build["resolvedDependencies"]
            != json!([
                {"uri": "rustok:reviewed-source-cas", "digest": {"sha256": bare(&identity.binding.platform_source_digest)}},
                {"uri": "rustok:reviewed-overlay-cas", "digest": {"sha256": bare(&identity.overlay_digest)}},
                {"uri": "rustok:reviewed-cargo-lock", "digest": {"sha256": bare(&identity.source_lock_digest)}}
            ])
        || doc.provenance["predicate"]["runDetails"]["builder"]["id"]
            != format!("rustok:native-worker:{}", identity.worker_id)
        || doc.provenance["predicate"]["runDetails"]["metadata"]["invocationId"]
            != identity.lease_id.to_string()
        || doc.provenance["predicate"]["runDetails"]["byproducts"]
            != json!([
                {"name": "bounded-cargo-json-transcript", "digest": {"sha256": bare(transcript)}}
            ])
        || doc.sbom["metadata"]["properties"]
            != json!([
                {"name": "rustok:scope", "value": "observed-cargo-build-inputs"},
                {"name": "rustok:source_lock_digest", "value": identity.source_lock_digest},
                {"name": "rustok:compiler_transcript_digest", "value": transcript}
            ])
    {
        return Err(rejected());
    }

    let components = doc.sbom["components"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(rejected)?;
    let mut seen = BTreeSet::new();
    let mut saw_root = false;
    for component in components {
        let name = component["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(rejected)?;
        let version = component["version"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(rejected)?;
        let properties = component["properties"]
            .as_array()
            .filter(|p| p.len() == 2)
            .ok_or_else(rejected)?;
        let source = properties[0]["value"].as_str().ok_or_else(rejected)?;
        let features = properties[1]["value"].as_str().ok_or_else(rejected)?;
        if properties[0]["name"] != "rustok:cargo:source"
            || properties[1]["name"] != "rustok:cargo:observed_features"
            || component["type"] != "library"
            || !seen.insert((name, version, source))
            || component["bom-ref"]
                != sha256_digest(format!("{name}\0{version}\0{source}").as_bytes())
        {
            return Err(rejected());
        }
        if source == "workspace" {
            if component.get("hashes").is_some() {
                return Err(rejected());
            }
            if name == "rustok-server" {
                if saw_root {
                    return Err(rejected());
                }
                let features = features.split(',').collect::<BTreeSet<_>>();
                if features.contains("default")
                    || !plan
                        .cargo_features
                        .iter()
                        .all(|f| features.contains(f.as_str()))
                {
                    return Err(rejected());
                }
                saw_root = true;
            }
        } else if source.starts_with("registry+https://") && !source.contains(['@', '?', '#']) {
            let hashes = component["hashes"]
                .as_array()
                .filter(|v| v.len() == 1)
                .ok_or_else(rejected)?;
            let hash = hashes[0]["content"].as_str().ok_or_else(rejected)?;
            if hashes[0]["alg"] != "SHA-256" || !is_sha256_digest(&format!("sha256:{hash}")) {
                return Err(rejected());
            }
        } else {
            return Err(rejected());
        }
    }
    if !saw_root {
        return Err(rejected());
    }
    Ok(())
}

/// One independently reviewed Cargo build input. Package versions are Cargo
/// identity, not versions of the native release contract. Workspace inputs are
/// pinned by the reviewed source/overlay; registry inputs require a checksum.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeBuildInputPolicyEntry {
    pub name: String,
    pub version: String,
    pub source: String,
    pub checksum: Option<String>,
    pub features: Vec<String>,
}

/// Canonical digest of the exact reviewed observed build input set. Policy
/// provisioning can compute this from its independent review, never by
/// accepting the worker's proposed digest as review. Includes build/proc-macro
/// inputs and selected features; no claim about frontend or runtime linkage.
pub fn native_build_input_set_digest(
    entries: &[NativeBuildInputPolicyEntry],
) -> Result<String, NativeServerPublicationError> {
    let rejected = || NativeServerPublicationError::VerificationRejected;
    if entries.is_empty() || entries.len() > 100_000 {
        return Err(rejected());
    }
    let mut entries = entries.to_vec();
    entries.sort();
    let mut identities = BTreeSet::new();
    for entry in &entries {
        let valid_text =
            |s: &str| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
        if !valid_text(&entry.name)
            || !valid_text(&entry.version)
            || !valid_text(&entry.source)
            || !identities.insert((&entry.name, &entry.version, &entry.source))
            || entry
                .features
                .iter()
                .any(|f| !valid_text(f) || f.contains(','))
            || entry.features.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(rejected());
        }
        match (&*entry.source, &entry.checksum) {
            ("workspace", None) => {}
            (source, Some(checksum))
                if source.starts_with("registry+https://")
                    && !source.contains(['@', '?', '#'])
                    && is_sha256_digest(checksum) => {}
            _ => return Err(rejected()),
        }
    }
    let encoded = serde_json::to_vec(&entries).map_err(|_| rejected())?;
    Ok(sha256_digest(&encoded))
}

/// Reconstruct the policy input set from the validated signed SBOM, not from a
/// worker-declared boolean or hash. The registry adapter separately verifies
/// the exact referrer, signature and full evidence bytes.
pub fn native_server_observed_build_inputs_digest(
    receipt: &NativeServerPublicationReceipt,
    plan: &BuildExecutionPlan,
    bytes: &[u8],
) -> Result<String, NativeServerPublicationError> {
    validate_native_server_build_evidence(receipt, plan, bytes)?;
    let rejected = || NativeServerPublicationError::VerificationRejected;
    let doc: Document = serde_json::from_slice(bytes).map_err(|_| rejected())?;
    let entries = doc.sbom["components"]
        .as_array()
        .ok_or_else(rejected)?
        .iter()
        .map(|component| {
            let text = |value: &Value| value.as_str().map(str::to_owned).ok_or_else(rejected);
            let source = text(&component["properties"][0]["value"])?;
            let feature_text = text(&component["properties"][1]["value"])?;
            let features = if feature_text.is_empty() {
                Vec::new()
            } else {
                feature_text.split(',').map(str::to_owned).collect()
            };
            let checksum = if source == "workspace" {
                None
            } else {
                Some(format!(
                    "sha256:{}",
                    text(&component["hashes"][0]["content"])?
                ))
            };
            Ok(NativeBuildInputPolicyEntry {
                name: text(&component["name"])?,
                version: text(&component["version"])?,
                source,
                checksum,
                features,
            })
        })
        .collect::<Result<Vec<_>, NativeServerPublicationError>>()?;
    native_build_input_set_digest(&entries)
}
