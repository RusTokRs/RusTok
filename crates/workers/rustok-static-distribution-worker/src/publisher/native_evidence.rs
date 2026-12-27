//! Native build evidence from the selected Cargo execution. The CycloneDX
//! component inventory describes the observed build inputs (including build
//! tools), not the exact dynamically linked runtime or a test verdict.

use rustok_modules::{NativeServerInventory, OciArtifactReference};
use serde_json::{Value, json};

use super::digest_bytes;
use crate::{StaticDistributionPublisherError, job::NativeBuildObservation};

fn rejected() -> StaticDistributionPublisherError {
    StaticDistributionPublisherError::InvalidInput("native build observation is invalid".into())
}

pub(crate) fn build_native_evidence(
    inventory: &NativeServerInventory,
    server: &OciArtifactReference,
    signature: &OciArtifactReference,
    observation: &NativeBuildObservation,
    max_bytes: u64,
) -> Result<Vec<u8>, StaticDistributionPublisherError> {
    inventory.validate().map_err(|_| rejected())?;
    let identity = &inventory.identity;
    let server_digest = &inventory.files[0].digest;
    server.validate().map_err(|_| rejected())?;
    signature.validate().map_err(|_| rejected())?;
    if server.registry != signature.registry
        || server.repository != signature.repository
        || server.digest == signature.digest
        || observation.packages.is_empty()
    {
        return Err(rejected());
    }
    let artifact_hash = bare_digest(&server.digest)?;
    let server_hash = bare_digest(server_digest)?;
    let source_hash = bare_digest(&identity.binding.platform_source_digest)?;
    let lock_hash = bare_digest(&identity.source_lock_digest)?;
    let overlay_hash = bare_digest(&identity.overlay_digest)?;
    let transcript_hash = bare_digest(&observation.transcript_digest)?;
    let components: Vec<Value> = observation.packages.iter().map(|package| {
        let key = digest_bytes(format!("{}\0{}\0{}", package.name, package.version, package.source).as_bytes());
        let mut component = json!({
            "type": "library",
            "bom-ref": key,
            "name": package.name,
            "version": package.version,
            "properties": [
                { "name": "rustok:cargo:source", "value": package.source },
                { "name": "rustok:cargo:observed_features", "value": package.features.iter().cloned().collect::<Vec<_>>().join(",") }
            ]
        });
        if let Some(checksum) = &package.checksum {
            component["hashes"] = json!([{ "alg": "SHA-256", "content": checksum }]);
        }
        component
    }).collect();
    let sbom = json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "serialNumber": format!("urn:uuid:{}", identity.lease_id),
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": "rustok-server",
                "bom-ref": server.digest,
                "hashes": [{"alg": "SHA-256", "content": server_hash}]
            },
            "properties": [
                {"name": "rustok:scope", "value": "observed-cargo-build-inputs"},
                {"name": "rustok:source_lock_digest", "value": identity.source_lock_digest},
                {"name": "rustok:compiler_transcript_digest", "value": observation.transcript_digest}
            ]
        },
        "components": components
    });
    let provenance = json!({
        "_type": "https://in-toto.io/Statement/v1",
        "subject": [{"name": server.canonical(), "digest": {"sha256": artifact_hash}},
                    {"name": "rustok-server", "digest": {"sha256": server_hash}}],
        "predicateType": "https://slsa.dev/provenance/v1",
        "predicate": {
            "buildDefinition": {
                "buildType": "https://rustok.dev/build-types/native-candidate-server",
                "externalParameters": {
                    "identity": identity,
                    "shipped_files": inventory.files,
                    "cargo_args": observation.cargo_args
                },
                "internalParameters": {
                    "server_signature": signature,
                    "compiler_transcript_digest": observation.transcript_digest
                },
                "resolvedDependencies": [
                    {"uri": "rustok:reviewed-source-cas", "digest": {"sha256": source_hash}},
                    {"uri": "rustok:reviewed-overlay-cas", "digest": {"sha256": overlay_hash}},
                    {"uri": "rustok:reviewed-cargo-lock", "digest": {"sha256": lock_hash}}
                ]
            },
            "runDetails": {
                "builder": {"id": format!("rustok:native-worker:{}", identity.worker_id)},
                "metadata": {"invocationId": identity.lease_id.to_string()},
                "byproducts": [{"name": "bounded-cargo-json-transcript", "digest": {"sha256": transcript_hash}}]
            }
        }
    });
    let document = json!({
        "contract": "rustok.native-server.build-evidence",
        "server": server,
        "server_signature": signature,
        "sbom": sbom,
        "provenance": provenance
    });
    let bytes = serde_json::to_vec(&document).map_err(|_| rejected())?;
    if bytes.len() as u64 > max_bytes || bytes.is_empty() {
        return Err(rejected());
    }
    Ok(bytes)
}

fn bare_digest(value: &str) -> Result<&str, StaticDistributionPublisherError> {
    value
        .strip_prefix("sha256:")
        .filter(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or_else(rejected)
}
