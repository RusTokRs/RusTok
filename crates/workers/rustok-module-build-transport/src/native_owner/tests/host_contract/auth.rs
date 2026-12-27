use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Grants {
    pub(super) worker: Uuid,
    pub(super) candidate: Uuid,
    pub(super) context: ModuleCommandContext,
    pub(super) live: AtomicBool,
    pub(super) signing: AtomicBool,
    pub(super) admission: AtomicBool,
    pub(super) policy: Mutex<Option<NativeReleaseQualificationAuthority>>,
}

#[derive(Clone)]
pub(super) struct Auth(pub(super) Arc<Grants>);
impl Auth {
    fn require(
        &self,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        if !self.0.live.load(Ordering::SeqCst)
            || command.build_id != self.0.candidate
            || command.context != self.0.context
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        self.0
            .policy
            .lock()
            .unwrap()
            .clone()
            .ok_or(NativeServerPublicationError::Unauthorized)
    }
}
#[async_trait]
impl NativeCandidateLeaseAuthorizer for Auth {
    async fn authorize_native_candidate_lease(
        &self,
        _: &DatabaseTransaction,
        request: &NativeCandidateLeaseRequest,
    ) -> Result<Uuid, NativeCandidateLeaseError> {
        if self.0.live.load(Ordering::SeqCst) && request.build_id == self.0.candidate {
            Ok(self.0.worker)
        } else {
            Err(NativeCandidateLeaseError::Unauthorized)
        }
    }
}
#[async_trait]
impl NativeServerPublicationAuthorizer for Auth {
    async fn authorize_publication_intent(
        &self,
        _: &DatabaseTransaction,
        intent: &rustok_modules::NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        if !self.0.live.load(Ordering::SeqCst) || intent.lease_request.build_id != self.0.candidate
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        self.0
            .policy
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.publication.clone())
            .ok_or(NativeServerPublicationError::Unauthorized)
    }
    async fn authorize_publication(
        &self,
        _: &DatabaseTransaction,
        command: &NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        if !self.0.live.load(Ordering::SeqCst) || command.lease_request.build_id != self.0.candidate
        {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        self.0
            .policy
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.publication.clone())
            .ok_or(NativeServerPublicationError::Unauthorized)
    }
}
#[async_trait]
impl NativeReleaseQualificationAuthorizer for Auth {
    async fn authorize_qualification(
        &self,
        _: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        self.require(command)
    }
}
#[async_trait]
impl NativeReleaseBundlePublicationAuthorizer for Auth {
    async fn authorize_bundle_publication(
        &self,
        _: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        if !self.0.signing.load(Ordering::SeqCst) {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        self.require(command)
    }
}
#[async_trait]
impl NativeReleaseAdmissionAuthorizer for Auth {
    async fn authorize_admission(
        &self,
        _: &DatabaseTransaction,
        command: &NativeReleaseAdmissionCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        if !self.0.admission.load(Ordering::SeqCst) {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        self.require(&command.qualification)
    }
}

pub(super) struct Resolver {
    pub(super) primary: PeerCertificateFingerprint,
    pub(super) other: PeerCertificateFingerprint,
    pub(super) auth: Auth,
    pub(super) other_worker: Uuid,
}
#[async_trait]
impl NativeOwnerPeerResolver for Resolver {
    type Authorizer = Auth;
    async fn resolve(
        &self,
        peer: &PeerCertificateFingerprint,
    ) -> Result<NativeOwnerPeerScope<Auth>, Status> {
        let worker_id = if peer == &self.primary {
            self.auth.0.worker
        } else if peer == &self.other {
            self.other_worker
        } else {
            return Err(Status::permission_denied("unknown fixture peer"));
        };
        // Other is deliberately mapped to a different worker while its
        // wrapped fixture authorizer returns primary: production scope must
        // reject this inconsistent grant before owner settlement.
        Ok(NativeOwnerPeerScope {
            worker_id,
            authorizer: self.auth.clone(),
        })
    }
    async fn release_context(
        &self,
        peer: &PeerCertificateFingerprint,
        request: &NativeOwnerReleaseRequest,
    ) -> Result<ModuleCommandContext, Status> {
        if peer != &self.primary
            || request.build_id != self.auth.0.candidate
            || request.release_request_id != self.auth.0.context.idempotency_key
        {
            return Err(Status::permission_denied(
                "release assignment not mapped to fixture peer",
            ));
        }
        Ok(self.auth.0.context.clone())
    }
}
