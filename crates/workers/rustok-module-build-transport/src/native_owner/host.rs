//! Production host composition of the actual Modules owner services. The
//! worker client never constructs these services or obtains a DB connection.
//! Only the host maps each authenticated peer to a worker and release context.
use super::*;
use rustok_build_source::CasArchiveStore;
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, NativeCandidateLeaseAuthorizer,
    NativeCandidateLeaseError, NativeReleaseAdmissionAuthorizer, NativeReleaseAdmissionCommand,
    NativeReleaseBundlePublication, NativeReleaseBundlePublicationAuthorizer,
    NativeReleaseBundleVerifier, NativeReleaseEvidenceVerifier,
    NativeReleaseQualificationAuthorizer, NativeReleaseQualificationCommand,
    NativeServerPublicationAuthorizer, NativeServerPublicationError,
    NativeServerPublicationVerifier,
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{sync::Mutex, time::Instant};

mod registry;
mod scope;
pub use registry::RegistryNativeOwnerResolver;
use scope::BoundAuthorizer;

const MAX_TICKETS: usize = 256;
const TICKET_TTL: Duration = Duration::from_secs(20 * 60);

/// Deployment-owned peer binding, never deserialized from a worker. Every
/// returned authorizer MUST recheck the peer's current grants in the actual
/// owner transaction. Resolving the certificate once is not authorization.
pub struct NativeOwnerPeerScope<A> {
    pub worker_id: Uuid,
    pub authorizer: A,
}

#[async_trait]
pub trait NativeOwnerPeerResolver: Send + Sync + 'static {
    type Authorizer: NativeCandidateLeaseAuthorizer
        + NativeServerPublicationAuthorizer
        + NativeReleaseQualificationAuthorizer
        + NativeReleaseBundlePublicationAuthorizer
        + NativeReleaseAdmissionAuthorizer
        + 'static;

    async fn resolve(
        &self,
        peer: &PeerCertificateFingerprint,
    ) -> Result<NativeOwnerPeerScope<Self::Authorizer>, Status>;
    /// Resolve the assigned release identity into the stable owner-selected
    /// platform context. The per-peer transaction authorizer must recheck
    /// that exact assignment, context and permission at every owner fence.
    async fn release_context(
        &self,
        peer: &PeerCertificateFingerprint,
        request: &NativeOwnerReleaseRequest,
    ) -> Result<ModuleCommandContext, Status>;
}

#[derive(Clone)]
struct TicketEntry {
    peer: PeerCertificateFingerprint,
    wire: NativeOwnerBundleTicket,
    permit: Arc<NativeReleaseBundlePublication>,
    expires: Instant,
}

/// The host retains the sealed permit in a process-local bounded cache. A
/// restart or expired ticket cannot authorize another attempt: the owner
/// independently persists the exact signed payload reservation.
/// A signed bundle journal can still replay admission without a live ticket.
pub struct NativeBuildOwnerHost<R, V> {
    plane: ModuleControlPlane,
    resolver: R,
    verifier: Arc<V>,
    source: CasArchiveStore,
    tickets: Mutex<BTreeMap<Uuid, TicketEntry>>,
}

impl<R, V> NativeBuildOwnerHost<R, V>
where
    R: NativeOwnerPeerResolver,
    V: NativeServerPublicationVerifier
        + NativeReleaseEvidenceVerifier
        + NativeReleaseBundleVerifier
        + 'static,
{
    pub fn new(
        plane: ModuleControlPlane,
        resolver: R,
        verifier: Arc<V>,
        source: CasArchiveStore,
    ) -> Self {
        Self {
            plane,
            resolver,
            verifier,
            source,
            tickets: Mutex::new(BTreeMap::new()),
        }
    }

    async fn scope(
        &self,
        peer: &PeerCertificateFingerprint,
    ) -> Result<BoundAuthorizer<R::Authorizer>, Status> {
        let scope = self.resolver.resolve(peer).await?;
        if scope.worker_id.is_nil() {
            return Err(Status::permission_denied(
                "native worker mapping is invalid",
            ));
        }
        Ok(BoundAuthorizer(scope))
    }

    async fn qualification(
        &self,
        peer: &PeerCertificateFingerprint,
        request: &NativeOwnerReleaseRequest,
    ) -> Result<NativeReleaseQualificationCommand, Status> {
        request.validate()?;
        let context = self.resolver.release_context(peer, request).await?;
        if context.validate().is_err()
            || context.tenant_id.is_some()
            || context.idempotency_key != request.release_request_id
        {
            return Err(Status::permission_denied(
                "native release assignment context is unavailable",
            ));
        }
        Ok(NativeReleaseQualificationCommand {
            attempt_id: request.attempt_id,
            context,
            build_id: request.build_id,
            publication_id: request.publication_id,
            build_evidence: request.build_evidence.clone(),
            test_evidence: request.test_evidence.clone(),
        })
    }

    async fn find_assignment(
        &self,
        peer: &PeerCertificateFingerprint,
        request: &NativeOwnerReleaseRequest,
    ) -> Result<Option<TicketEntry>, Status> {
        let mut tickets = self.tickets.lock().await;
        tickets.retain(|_, entry| entry.expires > Instant::now());
        match tickets
            .values()
            .find(|entry| entry.wire.request.build_id == request.build_id)
        {
            Some(entry) if entry.peer == *peer && entry.wire.request == *request => {
                Ok(Some(entry.clone()))
            }
            Some(_) => Err(Status::failed_precondition(
                "native publication attempt requires reconciliation",
            )),
            None if tickets.len() >= MAX_TICKETS => Err(Status::resource_exhausted(
                "native publication ticket capacity reached",
            )),
            None => Ok(None),
        }
    }

    async fn insert_ticket(&self, entry: TicketEntry) -> Result<TicketEntry, Status> {
        let mut tickets = self.tickets.lock().await;
        tickets.retain(|_, entry| entry.expires > Instant::now());
        if let Some(previous) = tickets
            .values()
            .find(|previous| previous.wire.request.build_id == entry.wire.request.build_id)
        {
            if previous.peer == entry.peer
                && previous.wire.request == entry.wire.request
                && previous.wire.payload_digest == entry.wire.payload_digest
                && previous.wire.lease_id == entry.wire.lease_id
            {
                return Ok(previous.clone());
            }
            return Err(Status::failed_precondition(
                "native publication attempt requires reconciliation",
            ));
        }
        if tickets.len() >= MAX_TICKETS {
            return Err(Status::resource_exhausted(
                "native publication ticket capacity reached",
            ));
        }
        tickets.insert(entry.wire.ticket_id, entry.clone());
        Ok(entry)
    }

    async fn checked_ticket(
        &self,
        peer: &PeerCertificateFingerprint,
        entry: &TicketEntry,
    ) -> Result<(), Status> {
        if entry.peer != *peer || entry.expires <= Instant::now() {
            return Err(Status::permission_denied(
                "native publication ticket unavailable",
            ));
        }
        let scope = self.scope(peer).await?;
        let command = self.qualification(peer, &entry.wire.request).await?;
        if scope.0.worker_id != entry.wire.worker_id
            || &command != entry.permit.qualification().command()
        {
            return Err(Status::permission_denied(
                "native publication assignment changed",
            ));
        }
        let service = self.plane.native_release_qualification(
            scope,
            Arc::clone(&self.verifier),
            self.source.clone(),
        );
        service
            .ensure_bundle_publication_current(&entry.permit)
            .await
            .map_err(publication_status)?;
        if entry.expires <= Instant::now() {
            return Err(Status::failed_precondition(
                "native publication ticket expired",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl<R, V> NativeBuildOwnerPort for NativeBuildOwnerHost<R, V>
where
    R: NativeOwnerPeerResolver,
    V: NativeServerPublicationVerifier
        + NativeReleaseEvidenceVerifier
        + NativeReleaseBundleVerifier
        + 'static,
{
    async fn claim(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeCandidateLeaseRequest,
    ) -> Result<NativeCandidateWorkDescriptor, Status> {
        let scope = self.scope(peer).await?;
        self.plane
            .native_candidate_leases(scope, self.source.clone())
            .claim(request)
            .await
            .map_err(lease_status)?
            .descriptor()
            .map_err(lease_status)
    }
    async fn renew(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerRenewRequest,
    ) -> Result<NativeCandidateLease, Status> {
        let scope = self.scope(peer).await?;
        self.plane
            .native_candidate_leases(scope, self.source.clone())
            .renew(
                request.request,
                request.lease_id,
                request.observed_expires_at_ms,
            )
            .await
            .map_err(lease_status)
    }
    async fn reserve_server(
        &self,
        peer: &PeerCertificateFingerprint,
        intent: NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationConfirmation, Status> {
        let scope = self.scope(peer).await?;
        self.plane
            .native_server_publication(scope, Arc::clone(&self.verifier), self.source.clone())
            .reserve_publication(intent)
            .await
            .map_err(publication_status)
    }
    async fn check_server(
        &self,
        peer: &PeerCertificateFingerprint,
        intent: NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationConfirmation, Status> {
        let scope = self.scope(peer).await?;
        self.plane
            .native_server_publication(scope, Arc::clone(&self.verifier), self.source.clone())
            .check_publication(intent)
            .await
            .map_err(publication_status)
    }
    async fn record_server(
        &self,
        peer: &PeerCertificateFingerprint,
        command: NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationReceipt, Status> {
        let scope = self.scope(peer).await?;
        self.plane
            .native_server_publication(scope, Arc::clone(&self.verifier), self.source.clone())
            .record_verified(command)
            .await
            .map_err(publication_status)
    }
    async fn prepare_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerReleaseRequest,
    ) -> Result<NativeOwnerBundleTicket, Status> {
        let scope = self.scope(peer).await?;
        let command = self.qualification(peer, &request).await?;
        if let Some(entry) = self.find_assignment(peer, &request).await? {
            self.checked_ticket(peer, &entry).await?;
            return Ok(entry.wire);
        }
        let service = self.plane.native_release_qualification(
            scope,
            Arc::clone(&self.verifier),
            self.source.clone(),
        );
        let permit = Arc::new(
            service
                .prepare_bundle_publication(command)
                .await
                .map_err(publication_status)?,
        );
        let publication = permit.qualification().publication();
        let payload = permit.payload();
        let wire = NativeOwnerBundleTicket {
            ticket_id: Uuid::new_v4(),
            request: request.clone(),
            lease_id: publication.command.lease_id,
            worker_id: publication.authority.worker_id,
            payload_digest: sha2_local::digest(&payload.encode().map_err(publication_status)?),
            payload,
        };
        wire.validate_for(&request)?;
        let entry = self
            .insert_ticket(TicketEntry {
                peer: peer.clone(),
                wire,
                permit,
                expires: Instant::now() + TICKET_TTL,
            })
            .await?;
        // Concurrent insertion/revocation cannot authorize a stale returned ticket.
        self.checked_ticket(peer, &entry).await?;
        Ok(entry.wire)
    }
    async fn recheck_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerBundleRecheck,
    ) -> Result<NativeOwnerBundleConfirmation, Status> {
        let entry = {
            let tickets = self.tickets.lock().await;
            tickets
                .get(&request.ticket_id)
                .filter(|entry| {
                    entry.peer == *peer
                        && entry.wire.request == request.request
                        && entry.wire.payload_digest == request.payload_digest
                })
                .cloned()
                .ok_or_else(|| Status::permission_denied("native publication ticket unavailable"))?
        };
        self.checked_ticket(peer, &entry).await?;
        Ok(NativeOwnerBundleConfirmation {
            ticket_id: request.ticket_id,
            payload_digest: request.payload_digest,
        })
    }
    async fn admit_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerAdmitRequest,
    ) -> Result<NativeOwnerAdmissionReceipt, Status> {
        let scope = self.scope(peer).await?;
        let command = self.qualification(peer, &request.request).await?;
        let service = self.plane.native_release_qualification(
            scope,
            Arc::clone(&self.verifier),
            self.source.clone(),
        );
        let receipt = service
            .admit(NativeReleaseAdmissionCommand {
                qualification: command,
                bundle: request.bundle,
            })
            .await
            .map_err(publication_status)?;
        self.tickets
            .lock()
            .await
            .retain(|_, entry| entry.wire.request.build_id != request.request.build_id);
        Ok(NativeOwnerAdmissionReceipt {
            request: request.request,
            bundle: receipt.command.bundle,
            bundle_payload: receipt.bundle_payload,
            payload_digest: receipt.payload_digest,
        })
    }
}

fn lease_status(error: NativeCandidateLeaseError) -> Status {
    use NativeCandidateLeaseError as E;
    match error {
        E::Unauthorized => Status::permission_denied("native worker not authorized"),
        E::InvalidRequest | E::InvalidLease => {
            Status::invalid_argument("invalid native lease request")
        }
        E::Busy | E::RequestConflict | E::Expired | E::InputChanged => {
            Status::failed_precondition("native lease unavailable or changed")
        }
        E::Store(_) => Status::unavailable("native lease store unavailable"),
        E::Source(_) => Status::failed_precondition("native source unavailable or changed"),
    }
}
fn publication_status(error: NativeServerPublicationError) -> Status {
    use NativeServerPublicationError as E;
    match error {
        E::InvalidCommand => Status::invalid_argument("invalid native publication command"),
        E::Unauthorized => Status::permission_denied("native publication authority unavailable"),
        E::VerificationRejected
        | E::IntentConflict
        | E::Conflict
        | E::ReleaseConflict
        | E::Source(_) => {
            Status::failed_precondition("native evidence or current candidate rejected")
        }
        E::Store(_) | E::VerificationUnavailable | E::Materialization => {
            Status::unavailable("native owner verification unavailable")
        }
        E::Lease(error) => lease_status(error),
    }
}
