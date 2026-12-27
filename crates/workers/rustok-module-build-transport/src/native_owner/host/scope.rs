//! Prevent a misconfigured per-peer authorizer from returning another worker's
//! grant. Verify the identity before owner transactions can mutate a receipt.
use super::*;
use rustok_modules::{NativeReleaseQualificationAuthority, NativeServerPublicationAuthority};
use sea_orm::DatabaseTransaction;

pub(super) struct BoundAuthorizer<A>(pub(super) NativeOwnerPeerScope<A>);

impl<A> BoundAuthorizer<A> {
    fn check(
        &self,
        authority: NativeServerPublicationAuthority,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        if authority.worker_id != self.0.worker_id {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        Ok(authority)
    }
    fn check_release(
        &self,
        authority: NativeReleaseQualificationAuthority,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        if authority.publication.worker_id != self.0.worker_id {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        Ok(authority)
    }
}

#[async_trait]
impl<A: NativeCandidateLeaseAuthorizer> NativeCandidateLeaseAuthorizer for BoundAuthorizer<A> {
    async fn authorize_native_candidate_lease(
        &self,
        tx: &DatabaseTransaction,
        request: &NativeCandidateLeaseRequest,
    ) -> Result<Uuid, NativeCandidateLeaseError> {
        let worker = self
            .0
            .authorizer
            .authorize_native_candidate_lease(tx, request)
            .await?;
        if worker != self.0.worker_id {
            return Err(NativeCandidateLeaseError::Unauthorized);
        }
        Ok(worker)
    }
}
#[async_trait]
impl<A: NativeServerPublicationAuthorizer> NativeServerPublicationAuthorizer
    for BoundAuthorizer<A>
{
    async fn authorize_publication_intent(
        &self,
        tx: &DatabaseTransaction,
        intent: &NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        self.check(
            self.0
                .authorizer
                .authorize_publication_intent(tx, intent)
                .await?,
        )
    }
    async fn authorize_publication(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        self.check(self.0.authorizer.authorize_publication(tx, command).await?)
    }
}
#[async_trait]
impl<A: NativeReleaseQualificationAuthorizer> NativeReleaseQualificationAuthorizer
    for BoundAuthorizer<A>
{
    async fn authorize_qualification(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        self.check_release(
            self.0
                .authorizer
                .authorize_qualification(tx, command)
                .await?,
        )
    }
}
#[async_trait]
impl<A: NativeReleaseBundlePublicationAuthorizer> NativeReleaseBundlePublicationAuthorizer
    for BoundAuthorizer<A>
{
    async fn authorize_bundle_publication(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        self.check_release(
            self.0
                .authorizer
                .authorize_bundle_publication(tx, command)
                .await?,
        )
    }
}
#[async_trait]
impl<A: NativeReleaseAdmissionAuthorizer> NativeReleaseAdmissionAuthorizer for BoundAuthorizer<A> {
    async fn authorize_admission(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseAdmissionCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        self.check_release(self.0.authorizer.authorize_admission(tx, command).await?)
    }
}
