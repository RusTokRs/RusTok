use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;
use std::sync::Arc;
use uuid::Uuid;

use super::blob_gc::{
    ArtifactBlobGcCandidate, ArtifactBlobGcClaimOutcome, ArtifactBlobGcMarkOutcome,
};
use super::commands::ArtifactAdmissionCommand;
use super::error::ModuleInstallationError;
use super::types::{
    ArtifactAdmissionLimits, ArtifactAdmissionReplay, ArtifactAdmissionResult,
    ArtifactVerificationEvidence, InstalledModuleArtifact, ModuleArtifactPackage,
    ModuleInstallationScope, OciArtifactReference, StagedArtifactBlob,
};

#[async_trait]
pub trait ArtifactRegistry: Send + Sync {
    async fn fetch(
        &self,
        reference: &OciArtifactReference,
        limits: ArtifactAdmissionLimits,
    ) -> Result<ModuleArtifactPackage, ModuleInstallationError>;
}

/// Platform-owned content-addressed storage for admitted executable payloads.
#[async_trait]
pub trait ArtifactBlobStore: Send + Sync {
    async fn put_verified(&self, digest: &str, bytes: &[u8])
    -> Result<(), ModuleInstallationError>;
    async fn get_verified(&self, digest: &str) -> Result<Vec<u8>, ModuleInstallationError>;
}

/// Durable CAS publication is intentionally separate from the database
/// transaction. A reconciler closes the gap between `CasPublished` and a
/// committed admission/outbox record after process or storage failures.
#[async_trait]
pub trait DurableArtifactBlobStore: ArtifactBlobStore {
    async fn stage(
        &self,
        expected_digest: &str,
        expected_media_type: &str,
        bytes: &[u8],
    ) -> Result<StagedArtifactBlob, ModuleInstallationError>;
    /// Stages a verified temporary file without requiring the caller to first
    /// materialize it as a `Vec<u8>`. Drivers with native file/multipart
    /// uploads override this; the default preserves older test adapters.
    async fn stage_file(
        &self,
        expected_digest: &str,
        expected_media_type: &str,
        source: &std::path::Path,
    ) -> Result<StagedArtifactBlob, ModuleInstallationError> {
        let bytes = tokio::fs::read(source)
            .await
            .map_err(|error| ModuleInstallationError::Blob(error.to_string()))?;
        self.stage(expected_digest, expected_media_type, &bytes)
            .await
    }
    async fn publish(&self, staged: &StagedArtifactBlob) -> Result<(), ModuleInstallationError>;
    async fn discard(&self, staged: &StagedArtifactBlob) -> Result<(), ModuleInstallationError>;
    /// Best-effort discard for failure paths whose primary error is already
    /// being returned: the staged blob never crossed the publish boundary,
    /// so a discard failure must not mask that error. Callers discarding a
    /// staged blob as their primary action use [`Self::discard`] and
    /// propagate.
    async fn discard_best_effort(&self, staged: &StagedArtifactBlob) {
        if let Err(error) = self.discard(staged).await {
            tracing::warn!(
                digest = %staged.digest,
                error = %error,
                "Failed best-effort discard of staged artifact blob"
            );
        }
    }
    /// Returns only digests that have crossed the durable publish boundary.
    /// The reconciler compares this set with committed control-plane references.
    async fn published_digests(&self) -> Result<Vec<String>, ModuleInstallationError>;
    /// Delete one claimed object and observe absence before reporting success.
    /// Only provider delete/readback failures may return
    /// `BlobCollectionUnconfirmed`; authorization, identity and journal
    /// errors must retain their original semantics. An unconfirmed result
    /// does not authorize replay at a reusable digest key.
    async fn delete(&self, digest: &str) -> Result<(), ModuleInstallationError>;
}

#[async_trait]
impl<B: ArtifactBlobStore + ?Sized> ArtifactBlobStore for Arc<B> {
    async fn put_verified(
        &self,
        digest: &str,
        bytes: &[u8],
    ) -> Result<(), ModuleInstallationError> {
        (**self).put_verified(digest, bytes).await
    }

    async fn get_verified(&self, digest: &str) -> Result<Vec<u8>, ModuleInstallationError> {
        (**self).get_verified(digest).await
    }
}

#[async_trait]
impl<B: DurableArtifactBlobStore + ?Sized> DurableArtifactBlobStore for Arc<B> {
    async fn stage(
        &self,
        expected_digest: &str,
        expected_media_type: &str,
        bytes: &[u8],
    ) -> Result<StagedArtifactBlob, ModuleInstallationError> {
        (**self)
            .stage(expected_digest, expected_media_type, bytes)
            .await
    }

    async fn stage_file(
        &self,
        expected_digest: &str,
        expected_media_type: &str,
        source: &std::path::Path,
    ) -> Result<StagedArtifactBlob, ModuleInstallationError> {
        (**self)
            .stage_file(expected_digest, expected_media_type, source)
            .await
    }

    async fn publish(&self, staged: &StagedArtifactBlob) -> Result<(), ModuleInstallationError> {
        (**self).publish(staged).await
    }

    async fn discard(&self, staged: &StagedArtifactBlob) -> Result<(), ModuleInstallationError> {
        (**self).discard(staged).await
    }

    async fn published_digests(&self) -> Result<Vec<String>, ModuleInstallationError> {
        (**self).published_digests().await
    }

    async fn delete(&self, digest: &str) -> Result<(), ModuleInstallationError> {
        (**self).delete(digest).await
    }
}

/// Durable DB/outbox adapter contract for the part that must be atomic.
///
/// Publication is a two-resource saga: the CAS bytes must be durable before
/// the admission reference may commit, but that publish-to-commit window
/// must not look like an orphan to blob GC. Implementations therefore
/// record an exact staged-blob publication reservation before the bytes
/// cross the publish boundary and consume that reservation inside the
/// admission commit transaction.
#[async_trait]
pub trait ArtifactAdmissionStore: Send + Sync {
    async fn find_admission_replay(
        &self,
        command: &ArtifactAdmissionCommand,
        request_digest: &str,
    ) -> Result<Option<ArtifactAdmissionReplay>, ModuleInstallationError>;

    /// Marks complete RBAC release admission and scoped projection for an
    /// admitted installation, including an explicit empty vocabulary.
    /// Implementations must make an already-complete call a
    /// no-op so an admission retry can safely heal a lost acknowledgement.
    async fn mark_permission_registration_complete(
        &self,
        installation_id: Uuid,
        scope: &ModuleInstallationScope,
    ) -> Result<(), ModuleInstallationError>;

    /// Reserves one staged digest against blob collection until its
    /// admission transaction commits or the reservation lease expires.
    async fn reserve_blob_publication(
        &self,
        staged: &StagedArtifactBlob,
        reserved_at: DateTime<Utc>,
    ) -> Result<(), ModuleInstallationError>;

    /// Releases the exact staged publication reservation. `false` means it
    /// was already consumed by a commit or removed after expiry.
    async fn release_blob_publication_reservation(
        &self,
        staged: &StagedArtifactBlob,
    ) -> Result<bool, ModuleInstallationError>;

    async fn commit_admission(
        &self,
        artifact: &InstalledModuleArtifact,
        staged: &StagedArtifactBlob,
        evidence: &ArtifactVerificationEvidence,
        command: &ArtifactAdmissionCommand,
        request_digest: &str,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError>;
    /// Returns the durable CAS digests retained by a committed installation.
    async fn referenced_blob_digests(&self) -> Result<BTreeSet<String>, ModuleInstallationError>;
}

/// Host-supplied, transaction-bound authority for scoped artifact mutations.
/// The host binds actor and scope. Credential identity precedes composition/slug
/// locks; permission authority follows them. Current credential authority and
/// any applicable deadline are checked at commit. No network or verifier calls
/// occur while these fences are held.
#[async_trait]
pub trait ArtifactOperatorAuthorizer: Send + Sync {
    async fn authorize_identity(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        scope: &super::types::ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError>;
    async fn authorize_operator(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        scope: &super::types::ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError>;
    async fn ensure_authority_at_commit(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        scope: &super::types::ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError>;
}

/// Immutable, deployment-selected serving approval. The host compares the
/// exact admitted root and every already-selected dependency against its
/// current configuration. This deliberately performs no I/O under owner fences.
pub trait ArtifactServingPolicy: Send + Sync {
    fn authorize_selection(
        &self,
        artifact: &super::types::InstalledModuleArtifact,
        verification: &super::types::ArtifactVerificationEvidence,
        sandbox_policy: &rustok_sandbox::SandboxPolicy,
    ) -> Result<(), ModuleInstallationError>;
}

/// Request-bound authority for selecting or restoring a tenant artifact.
/// A missing policy permits only exact authorized receipt recovery.
#[derive(Clone)]
pub struct ArtifactServingAuthorization {
    pub operator: std::sync::Arc<dyn ArtifactOperatorAuthorizer>,
    pub policy: Option<std::sync::Arc<dyn ArtifactServingPolicy>>,
}

/// Durable candidate-store boundary for two-phase published-blob collection.
///
/// Implementations must re-evaluate committed admission references and
/// live pre-publish reservations inside the same transaction that inserts
/// a mark or transitions it to the `deleting` claim. The external CAS
/// delete happens only after that claim transaction commits; completion
/// then removes exactly the claimed revision, which must never be reused
/// for the same digest, even after candidate removal. While storage deletes
/// are unconditional, an unfinished claim must not be automatically reclaimed.
/// Admission creation must
/// fence the same candidate: a marked candidate is revoked atomically with
/// the new reference and its consumed publication reservation, while a
/// deleting candidate rejects the admission so the caller can retry and
/// republish.
#[async_trait]
pub trait ArtifactBlobGcCandidateStore: ArtifactAdmissionStore {
    async fn mark_unreferenced_blob(
        &self,
        digest: &str,
        first_seen_unreferenced_at: DateTime<Utc>,
        grace_ends_at: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcMarkOutcome, ModuleInstallationError>;

    async fn claim_unreferenced_blob_gc(
        &self,
        digest: &str,
        now: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcClaimOutcome, ModuleInstallationError>;

    async fn revoke_marked_blob_gc_candidate(
        &self,
        digest: &str,
    ) -> Result<bool, ModuleInstallationError>;

    async fn blob_gc_candidates(
        &self,
    ) -> Result<Vec<ArtifactBlobGcCandidate>, ModuleInstallationError>;

    async fn complete_blob_gc(
        &self,
        digest: &str,
        claimed_revision: u64,
    ) -> Result<bool, ModuleInstallationError>;
}

#[async_trait]
pub trait ArtifactBlobRetentionPolicy: Send + Sync {
    async fn may_delete(&self, digest: &str) -> Result<bool, ModuleInstallationError>;
}
