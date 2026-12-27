//! Concrete trusted resolver of current owner database peer and assignment
//! records. The leaf fingerprint comes only from the mTLS service metadata.
use super::*;
use rustok_modules::{
    NativeOwnerAssignmentAuthorizer, NativeOwnerAuthorityRegistry, NativeOwnerRegistryError,
};

#[derive(Clone)]
pub struct RegistryNativeOwnerResolver {
    registry: NativeOwnerAuthorityRegistry,
}

impl RegistryNativeOwnerResolver {
    pub fn new(registry: NativeOwnerAuthorityRegistry) -> Self {
        Self { registry }
    }
}

fn status(error: NativeOwnerRegistryError) -> Status {
    match error {
        NativeOwnerRegistryError::Store(_) | NativeOwnerRegistryError::Clock(_) => {
            Status::unavailable("native owner authorization store unavailable")
        }
        _ => Status::permission_denied("native owner peer or assignment not authorized"),
    }
}

#[async_trait]
impl NativeOwnerPeerResolver for RegistryNativeOwnerResolver {
    type Authorizer = NativeOwnerAssignmentAuthorizer;

    async fn resolve(
        &self,
        peer: &PeerCertificateFingerprint,
    ) -> Result<NativeOwnerPeerScope<Self::Authorizer>, Status> {
        let authorizer = self.registry.resolve(peer.as_str()).await.map_err(status)?;
        Ok(NativeOwnerPeerScope {
            worker_id: authorizer.worker_id(),
            authorizer,
        })
    }

    async fn release_context(
        &self,
        peer: &PeerCertificateFingerprint,
        request: &NativeOwnerReleaseRequest,
    ) -> Result<ModuleCommandContext, Status> {
        self.registry
            .release_context(
                peer.as_str(),
                request.build_id,
                request.publication_id,
                request.release_request_id,
            )
            .await
            .map_err(status)
    }
}
