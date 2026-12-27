//! Synthetic receipt coordinates for focused journal and publisher sequencing
//! tests. This fixture does not claim registry, KMS or platform execution.
use rustok_build::{BuildCandidateBinding, NativeCandidateOverlayBinding};
use rustok_modules::*;
use uuid::Uuid;

pub(crate) fn digest(ch: char) -> String {
    format!("sha256:{}", ch.to_string().repeat(64))
}

pub(crate) fn reference(ch: char) -> OciArtifactReference {
    OciArtifactReference {
        registry: "registry.fixture.invalid".into(),
        repository: "native/roles".into(),
        digest: digest(ch),
    }
}

pub(crate) struct Fixture {
    pub(crate) lease: NativeCandidateLease,
    pub(crate) receipt: NativeServerPublicationReceipt,
    pub(crate) qualification: NativeReleaseQualificationCommand,
    pub(crate) bundle: NativeReleaseBundleReference,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let lease = NativeCandidateLease {
            build_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            worker_id: Uuid::new_v4(),
            lease_id: Uuid::new_v4(),
            issued_at_ms: 100,
            expires_at_ms: 900_100,
        };
        let command = NativeServerPublicationCommand {
            attempt_id: uuid::Uuid::new_v4(),
            publication_id: Uuid::new_v4(),
            lease_request: NativeCandidateLeaseRequest {
                build_id: lease.build_id,
                request_id: lease.request_id,
            },
            lease_id: lease.lease_id,
            artifact: reference('a'),
            signature: reference('b'),
            policy_revision: "fixture-server-policy".into(),
        };
        let authority = NativeServerPublicationAuthority {
            worker_id: lease.worker_id,
            policy_revision: command.policy_revision.clone(),
            target: "x86_64-unknown-linux-gnu".into(),
            source_lock_digest: digest('1'),
            toolchain_digest: digest('2'),
            publisher_config_digest: digest('3'),
            registry: command.artifact.registry.clone(),
            repository: command.artifact.repository.clone(),
            signer_identity: "fixture-signing-key".into(),
            include_iggy: false,
        };
        let inventory = NativeServerInventory::new(
            NativeServerBuildIdentity {
                binding: NativeCandidateOverlayBinding {
                    build_id: lease.build_id,
                    candidate: BuildCandidateBinding {
                        base_revision: 1,
                        base_manifest_hash: "a".repeat(64),
                        target_manifest_hash: "b".repeat(64),
                    },
                    request_hash: "c".repeat(64),
                    platform_source_digest: digest('4'),
                    manifest_sha256: "d".repeat(64),
                },
                overlay_digest: digest('5'),
                lease_id: lease.lease_id,
                worker_id: lease.worker_id,
                source_lock_digest: authority.source_lock_digest.clone(),
                toolchain_digest: authority.toolchain_digest.clone(),
                publisher_config_digest: authority.publisher_config_digest.clone(),
                target: authority.target.clone(),
                admin_assets_digest: None,
            },
            vec![NativeServerFile {
                name: "rustok-server".into(),
                media_type: NATIVE_SERVER_LAYER_MEDIA_TYPE.into(),
                digest: digest('6'),
                bytes: 5,
                mode: 0o755,
            }],
        )
        .unwrap();
        let qualification = NativeReleaseQualificationCommand {
            attempt_id: Uuid::new_v4(),
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "fixture-trace".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            build_id: lease.build_id,
            publication_id: command.publication_id,
            build_evidence: NativeServerBuildEvidenceReference {
                artifact: reference('c'),
                signature: reference('d'),
            },
            test_evidence: NativeReleaseTestEvidenceReference {
                artifact: reference('e'),
                signature: reference('f'),
            },
        };
        Self {
            lease,
            receipt: NativeServerPublicationReceipt {
                command,
                authority,
                inventory,
            },
            qualification,
            bundle: NativeReleaseBundleReference {
                artifact: reference('7'),
                signature: reference('8'),
            },
        }
    }
}
