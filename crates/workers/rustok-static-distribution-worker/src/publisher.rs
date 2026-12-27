use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use rustok_build_publication::{
    CommandRegistryCredentialBroker, CosignArtifactSigner, CosignSigningEnvironment,
    CosignSigningMode, RegistryCredentialBroker, RegistryCredentialLease,
};
use rustok_distribution::GeneratedStaticDistributionManifest;
use rustok_modules::{
    ModuleStaticDistributionBuildEvidence, ModuleStaticDistributionRole,
    ModuleStaticDistributionRoleArtifact, NATIVE_IGGY_LAYER_MEDIA_TYPE,
    NATIVE_SERVER_CONFIG_MEDIA_TYPE, NATIVE_SERVER_LAYER_MEDIA_TYPE, NativeServerBuildIdentity,
    NativeServerFile, NativeServerInventory, NativeServerPublicationIntent,
    OciArtifactPublicationTarget, OciArtifactReference, OciBuildPublicationArtifact,
    OciBuildPublicationBlob, OciDistributionArtifactPublisher,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::time::{Instant, timeout_at};

use crate::{
    NativeCandidateServerArtifact, NativeServerHandoffRequest,
    StaticDistributionPublicationReceipt, StaticDistributionPublisherRequest,
    StaticDistributionTestEvidence,
};

mod evidence;
mod native_bundle;
pub(crate) use native_bundle::{publish_qualified_native_bundle, publish_remote_native_bundle};
pub(crate) mod native_evidence;
pub(crate) use evidence::{build_cyclonedx_sbom, build_slsa_provenance};

const PUBLISHER_CONFIG_CONTRACT: &str = "rustok.static_distribution.publisher_config";
const ARTIFACT_CONFIG_CONTRACT: &str = "rustok.static_distribution.artifact";
const PUBLISHER_REQUEST_CONTRACT: &str = "rustok.static_distribution.publisher_request";
const PUBLICATION_RECEIPT_CONTRACT: &str = "rustok.static_distribution.publication_receipt";
const TEST_EVIDENCE_CONTRACT: &str = "rustok.static_distribution.test_evidence";
const ARTIFACT_CONFIG_MEDIA_TYPE: &str = "application/vnd.rustok.distribution.config+json";
const ARTIFACT_LAYER_MEDIA_TYPE: &str = "application/vnd.rustok.distribution.executable";
const SBOM_MEDIA_TYPE: &str = "application/vnd.cyclonedx+json";
const PROVENANCE_MEDIA_TYPE: &str = "application/vnd.in-toto+json";
const TEST_EVIDENCE_MEDIA_TYPE: &str = "application/vnd.rustok.distribution.test-evidence+json";
const GENERATED_MANIFEST_PATH: &str = ".rustok/generated/static-distribution.json";
const WORKSPACE_LOCK_PATH: &str = "Cargo.lock";
const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_REQUEST_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TEST_EVIDENCE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_LOCK_BYTES: u64 = 32 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 2 * 1024 * 1024;
const MAX_EVIDENCE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PUBLICATION_TIMEOUT_SECONDS: u64 = 14 * 60;
const CREDENTIAL_SAFETY_MARGIN: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticDistributionPublisherPaths {
    pub request: PathBuf,
    pub workspace: PathBuf,
    pub test_evidence: PathBuf,
    pub config: PathBuf,
    pub config_digest: String,
    pub receipt: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticDistributionPublisherConfig {
    pub contract: String,
    pub registry: String,
    pub repository: String,
    pub artifact_file_name: String,
    pub credential_broker_path: PathBuf,
    pub credential_broker_digest: String,
    pub cosign_path: PathBuf,
    pub cosign_digest: String,
    pub cosign_key_reference: String,
    pub cosign_signing_mode: CosignSigningMode,
    pub cosign_signing_env_file: Option<PathBuf>,
    pub max_artifact_bytes: u64,
    pub max_evidence_bytes: u64,
    pub publication_timeout_seconds: u64,
}

impl StaticDistributionPublisherConfig {
    pub fn load(
        path: &Path,
        expected_digest: &str,
    ) -> Result<Self, StaticDistributionPublisherError> {
        if !valid_digest(expected_digest) {
            return Err(StaticDistributionPublisherError::InvalidConfig(
                "publisher config digest is invalid".to_string(),
            ));
        }
        let bytes = read_bounded_regular(path, MAX_CONFIG_BYTES)?;
        if digest_bytes(&bytes) != expected_digest {
            return Err(StaticDistributionPublisherError::InvalidConfig(
                "publisher config digest does not match".to_string(),
            ));
        }
        let config: Self = serde_json::from_slice(&bytes).map_err(|error| {
            StaticDistributionPublisherError::InvalidConfig(format!(
                "publisher config JSON is invalid: {error}"
            ))
        })?;
        config.validate()?;
        Ok(config)
    }

    pub(crate) fn validate(&self) -> Result<(), StaticDistributionPublisherError> {
        self.validate_fields()?;
        CommandRegistryCredentialBroker::new(
            self.credential_broker_path.clone(),
            self.credential_broker_digest.clone(),
        )
        .map_err(|err| StaticDistributionPublisherError::InvalidConfig(err.to_string()))?;
        CosignArtifactSigner::new(
            self.cosign_path.clone(),
            self.cosign_digest.clone(),
            self.cosign_key_reference.clone(),
            self.publication_target(),
            self.cosign_signing_mode,
            CosignSigningEnvironment::from_mount(self.cosign_signing_env_file.as_deref())
                .map_err(StaticDistributionPublisherError::InvalidConfig)?,
        )
        .map_err(|err| StaticDistributionPublisherError::InvalidConfig(err.to_string()))?;
        Ok(())
    }

    pub(crate) fn validate_native_signing_mode(
        &self,
    ) -> Result<(), StaticDistributionPublisherError> {
        if self.cosign_signing_mode != CosignSigningMode::PrivateKeyOnly {
            return Err(StaticDistributionPublisherError::InvalidConfig(
                "native publication requires private-key-only KMS signing".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn validate_fields(&self) -> Result<(), StaticDistributionPublisherError> {
        let target = self.publication_target();
        if self.contract != PUBLISHER_CONFIG_CONTRACT
            || OciArtifactReference::validate_canonical_repository(
                &target.registry,
                &target.repository,
            )
            .is_err()
            || !valid_file_name(&self.artifact_file_name)
            || !valid_digest(&self.credential_broker_digest)
            || !valid_digest(&self.cosign_digest)
            || self.max_artifact_bytes == 0
            || self.max_artifact_bytes > rustok_runtime::MAX_DEPLOYMENT_ARTIFACT_BYTES
            || self.max_evidence_bytes == 0
            || self.max_evidence_bytes > MAX_EVIDENCE_BYTES
            || self.publication_timeout_seconds == 0
            || self.publication_timeout_seconds > MAX_PUBLICATION_TIMEOUT_SECONDS
        {
            return Err(StaticDistributionPublisherError::InvalidConfig(
                "publisher config fields are invalid".to_string(),
            ));
        }
        Ok(())
    }

    pub fn publication_target(&self) -> OciArtifactPublicationTarget {
        OciArtifactPublicationTarget {
            registry: self.registry.clone(),
            repository: self.repository.clone(),
        }
    }

    fn publication_timeout(&self) -> Duration {
        Duration::from_secs(self.publication_timeout_seconds)
    }
}

#[derive(Debug, Error)]
pub enum StaticDistributionPublisherError {
    #[error("static distribution publisher config is invalid: {0}")]
    InvalidConfig(String),
    #[error("static distribution publisher input is invalid: {0}")]
    InvalidInput(String),
    #[error("static distribution publisher operation failed: {0}")]
    Publication(String),
    #[error(transparent)]
    Owner(#[from] rustok_modules::NativeServerPublicationError),
    #[error("native owner remote publication authority unavailable: {0}")]
    RemoteOwner(#[source] Box<tonic::Status>),
    #[error("static distribution publisher I/O failed: {0}")]
    Io(String),
}

impl From<tonic::Status> for StaticDistributionPublisherError {
    fn from(status: tonic::Status) -> Self {
        Self::RemoteOwner(Box::new(status))
    }
}

#[derive(Serialize)]
struct StaticDistributionArtifactConfig<'a> {
    contract: &'static str,
    distribution_build_id: uuid::Uuid,
    claim_id: uuid::Uuid,
    attempt_number: u32,
    job_request_digest: &'a str,
    generated_output_digest: &'a str,
    generated_manifest_digest: &'a str,
    platform_source_digest: &'a str,
    test_evidence_payload_digest: &'a str,
    composition_digest: &'a str,
    toolchain_digest: &'a str,
    build_target: &'a str,
    resolved_lock_digest: &'a str,
    artifact_digest: &'a str,
    role_set_digest: &'a str,
    roles: &'a [ModuleStaticDistributionRoleArtifact],
}

pub async fn run_static_distribution_publisher(
    paths: StaticDistributionPublisherPaths,
) -> Result<(), StaticDistributionPublisherError> {
    validate_paths(&paths)?;
    let config = StaticDistributionPublisherConfig::load(&paths.config, &paths.config_digest)?;
    let deadline = publication_deadline(config.publication_timeout())?;
    let publication = publish(paths, config, deadline);
    timeout_at(deadline, publication).await.map_err(|_| {
        StaticDistributionPublisherError::Publication(
            "publisher exceeded its configured deadline".to_string(),
        )
    })??;
    remaining_publication_time(deadline)?;
    Ok(())
}

async fn publish(
    paths: StaticDistributionPublisherPaths,
    config: StaticDistributionPublisherConfig,
    deadline: Instant,
) -> Result<(), StaticDistributionPublisherError> {
    let inputs = load_and_validate_publisher_inputs(&paths)?;
    let prepared = prepare_publication_artifact(&paths.workspace, &inputs.request, &config)?;
    let evidence = publish_and_sign_artifacts(&inputs, &prepared, &config, deadline).await?;
    remaining_publication_time(deadline)?;
    write_publication_receipt(&paths, &inputs, &prepared, &evidence)
}

struct ValidatedPublisherInputs {
    request: StaticDistributionPublisherRequest,
    publisher_request_digest: String,
    test_evidence_bytes: Vec<u8>,
    test_evidence_digest: String,
    lock_bytes: Vec<u8>,
}

fn load_and_validate_publisher_inputs(
    paths: &StaticDistributionPublisherPaths,
) -> Result<ValidatedPublisherInputs, StaticDistributionPublisherError> {
    let request_bytes = read_bounded_regular(&paths.request, MAX_REQUEST_BYTES)?;
    let request: StaticDistributionPublisherRequest = serde_json::from_slice(&request_bytes)
        .map_err(|error| {
            StaticDistributionPublisherError::InvalidInput(format!(
                "publisher request JSON is invalid: {error}"
            ))
        })?;
    validate_request(&request)?;
    let publisher_request_digest = digest_bytes(&request_bytes);
    let (test_evidence_bytes, test_evidence_digest) =
        load_and_validate_test_evidence(&paths.test_evidence, &request)?;
    let lock_bytes = load_and_validate_workspace_artifacts(&paths.workspace, &request)?;
    Ok(ValidatedPublisherInputs {
        request,
        publisher_request_digest,
        test_evidence_bytes,
        test_evidence_digest,
        lock_bytes,
    })
}

fn load_and_validate_test_evidence(
    path: &Path,
    request: &StaticDistributionPublisherRequest,
) -> Result<(Vec<u8>, String), StaticDistributionPublisherError> {
    let bytes = read_bounded_regular(path, MAX_TEST_EVIDENCE_BYTES)?;
    let digest = digest_bytes(&bytes);
    let evidence: StaticDistributionTestEvidence =
        serde_json::from_slice(&bytes).map_err(|error| {
            StaticDistributionPublisherError::InvalidInput(format!(
                "test evidence JSON is invalid: {error}"
            ))
        })?;
    validate_test_evidence(&evidence, request, &digest)?;
    Ok((bytes, digest))
}

fn load_and_validate_workspace_artifacts(
    workspace: &Path,
    request: &StaticDistributionPublisherRequest,
) -> Result<Vec<u8>, StaticDistributionPublisherError> {
    let manifest_bytes =
        read_bounded_regular(&workspace.join(GENERATED_MANIFEST_PATH), MAX_MANIFEST_BYTES)?;
    validate_manifest_bytes(&manifest_bytes, request)?;

    let lock_bytes = read_bounded_regular(&workspace.join(WORKSPACE_LOCK_PATH), MAX_LOCK_BYTES)?;
    if digest_bytes(&lock_bytes) != request.resolved_lock_digest {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "resolved workspace lock does not match the publisher request".to_string(),
        ));
    }
    Ok(lock_bytes)
}

struct PreparedArtifact {
    artifact_bytes: Vec<u8>,
    artifact_digest: String,
    roles: Vec<ModuleStaticDistributionRoleArtifact>,
    role_set_digest: String,
    artifact_config_bytes: Vec<u8>,
}

fn prepare_publication_artifact(
    workspace: &Path,
    request: &StaticDistributionPublisherRequest,
    config: &StaticDistributionPublisherConfig,
) -> Result<PreparedArtifact, StaticDistributionPublisherError> {
    let artifact_path = workspace
        .join(".rustok")
        .join("target")
        .join(&request.build_target)
        .join("release")
        .join(&config.artifact_file_name);
    let artifact_bytes = read_bounded_regular(&artifact_path, config.max_artifact_bytes)?;
    let artifact_digest = digest_bytes(&artifact_bytes);
    let roles = canonical_role_artifacts(&artifact_digest);
    let role_set_digest = ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)
        .map_err(|error| StaticDistributionPublisherError::InvalidInput(error.to_string()))?;
    let artifact_config_bytes = serialize_artifact_config(
        request,
        &artifact_digest,
        &role_set_digest,
        &roles,
        config.max_evidence_bytes,
    )?;
    Ok(PreparedArtifact {
        artifact_bytes,
        artifact_digest,
        roles,
        role_set_digest,
        artifact_config_bytes,
    })
}

fn serialize_artifact_config(
    request: &StaticDistributionPublisherRequest,
    artifact_digest: &str,
    role_set_digest: &str,
    roles: &[ModuleStaticDistributionRoleArtifact],
    max_evidence_bytes: u64,
) -> Result<Vec<u8>, StaticDistributionPublisherError> {
    let artifact_config = StaticDistributionArtifactConfig {
        contract: ARTIFACT_CONFIG_CONTRACT,
        distribution_build_id: request.distribution_build_id,
        claim_id: request.claim_id,
        attempt_number: request.attempt_number,
        job_request_digest: &request.job_request_digest,
        generated_output_digest: &request.generated_output_digest,
        generated_manifest_digest: &request.generated_manifest_digest,
        platform_source_digest: &request.platform_source_digest,
        test_evidence_payload_digest: &request.test_evidence_digest,
        composition_digest: &request.composition_digest,
        toolchain_digest: &request.toolchain_digest,
        build_target: &request.build_target,
        resolved_lock_digest: &request.resolved_lock_digest,
        artifact_digest,
        role_set_digest,
        roles,
    };
    let bytes = serde_json::to_vec_pretty(&artifact_config)
        .map_err(|error| StaticDistributionPublisherError::Io(error.to_string()))?;
    if bytes.len() as u64 > max_evidence_bytes {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "artifact config exceeds the evidence bound".to_string(),
        ));
    }
    Ok(bytes)
}

/// One signed native server artifact, not an admitted release or an installer receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedNativeServerArtifact {
    pub artifact: rustok_modules::OciArtifactReference,
    pub signature: rustok_modules::OciArtifactReference,
    pub build_evidence: rustok_modules::NativeServerBuildEvidenceReference,
    pub release_tests: rustok_modules::NativeReleaseTestEvidenceReference,
}

/// Build the exact signed file inventory from the checked candidate outputs.
/// Fixed names and mode avoid turning deployment metadata into a writable path.
async fn prepare_native_server(
    candidate: &NativeCandidateServerArtifact,
    max_bytes: u64,
) -> Result<(OciBuildPublicationBlob, Vec<OciBuildPublicationBlob>), StaticDistributionPublisherError>
{
    let server = (candidate.binary().to_owned(), candidate.digest().to_owned());
    let broker = candidate
        .iggy_broker()
        .map(|broker| (broker.binary().to_owned(), broker.digest().to_owned()));
    let identity = candidate.inventory_identity();
    // Reading and hashing potentially large executable files must not
    // block the lease heartbeat or keep polling the signer after lease loss.
    tokio::task::spawn_blocking(move || {
        prepare_native_server_files(
            (&server.0, &server.1),
            broker
                .as_ref()
                .map(|(path, digest)| (path.as_path(), digest.as_str())),
            identity,
            max_bytes,
        )
    })
    .await
    .map_err(|_| {
        StaticDistributionPublisherError::Publication(
            "native executable preparation did not settle".into(),
        )
    })?
}

fn prepare_native_server_files(
    server: (&Path, &str),
    iggy: Option<(&Path, &str)>,
    identity: NativeServerBuildIdentity,
    max_bytes: u64,
) -> Result<(OciBuildPublicationBlob, Vec<OciBuildPublicationBlob>), StaticDistributionPublisherError>
{
    let mut remaining = max_bytes;
    let mut files = Vec::with_capacity(2);
    let mut layers = Vec::with_capacity(2);
    let mut add = |name: &str, media_type: &str, (path, expected): (&Path, &str)| {
        let bytes = read_bounded_regular(path, remaining)?;
        let size = bytes.len() as u64;
        let blob = publication_blob(media_type, bytes);
        if size == 0 || size > remaining || blob.digest != expected {
            return Err(StaticDistributionPublisherError::InvalidInput(format!(
                "native server output {name} differs from the reviewed build"
            )));
        }
        remaining -= size;
        files.push(NativeServerFile {
            name: name.to_string(),
            media_type: media_type.to_string(),
            digest: blob.digest.clone(),
            bytes: size,
            mode: 0o755,
        });
        layers.push(blob);
        Ok(())
    };
    add("rustok-server", NATIVE_SERVER_LAYER_MEDIA_TYPE, server)?;
    if let Some(broker) = iggy {
        add("iggy-server", NATIVE_IGGY_LAYER_MEDIA_TYPE, broker)?;
    }
    let config = NativeServerInventory::new(identity, files)
        .and_then(|inventory| inventory.encode())
        .map_err(|error| StaticDistributionPublisherError::InvalidInput(error.to_string()))?;
    Ok((
        publication_blob(NATIVE_SERVER_CONFIG_MEDIA_TYPE, config),
        layers,
    ))
}

/// Publish and sign the server and optional broker under one immutable OCI
/// digest. The caller must still attach release evidence and obtain owner
/// admission before handing the artifact to the installer.
pub(crate) async fn publish_signed_native_server<R, RFut, F, Fut>(
    candidate: &NativeCandidateServerArtifact,
    release_tests: &crate::NativeReleaseTestObservation,
    publisher_config_path: &Path,
    request: &NativeServerHandoffRequest,
    attempt_id: uuid::Uuid,
    reserve: R,
    fence: F,
) -> Result<SignedNativeServerArtifact, StaticDistributionPublisherError>
where
    R: FnOnce(NativeServerPublicationIntent) -> RFut,
    RFut: std::future::Future<Output = Result<(), StaticDistributionPublisherError>>,
    F: Fn(NativeServerPublicationIntent) -> Fut,
    Fut: std::future::Future<Output = Result<(), StaticDistributionPublisherError>>,
{
    if !release_tests.matches_candidate(candidate) {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "native release test observation differs from the candidate".into(),
        ));
    }
    let config_path = publisher_config_path.to_owned();
    let config_digest = candidate.publisher_config_digest().to_owned();
    let config = tokio::task::spawn_blocking(move || {
        StaticDistributionPublisherConfig::load(&config_path, &config_digest)
    })
    .await
    .map_err(|_| {
        StaticDistributionPublisherError::Publication(
            "native publisher configuration did not settle".into(),
        )
    })??;
    config.validate_native_signing_mode()?;
    let deadline = publication_deadline(config.publication_timeout())?;
    let publish = async {
        let (artifact_config, layers) =
            prepare_native_server(candidate, config.max_artifact_bytes).await?;
        let target = config.publication_target();
        let inventory: NativeServerInventory = serde_json::from_slice(&artifact_config.bytes)
            .map_err(|_| {
                StaticDistributionPublisherError::InvalidInput(
                    "signed native inventory could not be decoded".into(),
                )
            })?;
        let intent = NativeServerPublicationIntent {
            attempt_id,
            publication_id: request.publication_id,
            lease_request: request.lease_request.clone(),
            lease_id: inventory.identity.lease_id,
            policy_revision: request.policy_revision.clone(),
            registry: target.registry.clone(),
            repository: target.repository.clone(),
            inventory: inventory.clone(),
        };
        let (publisher, signer, credentials) =
            setup_authorized_native_publisher(&config, &intent, deadline, reserve, &fence).await?;
        let authority = PublicationAuthority {
            credentials: &credentials,
            deadline,
        };
        fence(intent.clone()).await?;
        authority.ensure()?;
        let artifact = publisher
            .publish_build_artifact_layers(
                &target,
                &artifact_config,
                &layers,
                config.max_artifact_bytes,
            )
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        ensure_native_subject(&target, &artifact, &[])?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let bundle = signer
            .sign_native_server_bundle_until(&artifact, &credentials, deadline)
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let signature = publisher
            .publish_build_referrer(
                &target,
                &artifact,
                publication_blob(rustok_modules::NATIVE_SERVER_SIGNATURE_MEDIA_TYPE, bundle),
                config
                    .max_evidence_bytes
                    .min(rustok_modules::MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES),
            )
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        ensure_native_subject(&target, &signature, &[&artifact])?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let evidence_inventory = inventory.clone();
        let observed = candidate.observation().clone();
        let evidence_server = artifact.clone();
        let evidence_server_signature = signature.clone();
        let max_evidence_bytes = config.max_evidence_bytes;
        let bytes = tokio::task::spawn_blocking(move || {
            native_evidence::build_native_evidence(
                &evidence_inventory,
                &evidence_server,
                &evidence_server_signature,
                &observed,
                max_evidence_bytes,
            )
        })
        .await
        .map_err(|_| {
            StaticDistributionPublisherError::Publication(
                "native evidence preparation did not settle".into(),
            )
        })??;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let evidence = publisher
            .publish_build_referrer(
                &target,
                &artifact,
                publication_blob(
                    rustok_modules::NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
                    bytes,
                ),
                config.max_evidence_bytes,
            )
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        ensure_native_subject(&target, &evidence, &[&artifact, &signature])?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        // Native signing uses the complete immutable OCI reference. This
        // signs the distinct evidence manifest (and therefore its subject
        // and document), not the server a second time.
        let evidence_bundle = signer
            .sign_native_server_bundle_until(&evidence, &credentials, deadline)
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let evidence_signature = publisher
            .publish_build_referrer(
                &target,
                &evidence,
                publication_blob(
                    rustok_modules::NATIVE_SERVER_SIGNATURE_MEDIA_TYPE,
                    evidence_bundle,
                ),
                config
                    .max_evidence_bytes
                    .min(rustok_modules::MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES),
            )
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        let build_evidence = rustok_modules::NativeServerBuildEvidenceReference {
            artifact: evidence,
            signature: evidence_signature,
        };
        build_evidence
            .validate_for(&artifact, &signature)
            .map_err(|error| StaticDistributionPublisherError::InvalidInput(error.to_string()))?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let test_inventory = inventory;
        let tests = release_tests
            .evidence(
                test_inventory,
                artifact.clone(),
                signature.clone(),
                build_evidence.clone(),
            )
            .map_err(|error| StaticDistributionPublisherError::InvalidInput(error.to_string()))?
            .encode()
            .map_err(|error| StaticDistributionPublisherError::InvalidInput(error.to_string()))?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let test_artifact = publisher
            .publish_build_referrer(
                &target,
                &artifact,
                publication_blob(
                    rustok_modules::NATIVE_RELEASE_TEST_EVIDENCE_MEDIA_TYPE,
                    tests,
                ),
                config.max_evidence_bytes,
            )
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        ensure_native_subject(
            &target,
            &test_artifact,
            &[
                &artifact,
                &signature,
                &build_evidence.artifact,
                &build_evidence.signature,
            ],
        )?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let test_bundle = signer
            .sign_native_server_bundle_until(&test_artifact, &credentials, deadline)
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        let test_signature = publisher
            .publish_build_referrer(
                &target,
                &test_artifact,
                publication_blob(
                    rustok_modules::NATIVE_SERVER_SIGNATURE_MEDIA_TYPE,
                    test_bundle,
                ),
                config
                    .max_evidence_bytes
                    .min(rustok_modules::MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES),
            )
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        let release_tests = rustok_modules::NativeReleaseTestEvidenceReference {
            artifact: test_artifact,
            signature: test_signature,
        };
        release_tests
            .validate_for(&artifact, &signature, &build_evidence)
            .map_err(|error| StaticDistributionPublisherError::InvalidInput(error.to_string()))?;
        fence(intent.clone()).await?;
        authority.ensure()?;
        Ok::<_, StaticDistributionPublisherError>(SignedNativeServerArtifact {
            artifact,
            signature,
            build_evidence,
            release_tests,
        })
    };
    let result = timeout_at(deadline, publish).await.map_err(|_| {
        StaticDistributionPublisherError::Publication(
            "native server publication exceeded its configured deadline".into(),
        )
    })??;
    remaining_publication_time(deadline)?;
    Ok(result)
}

/// Reject foreign, malformed or aliased subjects before asking the signer
/// to operate on a newly published immutable reference.
fn ensure_native_subject(
    target: &OciArtifactPublicationTarget,
    artifact: &OciArtifactReference,
    prior: &[&OciArtifactReference],
) -> Result<(), StaticDistributionPublisherError> {
    if artifact.validate().is_err()
        || artifact.registry != target.registry
        || artifact.repository != target.repository
        || prior
            .iter()
            .any(|reference| reference.digest == artifact.digest)
    {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "native publication returned a foreign or aliased subject".into(),
        ));
    }
    Ok(())
}

fn publication_deadline(budget: Duration) -> Result<Instant, StaticDistributionPublisherError> {
    Instant::now().checked_add(budget).ok_or_else(|| {
        StaticDistributionPublisherError::Publication(
            "publisher deadline exceeds clock range".into(),
        )
    })
}

fn remaining_publication_time(
    deadline: Instant,
) -> Result<Duration, StaticDistributionPublisherError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| {
            StaticDistributionPublisherError::Publication("publisher deadline elapsed".into())
        })
}

struct PublicationAuthority<'a> {
    credentials: &'a RegistryCredentialLease,
    deadline: Instant,
}

impl PublicationAuthority<'_> {
    fn ensure(&self) -> Result<(), StaticDistributionPublisherError> {
        self.credentials
            .ensure_valid_for(remaining_publication_time(self.deadline)?)
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
        remaining_publication_time(self.deadline)?;
        Ok(())
    }
}

struct PublishedArtifactEvidence {
    artifact: rustok_modules::OciArtifactReference,
    sbom: rustok_modules::OciArtifactReference,
    provenance: rustok_modules::OciArtifactReference,
    test_evidence_reference: rustok_modules::OciArtifactReference,
    signature: rustok_modules::OciArtifactReference,
}

async fn publish_and_sign_artifacts(
    inputs: &ValidatedPublisherInputs,
    prepared: &PreparedArtifact,
    config: &StaticDistributionPublisherConfig,
    deadline: Instant,
) -> Result<PublishedArtifactEvidence, StaticDistributionPublisherError> {
    let target = config.publication_target();
    let (publisher, signer, credentials) =
        setup_publisher_and_signer(config, &target, deadline).await?;
    let authority = PublicationAuthority {
        credentials: &credentials,
        deadline,
    };
    let artifact = publish_primary_artifact(
        &publisher,
        &target,
        prepared,
        config.max_artifact_bytes,
        &authority,
    )
    .await?;
    let (sbom, provenance, test_evidence_reference) =
        publish_referrers(&publisher, &target, &artifact, inputs, config, &authority).await?;
    let signature =
        sign_and_resolve_signature(&publisher, &signer, &target, &artifact, &authority).await?;
    authority.ensure()?;

    Ok(PublishedArtifactEvidence {
        artifact,
        sbom,
        provenance,
        test_evidence_reference,
        signature,
    })
}

async fn publish_primary_artifact(
    publisher: &OciDistributionArtifactPublisher,
    target: &OciArtifactPublicationTarget,
    prepared: &PreparedArtifact,
    max_artifact_bytes: u64,
    authority: &PublicationAuthority<'_>,
) -> Result<rustok_modules::OciArtifactReference, StaticDistributionPublisherError> {
    let input = OciBuildPublicationArtifact {
        config: publication_blob(
            ARTIFACT_CONFIG_MEDIA_TYPE,
            prepared.artifact_config_bytes.clone(),
        ),
        layer: OciBuildPublicationBlob {
            media_type: ARTIFACT_LAYER_MEDIA_TYPE.to_string(),
            digest: prepared.artifact_digest.clone(),
            bytes: prepared.artifact_bytes.clone(),
        },
    };
    authority.ensure()?;
    publisher
        .publish_build_artifact(target, input, max_artifact_bytes)
        .await
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))
}

async fn sign_and_resolve_signature(
    publisher: &OciDistributionArtifactPublisher,
    signer: &CosignArtifactSigner,
    target: &OciArtifactPublicationTarget,
    artifact: &rustok_modules::OciArtifactReference,
    authority: &PublicationAuthority<'_>,
) -> Result<rustok_modules::OciArtifactReference, StaticDistributionPublisherError> {
    authority.ensure()?;
    signer
        .sign_until(artifact, authority.credentials, authority.deadline)
        .await
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
    authority.ensure()?;
    let signature = publisher
        .resolve_cosign_signature(target, artifact)
        .await
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
    authority.ensure()?;
    Ok(signature)
}

/// Reserve the exact signing attempt and recheck the independent grant
/// before acquiring any external credentials. The same intent is passed to
/// every subsequent fence (including immediately after the broker returns).
async fn setup_authorized_native_publisher<R, RFut, F, Fut>(
    config: &StaticDistributionPublisherConfig,
    intent: &NativeServerPublicationIntent,
    deadline: Instant,
    reserve: R,
    fence: &F,
) -> Result<
    (
        OciDistributionArtifactPublisher,
        CosignArtifactSigner,
        RegistryCredentialLease,
    ),
    StaticDistributionPublisherError,
>
where
    R: FnOnce(NativeServerPublicationIntent) -> RFut,
    RFut: std::future::Future<Output = Result<(), StaticDistributionPublisherError>>,
    F: Fn(NativeServerPublicationIntent) -> Fut,
    Fut: std::future::Future<Output = Result<(), StaticDistributionPublisherError>>,
{
    intent.validate()?;
    let target = config.publication_target();
    if intent.registry != target.registry || intent.repository != target.repository {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "native publication intent target changed".into(),
        ));
    }
    reserve(intent.clone()).await?;
    fence(intent.clone()).await?;
    setup_publisher_and_signer(config, &target, deadline).await
}

async fn setup_publisher_and_signer(
    config: &StaticDistributionPublisherConfig,
    target: &OciArtifactPublicationTarget,
    deadline: Instant,
) -> Result<
    (
        OciDistributionArtifactPublisher,
        CosignArtifactSigner,
        RegistryCredentialLease,
    ),
    StaticDistributionPublisherError,
> {
    let credential_broker = CommandRegistryCredentialBroker::new(
        config.credential_broker_path.clone(),
        config.credential_broker_digest.clone(),
    )
    .map_err(|err| StaticDistributionPublisherError::InvalidConfig(err.to_string()))?;
    let signer = CosignArtifactSigner::new(
        config.cosign_path.clone(),
        config.cosign_digest.clone(),
        config.cosign_key_reference.clone(),
        config.publication_target(),
        config.cosign_signing_mode,
        CosignSigningEnvironment::from_mount(config.cosign_signing_env_file.as_deref())
            .map_err(StaticDistributionPublisherError::InvalidConfig)?,
    )
    .map_err(|err| StaticDistributionPublisherError::InvalidConfig(err.to_string()))?;
    if !signer.authorizes_target(target) {
        return Err(StaticDistributionPublisherError::InvalidConfig(
            "publisher signing target does not match publication target".into(),
        ));
    }
    let minimum_ttl = remaining_publication_time(deadline)?
        .checked_add(CREDENTIAL_SAFETY_MARGIN)
        .ok_or_else(|| {
            StaticDistributionPublisherError::Publication(
                "credential lifetime exceeds clock range".into(),
            )
        })?;
    let credentials = credential_broker
        .acquire(target, minimum_ttl)
        .await
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
    PublicationAuthority {
        credentials: &credentials,
        deadline,
    }
    .ensure()?;
    let auth = credentials
        .registry_auth_for(target)
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
    let publisher = OciDistributionArtifactPublisher::strict(auth)
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))?;
    Ok((publisher, signer, credentials))
}

type PublishedReferrers = (
    rustok_modules::OciArtifactReference,
    rustok_modules::OciArtifactReference,
    rustok_modules::OciArtifactReference,
);

async fn publish_referrers(
    publisher: &OciDistributionArtifactPublisher,
    target: &OciArtifactPublicationTarget,
    artifact: &rustok_modules::OciArtifactReference,
    inputs: &ValidatedPublisherInputs,
    config: &StaticDistributionPublisherConfig,
    authority: &PublicationAuthority<'_>,
) -> Result<PublishedReferrers, StaticDistributionPublisherError> {
    let sbom = publish_sbom_referrer(
        publisher,
        target,
        artifact,
        &inputs.request,
        &inputs.lock_bytes,
        config.max_evidence_bytes,
        authority,
    )
    .await?;
    let provenance = publish_provenance_referrer(
        publisher,
        target,
        artifact,
        &inputs.request,
        &inputs.publisher_request_digest,
        config.max_evidence_bytes,
        authority,
    )
    .await?;
    let test_evidence = publish_test_evidence_referrer(
        publisher,
        target,
        artifact,
        inputs.test_evidence_digest.clone(),
        inputs.test_evidence_bytes.clone(),
        config.max_evidence_bytes,
        authority,
    )
    .await?;
    Ok((sbom, provenance, test_evidence))
}

async fn publish_sbom_referrer(
    publisher: &OciDistributionArtifactPublisher,
    target: &OciArtifactPublicationTarget,
    artifact: &rustok_modules::OciArtifactReference,
    request: &StaticDistributionPublisherRequest,
    lock_bytes: &[u8],
    max_evidence_bytes: u64,
    authority: &PublicationAuthority<'_>,
) -> Result<rustok_modules::OciArtifactReference, StaticDistributionPublisherError> {
    let sbom_bytes = build_cyclonedx_sbom(request, lock_bytes, max_evidence_bytes)?;
    let blob = publication_blob(SBOM_MEDIA_TYPE, sbom_bytes);
    authority.ensure()?;
    publisher
        .publish_build_referrer(target, artifact, blob, max_evidence_bytes)
        .await
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))
}

async fn publish_test_evidence_referrer(
    publisher: &OciDistributionArtifactPublisher,
    target: &OciArtifactPublicationTarget,
    artifact: &rustok_modules::OciArtifactReference,
    test_evidence_digest: String,
    test_evidence_bytes: Vec<u8>,
    max_evidence_bytes: u64,
    authority: &PublicationAuthority<'_>,
) -> Result<rustok_modules::OciArtifactReference, StaticDistributionPublisherError> {
    authority.ensure()?;
    publisher
        .publish_build_referrer(
            target,
            artifact,
            OciBuildPublicationBlob {
                media_type: TEST_EVIDENCE_MEDIA_TYPE.to_string(),
                digest: test_evidence_digest,
                bytes: test_evidence_bytes,
            },
            max_evidence_bytes,
        )
        .await
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))
}

async fn publish_provenance_referrer(
    publisher: &OciDistributionArtifactPublisher,
    target: &OciArtifactPublicationTarget,
    artifact: &rustok_modules::OciArtifactReference,
    request: &StaticDistributionPublisherRequest,
    publisher_request_digest: &str,
    max_evidence_bytes: u64,
    authority: &PublicationAuthority<'_>,
) -> Result<rustok_modules::OciArtifactReference, StaticDistributionPublisherError> {
    let provenance_bytes = build_slsa_provenance(request, artifact, publisher_request_digest)?;
    if provenance_bytes.len() as u64 > max_evidence_bytes {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "provenance exceeds the evidence bound".to_string(),
        ));
    }
    let blob = publication_blob(PROVENANCE_MEDIA_TYPE, provenance_bytes);
    authority.ensure()?;
    publisher
        .publish_build_referrer(target, artifact, blob, max_evidence_bytes)
        .await
        .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))
}

fn write_publication_receipt(
    paths: &StaticDistributionPublisherPaths,
    inputs: &ValidatedPublisherInputs,
    prepared: &PreparedArtifact,
    evidence: &PublishedArtifactEvidence,
) -> Result<(), StaticDistributionPublisherError> {
    let receipt = StaticDistributionPublicationReceipt {
        contract: PUBLICATION_RECEIPT_CONTRACT.to_string(),
        publisher_request_digest: inputs.publisher_request_digest.clone(),
        job_request_digest: inputs.request.job_request_digest.clone(),
        generated_output_digest: inputs.request.generated_output_digest.clone(),
        composition_digest: inputs.request.composition_digest.clone(),
        resolved_lock_digest: inputs.request.resolved_lock_digest.clone(),
        test_evidence_payload_digest: inputs.request.test_evidence_digest.clone(),
        evidence: ModuleStaticDistributionBuildEvidence {
            bundle_reference: evidence.artifact.canonical(),
            bundle_root_digest: evidence.artifact.digest.clone(),
            role_set_digest: prepared.role_set_digest.clone(),
            roles: prepared.roles.clone(),
            sbom_reference: evidence.sbom.canonical(),
            sbom_digest: evidence.sbom.digest.clone(),
            provenance_reference: evidence.provenance.canonical(),
            provenance_digest: evidence.provenance.digest.clone(),
            signature_reference: evidence.signature.canonical(),
            signature_digest: evidence.signature.digest.clone(),
            test_evidence_reference: evidence.test_evidence_reference.canonical(),
            test_evidence_digest: evidence.test_evidence_reference.digest.clone(),
        },
    };
    let receipt_bytes = serde_json::to_vec_pretty(&receipt)
        .map_err(|error| StaticDistributionPublisherError::Io(error.to_string()))?;
    write_new_file(&paths.receipt, &receipt_bytes)
}

fn canonical_role_artifacts(artifact_digest: &str) -> Vec<ModuleStaticDistributionRoleArtifact> {
    [
        ModuleStaticDistributionRole::Monolith,
        ModuleStaticDistributionRole::Api,
        ModuleStaticDistributionRole::AdminSsr,
        ModuleStaticDistributionRole::StorefrontSsr,
        ModuleStaticDistributionRole::Worker,
        ModuleStaticDistributionRole::Registry,
    ]
    .into_iter()
    .map(|role| ModuleStaticDistributionRoleArtifact {
        role,
        artifact_digest: artifact_digest.to_string(),
    })
    .collect()
}

fn validate_request(
    request: &StaticDistributionPublisherRequest,
) -> Result<(), StaticDistributionPublisherError> {
    if request.contract != PUBLISHER_REQUEST_CONTRACT
        || request.distribution_build_id.is_nil()
        || request.claim_id.is_nil()
        || request.attempt_number == 0
        || !valid_digest(&request.job_request_digest)
        || !valid_digest(&request.generated_output_digest)
        || !valid_digest(&request.generated_manifest_digest)
        || !valid_digest(&request.platform_source_digest)
        || !valid_digest(&request.composition_digest)
        || !valid_digest(&request.toolchain_digest)
        || !valid_build_target(&request.build_target)
        || !valid_digest(&request.resolved_lock_digest)
        || !valid_digest(&request.test_evidence_digest)
    {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "publisher request fields are invalid".to_string(),
        ));
    }
    Ok(())
}

fn validate_test_evidence(
    evidence: &StaticDistributionTestEvidence,
    request: &StaticDistributionPublisherRequest,
    evidence_digest: &str,
) -> Result<(), StaticDistributionPublisherError> {
    if evidence.contract != TEST_EVIDENCE_CONTRACT
        || evidence_digest != request.test_evidence_digest
        || evidence.job_request_digest != request.job_request_digest
        || evidence.generated_output_digest != request.generated_output_digest
        || evidence.composition_digest != request.composition_digest
        || evidence.toolchain_digest != request.toolchain_digest
        || evidence.build_target != request.build_target
        || evidence.resolved_lock_digest != request.resolved_lock_digest
        || evidence.lock_command != fixed_lock_command()
        || evidence.test_command != fixed_test_command(&request.build_target)
        || evidence.build_command != fixed_build_command(&request.build_target)
        || !valid_digest(&evidence.cargo_digest)
        || !valid_digest(&evidence.rustc_digest)
        || !evidence.tests_passed
        || !evidence.build_succeeded
    {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "test evidence does not match the publisher request".to_string(),
        ));
    }
    Ok(())
}

fn validate_manifest_bytes(
    manifest_bytes: &[u8],
    request: &StaticDistributionPublisherRequest,
) -> Result<(), StaticDistributionPublisherError> {
    if digest_bytes(manifest_bytes) != request.generated_manifest_digest {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "generated manifest bytes do not match the pre-build manifest".to_string(),
        ));
    }
    let manifest: GeneratedStaticDistributionManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|error| {
            StaticDistributionPublisherError::InvalidInput(format!(
                "generated distribution manifest is invalid: {error}"
            ))
        })?;
    if manifest.platform_source_digest != request.platform_source_digest
        || manifest.platform_source_reference != format!("cas://{}", request.platform_source_digest)
        || manifest.distribution_build_id != request.distribution_build_id
        || manifest.claim_id != request.claim_id
        || manifest.attempt_number != request.attempt_number
        || manifest.composition_digest != request.composition_digest
        || manifest.output_digest != request.generated_output_digest
        || manifest.toolchain_digest != request.toolchain_digest
        || manifest.build_target != request.build_target
    {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "generated manifest does not match the publisher request".to_string(),
        ));
    }
    Ok(())
}

fn publication_blob(media_type: &str, bytes: Vec<u8>) -> OciBuildPublicationBlob {
    OciBuildPublicationBlob {
        media_type: media_type.to_string(),
        digest: digest_bytes(&bytes),
        bytes,
    }
}

fn fixed_test_command(target: &str) -> Vec<String> {
    [
        "test",
        "--locked",
        "--offline",
        "--workspace",
        "--all-targets",
        "--target",
        target,
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

fn fixed_lock_command() -> Vec<String> {
    ["generate-lockfile", "--offline"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

fn fixed_build_command(target: &str) -> Vec<String> {
    [
        "build",
        "--locked",
        "--offline",
        "--workspace",
        "--release",
        "--target",
        target,
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

fn validate_paths(
    paths: &StaticDistributionPublisherPaths,
) -> Result<(), StaticDistributionPublisherError> {
    validate_absolute_paths(&[
        &paths.request,
        &paths.workspace,
        &paths.test_evidence,
        &paths.config,
        &paths.receipt,
    ])?;
    let metadata = fs::symlink_metadata(&paths.workspace).map_err(io_error)?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "publisher workspace must be a non-symlink directory".to_string(),
        ));
    }
    if !valid_digest(&paths.config_digest) {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "publisher config digest is invalid".to_string(),
        ));
    }
    validate_attempt_containment(
        &paths.workspace,
        &paths.request,
        &paths.test_evidence,
        &paths.receipt,
    )?;
    match fs::symlink_metadata(&paths.receipt) {
        Ok(_) => Err(StaticDistributionPublisherError::InvalidInput(
            "publisher receipt already exists".to_string(),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

fn validate_absolute_paths(paths: &[&Path]) -> Result<(), StaticDistributionPublisherError> {
    for path in paths {
        if !path.is_absolute() {
            return Err(StaticDistributionPublisherError::InvalidInput(
                "publisher paths must be absolute".to_string(),
            ));
        }
    }
    Ok(())
}

fn validate_attempt_containment(
    workspace: &Path,
    request: &Path,
    test_evidence: &Path,
    receipt: &Path,
) -> Result<(), StaticDistributionPublisherError> {
    let canonical_ws = fs::canonicalize(workspace).map_err(io_error)?;
    let job_dir = canonical_ws.parent().ok_or_else(|| {
        StaticDistributionPublisherError::InvalidInput(
            "publisher workspace has no attempt directory".to_string(),
        )
    })?;
    for path in [request, test_evidence] {
        let canonical = fs::canonicalize(path).map_err(io_error)?;
        if canonical.parent() != Some(job_dir) {
            return Err(StaticDistributionPublisherError::InvalidInput(
                "publisher input escaped its attempt directory".to_string(),
            ));
        }
    }
    if receipt.parent() != Some(job_dir) {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "publisher receipt escaped its attempt directory".to_string(),
        ));
    }
    Ok(())
}

fn read_bounded_regular(
    path: &Path,
    maximum_bytes: u64,
) -> Result<Vec<u8>, StaticDistributionPublisherError> {
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > maximum_bytes
    {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "publisher input is not a bounded regular file".to_string(),
        ));
    }
    let file = fs::File::open(path).map_err(io_error)?;
    let capacity = usize::try_from(metadata.len()).map_err(|_| {
        StaticDistributionPublisherError::InvalidInput(
            "publisher input length cannot be represented on this platform".to_string(),
        )
    })?;
    let mut bytes = Vec::with_capacity(capacity);
    file.take(maximum_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(StaticDistributionPublisherError::Io(
            "publisher input changed while being read".to_string(),
        ));
    }
    Ok(bytes)
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<(), StaticDistributionPublisherError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.sync_all().map_err(io_error)
}

pub(super) fn digest_bytes(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn valid_file_name(value: &str) -> bool {
    let path = Path::new(value);
    valid_text(value, 255)
        && path.components().count() == 1
        && matches!(path.components().next(), Some(Component::Normal(_)))
}

fn valid_build_target(value: &str) -> bool {
    valid_text(value, 128)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !value.starts_with('.')
        && !value.ends_with('.')
}

fn valid_text(value: &str, maximum_bytes: usize) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= maximum_bytes
        && !value.chars().any(char::is_control)
}

fn io_error(error: impl std::fmt::Display) -> StaticDistributionPublisherError {
    StaticDistributionPublisherError::Io(error.to_string())
}

#[cfg(test)]
mod manifest_binding_tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn native_server_handoff_intent_refusal_precedes_real_credential_broker() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut config = crate::contract_tests::sample_publisher_config();
        let mark = dir.path().join("broker-invoked");
        let script = format!("#!/bin/sh\n/usr/bin/touch '{}'\nexit 97\n", mark.display());
        let broker = dir.path().join("broker");
        fs::write(&broker, script.as_bytes()).unwrap();
        fs::set_permissions(&broker, fs::Permissions::from_mode(0o700)).unwrap();
        config.credential_broker_path = broker.clone();
        config.credential_broker_digest = digest_bytes(script.as_bytes());
        config.cosign_path = broker;
        config.cosign_digest = config.credential_broker_digest.clone();
        let fixture = crate::native_release_fixture::Fixture::new();
        let command = &fixture.receipt.command;
        let intent = NativeServerPublicationIntent {
            attempt_id: command.attempt_id,
            publication_id: command.publication_id,
            lease_request: command.lease_request.clone(),
            lease_id: command.lease_id,
            policy_revision: command.policy_revision.clone(),
            registry: config.registry.clone(),
            repository: config.repository.clone(),
            inventory: fixture.receipt.inventory.clone(),
        };
        let deadline = || Instant::now() + Duration::from_secs(3);
        let deny = |_: NativeServerPublicationIntent| {
            std::future::ready(Err(
                rustok_modules::NativeServerPublicationError::Unauthorized.into(),
            ))
        };
        let allow = |_: NativeServerPublicationIntent| std::future::ready(Ok(()));
        assert!(matches!(
            setup_authorized_native_publisher(&config, &intent, deadline(), deny, &allow).await,
            Err(StaticDistributionPublisherError::Owner(
                rustok_modules::NativeServerPublicationError::Unauthorized
            ))
        ));
        assert!(!mark.exists());
        assert!(matches!(
            setup_authorized_native_publisher(&config, &intent, deadline(), allow, &deny).await,
            Err(StaticDistributionPublisherError::Owner(
                rustok_modules::NativeServerPublicationError::Unauthorized
            ))
        ));
        assert!(!mark.exists());
        assert!(
            setup_authorized_native_publisher(&config, &intent, deadline(), allow, &allow)
                .await
                .is_err()
        );
        assert!(
            mark.exists(),
            "the actual broker ran only after both owner checks"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn publisher_broker_requests_only_remaining_budget_plus_margin() {
        use std::{
            os::unix::fs::PermissionsExt,
            time::{SystemTime, UNIX_EPOCH},
        };
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut config = crate::contract_tests::sample_publisher_config();
        let response = serde_json::json!({
            "contract": "rustok.registry_credential.response",
            "registry": config.registry,
            "repository": config.repository,
            "username": "fixture",
            "password": "not-a-real-secret",
            "expires_at_unix_seconds": SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 120
        });
        let output_path = root.join("request.json");
        let script = format!(
            r#"#!/bin/sh
cat > '{}'
printf '%s' '{}'
"#,
            output_path.display(),
            response
        );
        let broker = root.join("broker");
        fs::write(&broker, script.as_bytes()).unwrap();
        fs::set_permissions(&broker, fs::Permissions::from_mode(0o700)).unwrap();
        config.credential_broker_path = broker.clone();
        config.credential_broker_digest = digest_bytes(script.as_bytes());
        config.cosign_path = broker;
        config.cosign_digest = config.credential_broker_digest.clone();

        // The configured 600s has mostly elapsed before credential
        // acquisition. No registry connection or KMS call is performed.
        let deadline = Instant::now() + Duration::from_secs(2);
        let target = config.publication_target();
        let (_publisher, _signer, lease) = setup_publisher_and_signer(&config, &target, deadline)
            .await
            .unwrap();
        let request: serde_json::Value =
            serde_json::from_slice(&fs::read(output_path).unwrap()).unwrap();
        let minimum = request["minimum_ttl_seconds"].as_u64().unwrap();
        assert!((31..=32).contains(&minimum), "{minimum}");
        PublicationAuthority {
            credentials: &lease,
            deadline,
        }
        .ensure()
        .unwrap();
        assert!(
            PublicationAuthority {
                credentials: &lease,
                deadline: Instant::now()
            }
            .ensure()
            .is_err()
        );
    }

    #[test]
    fn native_server_signature_inventory_covers_only_verified_server_and_explicit_broker_bytes() {
        let root =
            std::env::temp_dir().join(format!("rustok-native-role-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let server = root.join("rustok-server");
        let broker = root.join("iggy-server");
        fs::write(&server, b"server").unwrap();
        let server_digest = digest_bytes(b"server");
        let broker_digest = digest_bytes(b"broker");
        let identity = NativeServerBuildIdentity {
            binding: rustok_build::NativeCandidateOverlayBinding {
                build_id: uuid::Uuid::new_v4(),
                candidate: rustok_build::BuildCandidateBinding {
                    base_revision: 1,
                    base_manifest_hash: "a".repeat(64),
                    target_manifest_hash: "b".repeat(64),
                },
                request_hash: "c".repeat(64),
                platform_source_digest: digest_bytes(b"source"),
                manifest_sha256: "d".repeat(64),
            },
            overlay_digest: digest_bytes(b"overlay"),
            lease_id: uuid::Uuid::new_v4(),
            worker_id: uuid::Uuid::new_v4(),
            source_lock_digest: digest_bytes(b"lock"),
            toolchain_digest: digest_bytes(b"toolchain"),
            publisher_config_digest: digest_bytes(b"publisher"),
            target: "x86_64-unknown-linux-gnu".into(),
            admin_assets_digest: None,
        };
        let prepare = |with_iggy: bool, bytes| {
            prepare_native_server_files(
                (&server, server_digest.as_str()),
                with_iggy.then_some((broker.as_path(), broker_digest.as_str())),
                identity.clone(),
                bytes,
            )
        };
        let (core_config, core) = prepare(false, 12).unwrap();
        assert_eq!(core.len(), 1);
        assert_eq!(core[0].digest, server_digest);
        assert!(prepare(true, 12).is_err());
        fs::write(&broker, b"broker").unwrap();
        let (bundled_config, bundled) = prepare(true, 12).unwrap();
        assert_eq!(bundled.len(), 2);
        assert_ne!(core_config.digest, bundled_config.digest);
        assert_eq!(bundled[1].digest, broker_digest);
        let config: serde_json::Value = serde_json::from_slice(&bundled_config.bytes).unwrap();
        assert_eq!(config["files"][1]["name"], "iggy-server");
        assert_eq!(config["files"][1]["digest"], broker_digest);
        assert_eq!(config["files"][1]["mode"], 0o755);
        assert_eq!(
            config["identity"]["lease_id"],
            identity.lease_id.to_string()
        );
        let mut another = identity.clone();
        another.binding.platform_source_digest = digest_bytes(b"another source");
        let (different, _) =
            prepare_native_server_files((&server, &server_digest), None, another, 12).unwrap();
        assert_ne!(core_config.digest, different.digest);
        assert!(prepare(true, 11).is_err());
        fs::write(&broker, b"forged").unwrap();
        assert!(prepare(true, 12).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    fn publication_inputs() -> (
        StaticDistributionPublisherRequest,
        GeneratedStaticDistributionManifest,
    ) {
        let source = digest_bytes(b"immutable source archive");
        let manifest = GeneratedStaticDistributionManifest {
            distribution_build_id: uuid::Uuid::new_v4(),
            claim_id: uuid::Uuid::new_v4(),
            attempt_number: 1,
            runner_id: "runner".into(),
            composition_revision: 2,
            composition_digest: digest_bytes(b"composition"),
            platform_source_reference: format!("cas://{source}"),
            platform_source_digest: source,
            toolchain_digest: digest_bytes(b"toolchain"),
            build_target: "x86_64-unknown-linux-gnu".into(),
            manifest_path: GENERATED_MANIFEST_PATH.into(),
            cargo_manifest_path: "Cargo.toml".into(),
            registry_source_path: "registry.rs".into(),
            sources: Vec::new(),
            output_digest: digest_bytes(b"generation outcome"),
        };
        let request = StaticDistributionPublisherRequest {
            contract: PUBLISHER_REQUEST_CONTRACT.into(),
            distribution_build_id: manifest.distribution_build_id,
            claim_id: manifest.claim_id,
            attempt_number: manifest.attempt_number,
            job_request_digest: digest_bytes(b"job request"),
            generated_output_digest: manifest.output_digest.clone(),
            generated_manifest_digest: digest_bytes(&serde_json::to_vec(&manifest).unwrap()),
            platform_source_digest: manifest.platform_source_digest.clone(),
            composition_digest: manifest.composition_digest.clone(),
            toolchain_digest: manifest.toolchain_digest.clone(),
            build_target: manifest.build_target.clone(),
            resolved_lock_digest: digest_bytes(b"resolved dependency lock"),
            test_evidence_digest: digest_bytes(b"test evidence"),
        };
        (request, manifest)
    }

    #[test]
    fn publisher_rejects_rewritten_manifest_and_mismatched_cas_identity() {
        let (mut request, mut manifest) = publication_inputs();
        let original = serde_json::to_vec(&manifest).unwrap();
        validate_request(&request).unwrap();
        validate_manifest_bytes(&original, &request).unwrap();

        // All the scalar fields checked by the old publisher still match.
        manifest.runner_id = "another-runner".into();
        let rewritten = serde_json::to_vec(&manifest).unwrap();
        assert!(validate_manifest_bytes(&rewritten, &request).is_err());

        // Even a correctly pinned byte sequence must name the claimed CAS source.
        let other_source = digest_bytes(b"another source archive");
        manifest.platform_source_digest = other_source.clone();
        manifest.platform_source_reference = format!("cas://{other_source}");
        let other_manifest = serde_json::to_vec(&manifest).unwrap();
        request.generated_manifest_digest = digest_bytes(&other_manifest);
        assert!(validate_manifest_bytes(&other_manifest, &request).is_err());
    }

    #[test]
    fn signed_artifact_config_commits_to_source_manifest_and_test_payload() {
        let (mut request, _) = publication_inputs();
        let artifact_digest = digest_bytes(b"native binary");
        let role_digest = digest_bytes(b"role set");
        let config = |request: &StaticDistributionPublisherRequest| {
            serialize_artifact_config(
                request,
                &artifact_digest,
                &role_digest,
                &[],
                MAX_CONFIG_BYTES,
            )
            .unwrap()
        };
        let original = config(&request);
        let document: serde_json::Value = serde_json::from_slice(&original).unwrap();
        assert_eq!(
            document["platform_source_digest"],
            request.platform_source_digest
        );
        assert_eq!(
            document["generated_manifest_digest"],
            request.generated_manifest_digest
        );
        assert_eq!(
            document["test_evidence_payload_digest"],
            request.test_evidence_digest
        );
        request.test_evidence_digest = digest_bytes(b"another test evidence payload");
        assert_ne!(digest_bytes(&original), digest_bytes(&config(&request)));
    }
}
