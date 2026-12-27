//! Complete release handoff on the same native worker lease. Both publication
//! attempts have distinct create-new markers and signed intent journals.
//! Neither success nor replay installs an artifact or changes serving state.
use super::*;
use crate::publisher::publish_qualified_native_bundle;
use rustok_modules::{
    ModuleCommandContext, NativeReleaseAdmissionAuthorizer, NativeReleaseAdmissionCommand,
    NativeReleaseAdmissionReceipt, NativeReleaseBundlePublicationAuthorizer,
    NativeReleaseBundleReference, NativeReleaseBundleVerifier, NativeReleaseEvidenceVerifier,
    NativeReleaseQualificationCommand, NativeReleaseQualificationService,
};

mod journal;
use journal::{ReleaseJournal, ReleaseJournalState, SignedRelease};

#[cfg(test)]
mod tests;

/// Exact independent platform context for this release operation. Retry with
/// the same original server and release UUIDs/context, not a new admission
/// idempotency key. No role selection or verification verdict crosses here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseHandoffRequest {
    pub server: NativeServerHandoffRequest,
    pub context: ModuleCommandContext,
}

impl NativeServerHandoff<'_> {
    /// Drive the server, complete-bundle publication and immutable owner
    /// admission from one private attempt directory. A completed server
    /// publication is independently reverified on replay without rebuilding.
    /// A durable signed complete bundle replays admission without signing.
    pub async fn run_release<L, P, PV, A, V>(
        &self,
        request: NativeReleaseHandoffRequest,
        leases: &NativeCandidateLeaseService<L>,
        publications: &NativeServerPublicationService<P, PV>,
        releases: &NativeReleaseQualificationService<A, V>,
    ) -> Result<NativeReleaseAdmissionReceipt, NativeServerHandoffError>
    where
        L: NativeCandidateLeaseAuthorizer,
        P: NativeServerPublicationAuthorizer,
        PV: NativeServerPublicationVerifier,
        A: NativeReleaseBundlePublicationAuthorizer + NativeReleaseAdmissionAuthorizer,
        V: NativeReleaseEvidenceVerifier + NativeReleaseBundleVerifier,
    {
        if request.context.validate().is_err() || request.context.tenant_id.is_some() {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        let server = self
            .run(request.server.clone(), leases, publications)
            .await?;
        // The server phase returns only an owner receipt, not a lease or
        // signing grant. Reclaim the same request, confirm its identity and
        // resume heartbeat before any additional owner or publisher I/O.
        let work = leases.claim(request.server.lease_request.clone()).await?;
        let mut lease = work.lease().clone();
        if lease.lease_id != server.publication.command.lease_id
            || lease.worker_id != server.publication.authority.worker_id
            || lease.build_id != request.server.lease_request.build_id
            || lease.request_id != request.server.lease_request.request_id
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        let command = NativeReleaseQualificationCommand {
            context: request.context,
            build_id: lease.build_id,
            publication_id: request.server.publication_id,
            build_evidence: server.build_evidence,
            test_evidence: server.release_tests,
        };
        let journal =
            ReleaseJournal::new(self.job_dir.to_owned(), server.publication, command, &lease)?;
        let renew = |observed: NativeCandidateLease| {
            let request = request.server.lease_request.clone();
            async move {
                leases
                    .renew(request, observed.lease_id, observed.expires_at_ms)
                    .await
            }
        };
        let signed = drive_bundle_publication(
            &journal,
            &mut lease,
            &renew,
            |command| async move {
                let permit = releases.prepare_bundle_publication(command).await?;
                let digest = crate::job::digest_bytes(&permit.payload().encode()?);
                Ok((permit, digest))
            },
            |permit| async move {
                Ok(publish_qualified_native_bundle(
                    &permit,
                    releases,
                    &self.config.publisher_config_path,
                )
                .await?)
            },
        )
        .await?;
        renew_once(&mut lease, &renew).await?;
        let admitted = with_heartbeat(&mut lease, &renew, HEARTBEAT, async {
            Ok(releases.admit(signed.command.clone()).await?)
        })
        .await?;
        if admitted.command != signed.command || admitted.payload_digest != signed.payload_digest {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        Ok(admitted)
    }
}

/// Private orchestration seam: the production closures are exclusively the
/// owner-issued sealed permit and concrete OCI/KMS producer. The durable
/// journal governs lost-response replay, not the signing implementation.
async fn drive_bundle_publication<P, F, R, Q, QF, S, SF>(
    journal: &ReleaseJournal,
    lease: &mut NativeCandidateLease,
    renew: &F,
    prepare: Q,
    publish: S,
) -> Result<SignedRelease, NativeServerHandoffError>
where
    F: Fn(NativeCandidateLease) -> R,
    R: Future<Output = Result<NativeCandidateLease, NativeCandidateLeaseError>>,
    Q: FnOnce(NativeReleaseQualificationCommand) -> QF,
    QF: Future<Output = Result<(P, String), NativeServerHandoffError>>,
    S: FnOnce(P) -> SF,
    SF: Future<Output = Result<NativeReleaseBundleReference, NativeServerHandoffError>>,
{
    renew_once(lease, renew).await?;
    let state = blocking({
        let journal = journal.clone();
        move || journal.inspect()
    })
    .await?;
    if let ReleaseJournalState::Signed(signed) = state {
        return Ok(signed);
    }
    let (permit, payload_digest) =
        with_heartbeat(lease, renew, HEARTBEAT, prepare(journal.command().clone())).await?;
    // Durably reserve the exact qualified payload before the external
    // registry/KMS side effect. Incomplete markers require reconciliation.
    renew_once(lease, renew).await?;
    blocking({
        let journal = journal.clone();
        let digest = payload_digest.clone();
        move || journal.reserve(&digest)
    })
    .await?;
    let bundle = with_heartbeat(lease, renew, HEARTBEAT, publish(permit)).await?;
    let admission = NativeReleaseAdmissionCommand {
        qualification: journal.command().clone(),
        bundle,
    };
    blocking({
        let journal = journal.clone();
        move || journal.store_signed(admission, payload_digest)
    })
    .await
}
