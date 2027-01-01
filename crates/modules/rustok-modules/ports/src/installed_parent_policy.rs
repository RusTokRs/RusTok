//! Owner-selected installed-parent policy for imported Alloy drafts.
use std::sync::Arc;

use async_trait::async_trait;
use rustok_sandbox::SandboxPolicy;
use thiserror::Error;
use uuid::Uuid;

use crate::ArtifactReleaseRef;

/// A read-only, coherent observation of the effective installation and its
/// admitted policy. None for a scope denotes platform ownership, not an
/// absent tenant selection. This is evidence of a read, not a durable lease.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledParentPolicy {
    pub tenant_id: Uuid,
    pub release: ArtifactReleaseRef,
    pub installation_id: Uuid,
    pub installation_tenant_id: Option<Uuid>,
    pub policy_tenant_id: Option<Uuid>,
    pub admission_revision: u64,
    pub capability_grant_revision: u64,
    pub policy_grant_revision: u64,
    pub policy: SandboxPolicy,
}

impl InstalledParentPolicy {
    pub fn matches_parent(&self, tenant_id: Uuid, release: &ArtifactReleaseRef) -> bool {
        !tenant_id.is_nil()
            && self.tenant_id == tenant_id
            && &self.release == release
            && release.validate().is_ok()
            && !self.installation_id.is_nil()
            && self.admission_revision > 0
            && self.capability_grant_revision > 0
            && self.policy_grant_revision == self.capability_grant_revision
            && match self.installation_tenant_id {
                Some(installation_tenant) => {
                    installation_tenant == tenant_id && self.policy_tenant_id == Some(tenant_id)
                }
                None => self.policy_tenant_id.is_none_or(|id| id == tenant_id),
            }
    }
}

/// Host-selected policy lookup. Alloy cannot construct an installation or
/// infer policy grants from artifact declarations.
#[async_trait]
pub trait AlloyImportedDraftPolicyProvider: Send + Sync {
    async fn resolve_policy(
        &self,
        tenant_id: Uuid,
        parent_release: &ArtifactReleaseRef,
    ) -> Result<InstalledParentPolicy, AlloyImportedDraftPolicyError>;
}

#[derive(Clone)]
pub struct AlloyImportedDraftPolicyProviderHandle(pub Arc<dyn AlloyImportedDraftPolicyProvider>);

/// Owner details remain private to the provider.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AlloyImportedDraftPolicyError {
    #[error("the imported draft's installed parent policy is unavailable")]
    Unavailable,
}
