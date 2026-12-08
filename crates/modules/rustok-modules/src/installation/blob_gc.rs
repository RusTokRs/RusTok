use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::ConnectionTrait;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::{RetentionHoldStore, RetentionTarget};

use super::error::ModuleInstallationError;
use super::traits::{
    ArtifactBlobGcCandidateStore, ArtifactBlobRetentionPolicy, DurableArtifactBlobStore,
};

/// Minimum time a published CAS blob must remain durably marked as
/// unreferenced before collection may be claimed. The grace period closes
/// the admission race in which bytes cross the CAS publish boundary shortly
/// before their admission transaction commits.
pub const ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS: i64 = 24 * 60 * 60;

/// Age at which an unfinished legacy digest-path claim needs operator attention.
/// A timeout cannot fence an unconditional delete of a reusable key. Exact
/// retired-generation claims instead permit safe idempotent retry.
pub const ARTIFACT_BLOB_GC_CLAIM_LEASE_SECONDS: i64 = 300;

/// Lease for one staged blob's pre-publish admission reservation. The
/// reservation is the pending reference that fences blob GC between CAS
/// publication and the admission commit; an expired reservation no longer
/// authorizes that commit, so the caller must stage and publish again.
pub const ARTIFACT_BLOB_PUBLICATION_RESERVATION_LEASE_SECONDS: i64 = 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactBlobGcCandidateState {
    Marked,
    Deleting,
}

impl ArtifactBlobGcCandidateState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Marked => "marked",
            Self::Deleting => "deleting",
        }
    }

    pub(super) fn from_stored(value: &str) -> Result<Self, ModuleInstallationError> {
        match value {
            "marked" => Ok(Self::Marked),
            "deleting" => Ok(Self::Deleting),
            other => Err(ModuleInstallationError::Store(format!(
                "unknown artifact blob GC candidate state `{other}`"
            ))),
        }
    }
}

/// Durable intent to collect one published CAS blob after its grace period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactBlobGcCandidate {
    pub digest: String,
    pub first_seen_unreferenced_at: DateTime<Utc>,
    pub grace_ends_at: DateTime<Utc>,
    pub state: ArtifactBlobGcCandidateState,
    pub revision: u64,
    pub delete_started_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactBlobGcMarkOutcome {
    Marked(ArtifactBlobGcCandidate),
    AlreadyMarked(ArtifactBlobGcCandidate),
    AlreadyDeleting(ArtifactBlobGcCandidate),
    Referenced,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactBlobGcClaimOutcome {
    Claimed(ArtifactBlobGcCandidate),
    Missing,
    Referenced { revoked: bool },
    GraceNotElapsed(ArtifactBlobGcCandidate),
    ClaimInProgress(ArtifactBlobGcCandidate),
}

/// Durable-policy input for one unreferenced CAS blob. References are checked
/// separately by the reconciler; this rule protects records retained for audit,
/// rollback, or legal hold even after their installation selection is removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactBlobRetentionRule {
    pub retain_until: DateTime<Utc>,
    pub legal_hold: bool,
    pub rollback_protected: bool,
    pub audit_retained: bool,
}

/// Small deterministic policy implementation for a loaded durable retention
/// snapshot. Production storage supplies the snapshot; CAS never infers a
/// deletion decision from object age alone. Missing snapshot data fails closed:
/// a collector needs an explicit eligible rule before it may delete a blob.
pub struct SnapshotArtifactBlobRetentionPolicy {
    now: DateTime<Utc>,
    rules: HashMap<String, ArtifactBlobRetentionRule>,
}

impl SnapshotArtifactBlobRetentionPolicy {
    pub fn new(now: DateTime<Utc>, rules: HashMap<String, ArtifactBlobRetentionRule>) -> Self {
        Self { now, rules }
    }
}

#[async_trait]
impl ArtifactBlobRetentionPolicy for SnapshotArtifactBlobRetentionPolicy {
    async fn may_delete(&self, digest: &str) -> Result<bool, ModuleInstallationError> {
        Ok(match self.rules.get(digest) {
            None => false,
            Some(rule) => {
                !rule.legal_hold
                    && !rule.rollback_protected
                    && !rule.audit_retained
                    && rule.retain_until <= self.now
            }
        })
    }
}

/// Production retention policy backed by the durable retention-hold ledger.
///
/// The hold ledger is the single owner of "these bytes must survive" facts
/// for CAS content: transitions record rollout-window and predecessor
/// standby holds against admitted payload digests, and operators record
/// investigation, audit, and legal holds against the same identities. A
/// digest with no active hold is retention-eligible; physical deletion
/// still requires the reconciler's own gates on top of this answer (the
/// blob is unreferenced by every live admission on two independent
/// checks, the durable grace period has elapsed, and a final `deleting`
/// claim commits). Loading the snapshot fails the whole pass on any
/// storage error, so a collector never deletes on partial hold knowledge.
#[derive(Debug, Clone, Default)]
pub struct SeaOrmArtifactBlobRetentionPolicy {
    held_digests: BTreeSet<String>,
}

impl SeaOrmArtifactBlobRetentionPolicy {
    /// Loads the digest set protected by currently active retention holds.
    /// Callers reload per reconciliation pass so holds recorded between
    /// passes take effect before any further deletion.
    pub async fn load_active<C: ConnectionTrait>(db: &C) -> Result<Self, ModuleInstallationError> {
        let records = RetentionHoldStore::list_active_holds(db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        let mut held_digests = BTreeSet::new();
        for record in records {
            match record.target {
                RetentionTarget::SourceCasBlob { digest }
                | RetentionTarget::AdmittedPayloadCas { digest }
                | RetentionTarget::OciManifest { digest }
                | RetentionTarget::OciLayer { digest }
                | RetentionTarget::PlatformExecutableCas { digest }
                | RetentionTarget::OperationsToolPackage {
                    package_digest: digest,
                } => {
                    held_digests.insert(digest);
                }
                RetentionTarget::OciReferrer {
                    digest,
                    subject_digest,
                } => {
                    // The hold protects the referrer binding, so retain
                    // both the referrer artifact and its subject if either
                    // digest appears in the published-blob inventory.
                    held_digests.insert(digest);
                    held_digests.insert(subject_digest);
                }
                _ => {}
            }
        }
        Ok(Self { held_digests })
    }

    /// Number of CAS digests protected by the loaded hold snapshot.
    pub fn held_digest_count(&self) -> usize {
        self.held_digests.len()
    }
}

#[async_trait]
impl ArtifactBlobRetentionPolicy for SeaOrmArtifactBlobRetentionPolicy {
    async fn may_delete(&self, digest: &str) -> Result<bool, ModuleInstallationError> {
        Ok(!self.held_digests.contains(digest))
    }
}

/// Outcome of one bounded-by-storage-inventory published-blob reconciliation
/// pass. Newly discovered orphans are only marked; physical deletion belongs
/// to a later pass after the durable grace period and final reference claim.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactBlobGcReport {
    pub scanned: usize,
    pub referenced: usize,
    pub retained_by_policy: usize,
    pub newly_marked: usize,
    pub pending_grace: usize,
    pub claim_in_progress: usize,
    pub revoked: usize,
    pub raced_candidates: usize,
    pub deleted: usize,
}

impl ArtifactBlobGcReport {
    pub const fn has_changes(self) -> bool {
        self.newly_marked > 0 || self.revoked > 0 || self.deleted > 0
    }

    pub(crate) fn increment(counter: &mut usize) -> Result<(), ModuleInstallationError> {
        *counter = counter.checked_add(1).ok_or_else(|| {
            ModuleInstallationError::Store("artifact blob GC report counter overflow".into())
        })?;
        Ok(())
    }
}

/// Reconciles published CAS blobs through durable two-phase collection.
///
/// The first pass that observes an unreferenced blob records a tombstone and
/// leaves the bytes untouched. A later pass may delete only after retention
/// still permits it and the candidate store commits a final `deleting`
/// claim after rechecking live admission references. The external delete is
/// therefore never authorized by the initial inventory snapshot alone.
pub struct ArtifactAdmissionReconciler<B, S> {
    pub(super) blobs: B,
    admissions: S,
}

impl<B, S> ArtifactAdmissionReconciler<B, S>
where
    B: DurableArtifactBlobStore,
    S: ArtifactBlobGcCandidateStore,
{
    pub fn new(blobs: B, admissions: S) -> Self {
        Self { blobs, admissions }
    }

    // There is deliberately no "discard unfinished staging" sweep: the
    // admission-command ledger does not record staged-blob identities, so a
    // truthful recovery record cannot be reconstructed from it. (The former
    // implementation fabricated blobs from idempotency keys and request
    // digests.) Staging cleanup belongs to the blob store's own TTL/GC over
    // unpublished staging objects, keyed by real stage ids.

    pub async fn reconcile_published_blobs(
        &self,
        retention: &dyn ArtifactBlobRetentionPolicy,
    ) -> Result<ArtifactBlobGcReport, ModuleInstallationError> {
        self.reconcile_published_blobs_at(retention, Utc::now())
            .await
    }

    pub(super) async fn reconcile_published_blobs_at(
        &self,
        retention: &dyn ArtifactBlobRetentionPolicy,
        now: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcReport, ModuleInstallationError> {
        let referenced_snapshot = self.admissions.referenced_blob_digests().await?;
        let published = self
            .blobs
            .published_digests()
            .await?
            .into_iter()
            .collect::<BTreeSet<_>>();
        let candidates = self
            .admissions
            .blob_gc_candidates()
            .await?
            .into_iter()
            .map(|candidate| (candidate.digest.clone(), candidate))
            .collect::<BTreeMap<_, _>>();
        let digests = published
            .iter()
            .cloned()
            .chain(candidates.keys().cloned())
            .collect::<BTreeSet<_>>();

        let mut report = ArtifactBlobGcReport {
            scanned: digests.len(),
            ..ArtifactBlobGcReport::default()
        };
        let grace_ends_at = now
            .checked_add_signed(chrono::Duration::seconds(
                ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS,
            ))
            .ok_or_else(|| {
                ModuleInstallationError::Store(
                    "artifact blob GC grace period exceeds the supported timestamp range".into(),
                )
            })?;

        for digest in digests {
            let candidate_snapshot = candidates.get(&digest).cloned();
            if referenced_snapshot.contains(&digest) {
                ArtifactBlobGcReport::increment(&mut report.referenced)?;
                if candidate_snapshot.is_some()
                    && self
                        .admissions
                        .revoke_marked_blob_gc_candidate(&digest)
                        .await?
                {
                    ArtifactBlobGcReport::increment(&mut report.revoked)?;
                }
                continue;
            }

            if !retention.may_delete(&digest).await? {
                ArtifactBlobGcReport::increment(&mut report.retained_by_policy)?;
                continue;
            }

            let should_claim = match candidate_snapshot {
                Some(_) => true,
                None => match self
                    .admissions
                    .mark_unreferenced_blob(&digest, now, grace_ends_at)
                    .await?
                {
                    ArtifactBlobGcMarkOutcome::Marked(_) => {
                        ArtifactBlobGcReport::increment(&mut report.newly_marked)?;
                        false
                    }
                    ArtifactBlobGcMarkOutcome::AlreadyMarked(_)
                    | ArtifactBlobGcMarkOutcome::AlreadyDeleting(_) => true,
                    ArtifactBlobGcMarkOutcome::Referenced => {
                        ArtifactBlobGcReport::increment(&mut report.referenced)?;
                        false
                    }
                },
            };
            if !should_claim {
                continue;
            }

            self.claim_and_delete_candidate(&digest, now, &mut report)
                .await?;
        }

        Ok(report)
    }

    async fn claim_and_delete_candidate(
        &self,
        digest: &str,
        now: DateTime<Utc>,
        report: &mut ArtifactBlobGcReport,
    ) -> Result<(), ModuleInstallationError> {
        match self
            .admissions
            .claim_unreferenced_blob_gc(digest, now)
            .await?
        {
            ArtifactBlobGcClaimOutcome::Claimed(candidate) => {
                // The claim transaction has committed. No database lock
                // is held across this external storage effect. A crash
                // leaves a durable claim that blocks republishing until
                // the original completion or offline reconciliation.
                self.blobs.delete(digest).await?;
                if !self
                    .admissions
                    .complete_blob_gc(digest, candidate.revision)
                    .await?
                {
                    return Err(ModuleInstallationError::Store(format!(
                        "artifact blob GC candidate `{digest}` changed after its claimed external delete; completion was not recorded"
                    )));
                }
                ArtifactBlobGcReport::increment(&mut report.deleted)?;
            }
            ArtifactBlobGcClaimOutcome::Missing => {
                ArtifactBlobGcReport::increment(&mut report.raced_candidates)?;
            }
            ArtifactBlobGcClaimOutcome::Referenced { revoked } => {
                ArtifactBlobGcReport::increment(&mut report.referenced)?;
                if revoked {
                    ArtifactBlobGcReport::increment(&mut report.revoked)?;
                }
            }
            ArtifactBlobGcClaimOutcome::GraceNotElapsed(_) => {
                ArtifactBlobGcReport::increment(&mut report.pending_grace)?;
            }
            ArtifactBlobGcClaimOutcome::ClaimInProgress(_) => {
                ArtifactBlobGcReport::increment(&mut report.claim_in_progress)?;
            }
        }
        Ok(())
    }
}
