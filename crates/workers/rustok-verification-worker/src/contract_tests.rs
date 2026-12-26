use async_trait::async_trait;
use rustok_modules::{
    ModuleArtifactDescriptor, OciArtifactReference, TrustEvidenceKind, TrustEvidenceReference,
    TrustVerificationDecision, TrustVerificationError, TrustVerificationRequest, TrustVerifier,
};

use crate::{
    VerificationPolicy, VerificationRetiringTrustRoot, VerificationTrustRoot,
    VerificationTrustRoots, VerificationWorker,
};

fn sample_descriptor() -> ModuleArtifactDescriptor {
    serde_json::from_value(serde_json::json!({
        "schema_version": rustok_modules::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
        "slug": "sample_mod",
        "version": "1.0.0",
        "payload_kind": "wasm_component",
        "module_kind": "optional",
        "runtime_abi": "rustok:module/runtime@1",
        "platform_compatibility": "*",
        "entrypoint": "sample.wasm",
        "artifact_digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    }))
    .expect("sample descriptor JSON should deserialize")
}

#[test]
fn cargo_manifest_contract_is_standardized() {
    let manifest_bytes = include_bytes!("../Cargo.toml");
    let manifest_text =
        std::str::from_utf8(manifest_bytes).expect("Cargo.toml must be valid UTF-8");

    assert!(manifest_text.contains(r#"name = "rustok-verification-worker""#));
    assert!(manifest_text.contains(r#"readme = "README.md""#));
    assert!(manifest_text.contains(r#"repository.workspace = true"#));
    assert!(manifest_text.contains(r#"[package.metadata.docs.rs]"#));
}

#[test]
fn crate_api_contract_specification_is_complete() {
    let api_bytes = include_bytes!("../CRATE_API.md");
    let api_text = std::str::from_utf8(api_bytes).expect("CRATE_API.md must be valid UTF-8");

    assert!(api_text.contains("## Role"));
    assert!(api_text.contains("## Public surface"));
    assert!(api_text.contains("## Wire Protocol & Operational Framing"));
    assert!(api_text.contains("## Minimum Contract Set"));
    assert!(api_text.contains("### Input DTOs/Commands"));
    assert!(api_text.contains("### Domain Invariants"));
    assert!(api_text.contains("### Events / Outbox Side Effects"));
    assert!(api_text.contains("### Errors / Failure Codes"));
    assert!(api_text.contains("## Verification & Test Coverage"));
}

fn sample_policy() -> VerificationPolicy {
    VerificationPolicy {
        repositories: vec![crate::TrustRepository {
            registry: "ghcr.io".into(),
            repository: "rustok/sample".into(),
        }],
        trust_policy_revision: 2,
        capability_policy_revision: 3,
        trust_root: VerificationTrustRoots {
            active: VerificationTrustRoot::KeylessSigstore {
                allowed_signer_identities: vec!["signer@rustok.dev".into()],
                allowed_oidc_issuers: vec!["https://auth.rustok.dev".into()],
                require_transparency_bundle: true,
            },
            retiring: None,
        },
        allowed_builders: vec!["https://builder.rustok.dev".into()],
        allowed_source_repositories: vec!["https://github.com/rustok/repo".into()],
        allowed_source_refs: vec!["refs/heads/main".into()],
        allowed_build_types: vec!["https://rustok.dev/build/v1".into()],
        allowed_licenses: vec!["MIT".into(), "Apache-2.0".into()],
        allowed_cyclonedx_spec_versions: vec!["1.6".into()],
        maximum_vulnerability_severity: "medium".into(),
    }
}

#[test]
fn policy_validation_catches_invalid_configuration() {
    let mut policy = sample_policy();
    assert!(policy.validate().is_ok());

    policy.maximum_vulnerability_severity = "invalid_severity".into();
    assert!(policy.validate().is_err());

    policy.maximum_vulnerability_severity = "high".into();
    policy.allowed_builders = vec!["".into()];
    assert!(policy.validate().is_err());

    policy.allowed_builders = vec![];
    assert!(policy.validate().is_err());

    policy = sample_policy();
    policy.trust_root.retiring = Some(VerificationRetiringTrustRoot {
        root: policy.trust_root.active.clone(),
        retire_after_unix_seconds: 100,
    });
    assert!(
        policy.validate().is_err(),
        "retiring root must differ from active"
    );
}

struct DummyVerifier;

#[async_trait]
impl TrustVerifier for DummyVerifier {
    async fn verify(
        &self,
        request: TrustVerificationRequest,
    ) -> Result<TrustVerificationDecision, TrustVerificationError> {
        Ok(TrustVerificationDecision {
            signer_identity: "signer@rustok.dev".to_string(),
            trust_policy_revision: request.trust_policy_revision,
            capability_policy_revision: request.capability_policy_revision,
            signature_verified: true,
            provenance_verified: true,
            sbom_verified: true,
            license_policy_verified: true,
            vulnerability_policy_verified: true,
            evidence: vec![
                TrustEvidenceReference {
                    kind: TrustEvidenceKind::Signature,
                    reference: "oci://ghcr.io/rustok/sample#cosign-signature".to_string(),
                    digest:
                        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                            .to_string(),
                },
                TrustEvidenceReference {
                    kind: TrustEvidenceKind::Provenance,
                    reference: "oci://ghcr.io/rustok/sample#slsa-provenance".to_string(),
                    digest:
                        "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                            .to_string(),
                },
                TrustEvidenceReference {
                    kind: TrustEvidenceKind::Sbom,
                    reference: "oci://ghcr.io/rustok/sample#cyclonedx-sbom".to_string(),
                    digest:
                        "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                            .to_string(),
                },
            ],
        })
    }
}

impl std::fmt::Debug for DummyVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DummyVerifier")
    }
}

struct WrongRevisionVerifier;

#[async_trait]
impl TrustVerifier for WrongRevisionVerifier {
    async fn verify(
        &self,
        request: TrustVerificationRequest,
    ) -> Result<TrustVerificationDecision, TrustVerificationError> {
        let mut decision = DummyVerifier.verify(request).await?;
        decision.trust_policy_revision += 1;
        Ok(decision)
    }
}

#[tokio::test]
async fn worker_enforces_policy_revisions_and_fails_closed() {
    let policy = sample_policy();
    let worker = VerificationWorker::new(DummyVerifier, policy).unwrap();

    let debug_output = format!("{worker:?}");
    assert!(debug_output.contains("VerificationWorker"));
    assert!(debug_output.contains("DummyVerifier"));

    let req_mismatched = TrustVerificationRequest {
        reference: OciArtifactReference {
            registry: "ghcr.io".to_string(),
            repository: "rustok/sample".to_string(),
            digest: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .to_string(),
        },
        descriptor: sample_descriptor(),
        trust_policy_revision: 999,
        capability_policy_revision: 3,
        expected_alloy_workspace_provenance: None,
    };

    let result = worker.verify(req_mismatched).await;
    assert!(result.is_err());
    let err_str = result.unwrap_err().to_string();
    assert!(err_str.contains("policy revisions do not match"));

    let req_valid = TrustVerificationRequest {
        reference: OciArtifactReference {
            registry: "ghcr.io".to_string(),
            repository: "rustok/sample".to_string(),
            digest: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .to_string(),
        },
        descriptor: sample_descriptor(),
        trust_policy_revision: 2,
        capability_policy_revision: 3,
        expected_alloy_workspace_provenance: None,
    };

    let decision = worker
        .verify(req_valid.clone())
        .await
        .expect("valid verification");
    assert_eq!(decision.signer_identity, "signer@rustok.dev");
    assert!(decision.signature_verified);
    let wrong = VerificationWorker::new(WrongRevisionVerifier, sample_policy()).unwrap();
    assert!(matches!(
        wrong.verify(req_valid).await,
        Err(TrustVerificationError::InvalidRequest(_))
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn cosign_verifier_debug_formatting() {
    use crate::CosignTrustVerifier;
    use sha2::{Digest, Sha256};
    let policy = sample_policy();
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("cosign");
    let bytes = b"#!/bin/sh\nexit 0\n";
    std::fs::write(&program, bytes).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let verifier = CosignTrustVerifier::new(
        policy,
        program,
        format!("sha256:{}", hex::encode(Sha256::digest(bytes))),
        std::time::Duration::from_secs(5),
        crate::CosignExecutionEnvironment::default(),
    )
    .unwrap();
    let debug_output = format!("{verifier:?}");
    assert!(debug_output.contains("CosignTrustVerifier"));
    assert!(debug_output.contains("program"));
    assert!(debug_output.contains("timeout"));
}

#[test]
fn router_rejects_duplicate_empty_or_aliased_policy_tables_before_building_verifiers() {
    let ordinary = sample_policy();
    let mut private = ordinary.clone();
    private.trust_root.active = VerificationTrustRoot::PrivateKmsKey {
        key_reference: "/mounted/private.pub".into(),
        signer_identity: "private-release".into(),
    };
    for invalid in [
        vec![],
        vec![ordinary.clone(), private.clone()],
        {
            let mut alias = private.clone();
            alias.repositories[0].registry = "ghcr.io:443".into();
            vec![ordinary.clone(), alias]
        },
        {
            let mut no_repositories = private;
            no_repositories.repositories.clear();
            vec![ordinary, no_repositories]
        },
    ] {
        let result = crate::VerificationRouter::<DummyVerifier>::new(invalid, |_| {
            panic!("invalid routing configuration must not construct any verifier")
        });
        assert!(result.is_err());
    }
}

#[tokio::test]
async fn a_signer_allowed_in_another_route_cannot_authorize_this_route() {
    let ordinary = sample_policy();
    let mut private = ordinary.clone();
    private.repositories[0].repository = "rustok/private".into();
    private.trust_root.active = VerificationTrustRoot::PrivateKmsKey {
        key_reference: "/mounted/private.pub".into(),
        signer_identity: "private-release".into(),
    };
    // This deliberately faulty adapter always returns the public signer,
    // regardless of the route. The router's worker must enforce only its
    // selected policy, never the union of signer identities.
    let router =
        crate::VerificationRouter::new(vec![ordinary, private], |_| Ok(DummyVerifier)).unwrap();
    let mut request = TrustVerificationRequest {
        reference: OciArtifactReference {
            registry: "ghcr.io".into(),
            repository: "rustok/sample".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
        },
        descriptor: sample_descriptor(),
        trust_policy_revision: 2,
        capability_policy_revision: 3,
        expected_alloy_workspace_provenance: None,
    };
    assert!(router.verify(request.clone()).await.is_ok());
    request.reference.repository = "rustok/private".into();
    assert!(matches!(
        router.verify(request).await,
        Err(TrustVerificationError::InvalidRequest(_))
    ));
}
