//! Orchestration for an admitted native candidate, separate from promotion jobs.
//! A signed publication is journaled before contacting the Modules owner. The
//! server-only return value is a verified publication. The separate complete
//! release handoff requires independent qualification, signing and admission.

use std::{future::Future, path::Path, sync::Arc, time::Duration};

use rustok_modules::{
    NativeCandidateLease, NativeCandidateLeaseAuthorizer, NativeCandidateLeaseError,
    NativeCandidateLeaseRequest, NativeCandidateLeaseService, NativeCandidateWorkDescriptor,
    NativeReleaseTestEvidenceReference, NativeServerBuildEvidenceReference,
    NativeServerPublicationAuthorizer, NativeServerPublicationCommand,
    NativeServerPublicationError, NativeServerPublicationIntent, NativeServerPublicationReceipt,
    NativeServerPublicationService, NativeServerPublicationVerifier,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::{
    NativeAdminToolchain, StaticDistributionJobConfig, StaticDistributionJobError,
    compile_native_candidate_descriptor, materialize_native_candidate_descriptor,
    qualify_native_release_descriptor_tests,
};
use crate::{StaticDistributionPublisherError, publisher::publish_signed_native_server};
use async_trait::async_trait;
use rustok_module_build_transport::native_owner::{GrpcNativeBuildOwner, NativeOwnerRenewRequest};

const HEARTBEAT: Duration = Duration::from_secs(60);
const RENEW_TIMEOUT: Duration = Duration::from_secs(30);
mod journal;
mod release;
mod remote;
use journal::{Journal, JournalState, SignedCommand};
pub use release::NativeReleaseHandoffRequest;
pub use remote::{
    NativeRemoteLauncherConfig, NativeRemoteReleaseHandoffRequest, run_native_remote_launcher,
};

#[cfg(test)]
mod tests;

/// Stable worker request identity. Retry the same request and publication id
/// from the same private attempt directory; never generate another signature
/// to resolve an uncertain owner response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerHandoffRequest {
    pub lease_request: NativeCandidateLeaseRequest,
    pub publication_id: Uuid,
    pub policy_revision: String,
}

/// The server is independently receipted; evidence coordinates remain
/// publisher output until a separate release verifier checks them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeServerHandoffReceipt {
    pub publication: NativeServerPublicationReceipt,
    pub build_evidence: NativeServerBuildEvidenceReference,
    pub release_tests: NativeReleaseTestEvidenceReference,
}

#[derive(Debug, Error)]
pub enum NativeServerHandoffError {
    #[error("native publication attempt or signed command does not match")]
    InvalidAttempt,
    #[error("native publication attempt has no durable signed command; reconcile before retry")]
    UnsettledAttempt,
    #[error("native lease renewal deadline elapsed")]
    RenewalTimeout,
    #[error("native handoff filesystem task did not settle")]
    FilesystemTask,
    #[error(transparent)]
    Lease(#[from] NativeCandidateLeaseError),
    #[error("native owner transport rejected the operation: {0}")]
    RemoteOwner(#[source] Box<tonic::Status>),
    #[error(transparent)]
    Connect(#[from] rustok_module_build_transport::native_owner::NativeOwnerConnectError),
    #[error(transparent)]
    Job(#[from] StaticDistributionJobError),
    #[error(transparent)]
    Publisher(#[from] StaticDistributionPublisherError),
    #[error(transparent)]
    Publication(#[from] NativeServerPublicationError),
}

impl From<tonic::Status> for NativeServerHandoffError {
    fn from(status: tonic::Status) -> Self {
        Self::RemoteOwner(Box::new(status))
    }
}

/// Deployment-owned inputs, never candidate-supplied executable/tool paths.
/// The attempt directory must already exist, be private and dedicated to this
/// one attempt, on a filesystem with durable create-new and directory sync.
pub struct NativeServerHandoff<'a> {
    pub job_dir: &'a Path,
    pub config: &'a StaticDistributionJobConfig,
    pub admin_tools: Option<&'a NativeAdminToolchain>,
}

/// The local owner services and the mTLS client share the exact server attempt
/// journal, descriptor materialization, fixed build/test pipeline and receipt
/// settlement. The remote adapter cannot construct an owner service.
#[async_trait]
trait ServerOwner: Sync {
    async fn claim_work(
        &self,
        request: NativeCandidateLeaseRequest,
    ) -> Result<NativeCandidateWorkDescriptor, NativeServerHandoffError>;
    async fn renew_work(
        &self,
        lease: NativeCandidateLease,
    ) -> Result<NativeCandidateLease, NativeServerHandoffError>;
    async fn reserve_server(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<(), NativeServerHandoffError>;
    async fn check_server(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<(), NativeServerHandoffError>;
    async fn record(
        &self,
        command: NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationReceipt, NativeServerHandoffError>;
}
struct LocalOwner<'a, A, B, V> {
    leases: &'a NativeCandidateLeaseService<A>,
    publications: &'a NativeServerPublicationService<B, V>,
}
#[async_trait]
impl<
    A: NativeCandidateLeaseAuthorizer,
    B: NativeServerPublicationAuthorizer,
    V: NativeServerPublicationVerifier,
> ServerOwner for LocalOwner<'_, A, B, V>
{
    async fn claim_work(
        &self,
        request: NativeCandidateLeaseRequest,
    ) -> Result<NativeCandidateWorkDescriptor, NativeServerHandoffError> {
        Ok(self.leases.claim(request).await?.descriptor()?)
    }
    async fn renew_work(
        &self,
        lease: NativeCandidateLease,
    ) -> Result<NativeCandidateLease, NativeServerHandoffError> {
        Ok(self
            .leases
            .renew(
                NativeCandidateLeaseRequest {
                    build_id: lease.build_id,
                    request_id: lease.request_id,
                },
                lease.lease_id,
                lease.expires_at_ms,
            )
            .await?)
    }
    async fn reserve_server(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<(), NativeServerHandoffError> {
        self.publications
            .reserve_publication(intent.clone())
            .await?
            .validate_for(&intent)?;
        Ok(())
    }
    async fn check_server(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<(), NativeServerHandoffError> {
        self.publications
            .check_publication(intent.clone())
            .await?
            .validate_for(&intent)?;
        Ok(())
    }
    async fn record(
        &self,
        command: NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationReceipt, NativeServerHandoffError> {
        Ok(self.publications.record_verified(command).await?)
    }
}
#[async_trait]
impl ServerOwner for GrpcNativeBuildOwner {
    async fn claim_work(
        &self,
        request: NativeCandidateLeaseRequest,
    ) -> Result<NativeCandidateWorkDescriptor, NativeServerHandoffError> {
        Ok(self.claim(request).await?)
    }
    async fn renew_work(
        &self,
        lease: NativeCandidateLease,
    ) -> Result<NativeCandidateLease, NativeServerHandoffError> {
        Ok(self
            .renew(NativeOwnerRenewRequest {
                request: NativeCandidateLeaseRequest {
                    build_id: lease.build_id,
                    request_id: lease.request_id,
                },
                lease_id: lease.lease_id,
                observed_expires_at_ms: lease.expires_at_ms,
            })
            .await?)
    }
    async fn reserve_server(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<(), NativeServerHandoffError> {
        Ok(GrpcNativeBuildOwner::reserve_server(self, intent).await?)
    }
    async fn check_server(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<(), NativeServerHandoffError> {
        Ok(GrpcNativeBuildOwner::check_server(self, intent).await?)
    }
    async fn record(
        &self,
        command: NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationReceipt, NativeServerHandoffError> {
        Ok(self.record_server(command).await?)
    }
}

impl NativeServerHandoff<'_> {
    /// Claim the exact source, renew the lease during all long-running stages,
    /// and submit only the journaled signed digest to independent verification.
    /// The owner rechecks the live lease and authority at settlement.
    ///
    /// A crash before the signed journal is complete intentionally requires
    /// reconciliation; a crash or lost response after it can replay without a
    /// new build, registry write or signature. No activation occurs here.
    pub async fn run<A, B, V>(
        &self,
        request: NativeServerHandoffRequest,
        leases: &NativeCandidateLeaseService<A>,
        publications: &NativeServerPublicationService<B, V>,
    ) -> Result<NativeServerHandoffReceipt, NativeServerHandoffError>
    where
        A: NativeCandidateLeaseAuthorizer,
        B: NativeServerPublicationAuthorizer,
        V: NativeServerPublicationVerifier,
    {
        let owner = LocalOwner {
            leases,
            publications,
        };
        let (receipt, _) = self.run_server(request, &owner, None).await?;
        Ok(receipt)
    }

    async fn run_server(
        &self,
        request: NativeServerHandoffRequest,
        owner: &impl ServerOwner,
        expected_worker: Option<Uuid>,
    ) -> Result<(NativeServerHandoffReceipt, NativeCandidateLease), NativeServerHandoffError> {
        validate_request(&request)?;
        let work = Arc::new(owner.claim_work(request.lease_request.clone()).await?);
        work.validate()?;
        if work.lease.build_id != request.lease_request.build_id
            || work.lease.request_id != request.lease_request.request_id
            || expected_worker.is_some_and(|worker| worker != work.lease.worker_id)
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        let mut lease = work.lease.clone();
        let journal = Journal {
            dir: self.job_dir.to_owned(),
            request,
            lease: lease.clone(),
        };
        let renew = |observed: NativeCandidateLease| owner.renew_work(observed);
        // Renew before doing any expensive work, even for an old replay of a
        // live claim. The owner clock, not the worker wall clock, decides.
        renew_once(&mut lease, &renew).await?;
        let state = blocking({
            let journal = journal.clone();
            move || journal.open_or_reserve(Uuid::new_v4())
        })
        .await?;
        let signed = match state {
            JournalState::Signed(existing) => existing,
            JournalState::Reserved(attempt_id) => {
                let prepared = with_heartbeat(
                    &mut lease,
                    &renew,
                    HEARTBEAT,
                    blocking({
                        let work = Arc::clone(&work);
                        let dir = journal.dir.clone();
                        let config = self.config.clone();
                        move || {
                            Ok(materialize_native_candidate_descriptor(
                                &dir, &work, &config,
                            )?)
                        }
                    }),
                )
                .await?;
                renew_once(&mut lease, &renew).await?;
                let candidate = with_heartbeat(&mut lease, &renew, HEARTBEAT, async {
                    Ok(compile_native_candidate_descriptor(
                        &prepared,
                        &work,
                        self.config,
                        self.admin_tools,
                    )
                    .await?)
                })
                .await?;
                renew_once(&mut lease, &renew).await?;
                let release_tests = with_heartbeat(&mut lease, &renew, HEARTBEAT, async {
                    Ok(qualify_native_release_descriptor_tests(
                        &prepared,
                        &work,
                        &candidate,
                        self.config,
                    )
                    .await?)
                })
                .await?;
                // A completed build and successful tests are not signing authority. Check current
                // lease ownership again before starting any registry/KMS work.
                renew_once(&mut lease, &renew).await?;
                // Owner-durable reservation binds the exact local inventory
                // and attempt UUID before credentials; every external stage
                // requires the independent server grant and same live lease.
                let published = with_heartbeat(&mut lease, &renew, HEARTBEAT, async {
                    Ok(publish_signed_native_server(
                        &candidate,
                        &release_tests,
                        &self.config.publisher_config_path,
                        &journal.request,
                        attempt_id,
                        |intent| async move {
                            owner
                                .reserve_server(intent)
                                .await
                                .map_err(publication_fence_error)
                        },
                        |intent| async move {
                            owner
                                .check_server(intent)
                                .await
                                .map_err(publication_fence_error)
                        },
                    )
                    .await?)
                })
                .await?;
                let command = NativeServerPublicationCommand {
                    attempt_id,
                    publication_id: journal.request.publication_id,
                    lease_request: journal.request.lease_request.clone(),
                    lease_id: lease.lease_id,
                    artifact: published.artifact,
                    signature: published.signature,
                    policy_revision: journal.request.policy_revision.clone(),
                };
                let signed = SignedCommand {
                    command,
                    build_evidence: published.build_evidence,
                    release_tests: published.release_tests,
                };
                blocking({
                    let journal = journal.clone();
                    let signed = signed.clone();
                    move || journal.store_signed(&signed)
                })
                .await?;
                signed
            }
        };
        renew_once(&mut lease, &renew).await?;
        let publication = with_heartbeat(&mut lease, &renew, HEARTBEAT, async {
            owner.record(signed.command.clone()).await
        })
        .await?;
        if publication.command != signed.command
            || publication.authority.worker_id != lease.worker_id
            || publication.inventory.identity.binding != work.binding
            || publication.inventory.identity.overlay_digest != work.overlay_digest
            || publication.inventory.identity.lease_id != lease.lease_id
            || publication.inventory.identity.worker_id != lease.worker_id
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        Ok((
            NativeServerHandoffReceipt {
                publication,
                build_evidence: signed.build_evidence,
                release_tests: signed.release_tests,
            },
            lease,
        ))
    }
}

fn publication_fence_error(error: NativeServerHandoffError) -> StaticDistributionPublisherError {
    match error {
        NativeServerHandoffError::RemoteOwner(status) => {
            StaticDistributionPublisherError::RemoteOwner(status)
        }
        NativeServerHandoffError::Lease(lease) => NativeServerPublicationError::Lease(lease).into(),
        NativeServerHandoffError::Publication(error) => error.into(),
        _ => StaticDistributionPublisherError::Publication(
            "native server publication fence refused".into(),
        ),
    }
}

fn validate_request(request: &NativeServerHandoffRequest) -> Result<(), NativeServerHandoffError> {
    if request.lease_request.build_id.is_nil()
        || request.lease_request.request_id.is_nil()
        || request.publication_id.is_nil()
        || request.policy_revision.trim().is_empty()
        || request.policy_revision.len() > 128
        || request.policy_revision.chars().any(char::is_control)
    {
        return Err(NativeServerHandoffError::InvalidAttempt);
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, NativeServerHandoffError> + Send + 'static,
) -> Result<T, NativeServerHandoffError> {
    tokio::task::spawn_blocking(operation)
        .await
        .map_err(|_| NativeServerHandoffError::FilesystemTask)?
}

async fn renew_once<F, R>(
    lease: &mut NativeCandidateLease,
    renew: &F,
) -> Result<(), NativeServerHandoffError>
where
    F: Fn(NativeCandidateLease) -> R,
    R: Future<Output = Result<NativeCandidateLease, NativeServerHandoffError>>,
{
    let next = tokio::time::timeout(RENEW_TIMEOUT, renew(lease.clone()))
        .await
        .map_err(|_| NativeServerHandoffError::RenewalTimeout)??;
    if next.build_id != lease.build_id
        || next.request_id != lease.request_id
        || next.lease_id != lease.lease_id
        || next.worker_id != lease.worker_id
        || next.issued_at_ms != lease.issued_at_ms
        || next.expires_at_ms < lease.expires_at_ms
    {
        return Err(NativeServerHandoffError::InvalidAttempt);
    }
    *lease = next;
    Ok(())
}

/// Stop driving the stage immediately on a failed renewal. Fixed child
/// commands own their process groups on cancellation; extraction may finish
/// in a blocking thread but no subsequent stage will sign those bytes.
async fn with_heartbeat<T, F, R>(
    lease: &mut NativeCandidateLease,
    renew: &F,
    period: Duration,
    operation: impl Future<Output = Result<T, NativeServerHandoffError>>,
) -> Result<T, NativeServerHandoffError>
where
    F: Fn(NativeCandidateLease) -> R,
    R: Future<Output = Result<NativeCandidateLease, NativeServerHandoffError>>,
{
    tokio::pin!(operation);
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = ticks.tick() => {
                // Renewal and owner settlement may contend for the same
                // database fence. Keep driving the stage while renewing,
                // never await renewal with a paused lock-owning future.
                let renewal = renew_once(lease, renew);
                tokio::pin!(renewal);
                tokio::select! {
                    biased;
                    result = &mut renewal => result?,
                    result = &mut operation => {
                        renewal.await?;
                        return result;
                    }
                }
            }
            result = &mut operation => return result,
        }
    }
}
