use std::collections::HashSet;

use async_trait::async_trait;
use rustok_modules::{
    TrustVerificationDecision, TrustVerificationError, TrustVerificationRequest, TrustVerifier,
};
use thiserror::Error;

use crate::VerificationPolicy;

/// Worker orchestration seam. Concrete Cosign/SLSA/CycloneDX adapters are
/// injected by the process host and must not run in `apps/server`.
pub struct VerificationWorker<V> {
    verifier: V,
    policy: VerificationPolicy,
}

impl<V> std::fmt::Debug for VerificationWorker<V>
where
    V: std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerificationWorker")
            .field("verifier", &self.verifier)
            .field("policy", &self.policy)
            .finish()
    }
}

impl<V> VerificationWorker<V> {
    pub fn new(verifier: V, policy: VerificationPolicy) -> Result<Self, String> {
        policy.validate()?;
        Ok(Self { verifier, policy })
    }
}

#[async_trait]
impl<V> TrustVerifier for VerificationWorker<V>
where
    V: TrustVerifier,
{
    async fn verify(
        &self,
        request: TrustVerificationRequest,
    ) -> Result<TrustVerificationDecision, TrustVerificationError> {
        if request.reference.validate().is_err()
            || !self.policy.matches_repository(&request.reference)
        {
            return Err(TrustVerificationError::InvalidRequest(
                VerificationWorkerError::RepositoryDenied.to_string(),
            ));
        }
        if request.trust_policy_revision != self.policy.trust_policy_revision
            || request.capability_policy_revision != self.policy.capability_policy_revision
        {
            return Err(TrustVerificationError::InvalidRequest(
                VerificationWorkerError::PolicyRevisionMismatch.to_string(),
            ));
        }
        let decision = self.verifier.verify(request).await?;
        if !self.policy.signer_is_allowed(&decision.signer_identity) {
            return Err(TrustVerificationError::InvalidRequest(
                VerificationWorkerError::SignerDenied.to_string(),
            ));
        }
        if decision.trust_policy_revision != self.policy.trust_policy_revision
            || decision.capability_policy_revision != self.policy.capability_policy_revision
        {
            return Err(TrustVerificationError::InvalidRequest(
                VerificationWorkerError::PolicyRevisionMismatch.to_string(),
            ));
        }
        if !decision.admitted() {
            return Err(TrustVerificationError::InvalidRequest(
                VerificationWorkerError::RequiredEvidenceMissing.to_string(),
            ));
        }
        Ok(decision)
    }
}

/// One bounded deployment routing table. Repository identity, not the
/// requested revision or result signer, selects exactly one complete policy.
/// A rejected or unavailable route never invokes any other verifier.
pub struct VerificationRouter<V> {
    routes: Vec<VerificationWorker<V>>,
}

impl<V> VerificationRouter<V> {
    /// Validate the entire mounted routing table before constructing any
    /// external verifier. Each policy has its own verifier and trust cache.
    pub fn new(
        policies: Vec<VerificationPolicy>,
        mut build_verifier: impl FnMut(VerificationPolicy) -> Result<V, String>,
    ) -> Result<Self, String> {
        if policies.is_empty() || policies.len() > 32 {
            return Err("verification router requires 1..=32 policies".into());
        }
        let mut repositories = HashSet::new();
        for policy in &policies {
            policy.validate()?;
            for repository in &policy.repositories {
                if !repositories.insert(repository) {
                    return Err("verification repository belongs to multiple policies".into());
                }
            }
        }

        let routes = policies
            .into_iter()
            .map(|policy| {
                let verifier = build_verifier(policy.clone())?;
                VerificationWorker::new(verifier, policy)
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self { routes })
    }
}

#[async_trait]
impl<V: TrustVerifier> TrustVerifier for VerificationRouter<V> {
    async fn verify(
        &self,
        request: TrustVerificationRequest,
    ) -> Result<TrustVerificationDecision, TrustVerificationError> {
        let route = self
            .routes
            .iter()
            .find(|route| route.policy.matches_repository(&request.reference))
            .ok_or_else(|| {
                TrustVerificationError::InvalidRequest(
                    VerificationWorkerError::RepositoryDenied.to_string(),
                )
            })?;
        route.verify(request).await
    }
}

#[derive(Debug, Error)]
pub enum VerificationWorkerError {
    #[error("verification repository has no authorized trust policy")]
    RepositoryDenied,
    #[error("verification request policy revisions do not match worker policy")]
    PolicyRevisionMismatch,
    #[error("verification signer identity is not allowed")]
    SignerDenied,
    #[error(
        "verification decision lacks required signature, provenance, SBOM, license, or vulnerability evidence"
    )]
    RequiredEvidenceMissing,
}
