//! Narrow public Auth owner contracts; no credential engine, SQL or secret model.
use async_trait::async_trait;
use rustok_api::PortError;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthApplicationOption {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub app_type: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthApplicationDirectory {
    pub namespace_id: Uuid,
    pub options: Vec<OAuthApplicationOption>,
}

impl OAuthApplicationDirectory {
    pub fn verify_scope(&self, namespace_id: Uuid) -> Result<(), PortError> {
        let mut ids = HashSet::with_capacity(self.options.len());
        if namespace_id.is_nil()
            || self.namespace_id != namespace_id
            || self
                .options
                .iter()
                .any(|item| item.id.is_nil() || !item.is_active || !ids.insert(item.id))
        {
            return Err(PortError::invariant_violation(
                "auth.oauth_directory_scope_invalid",
                "OAuth application directory is inconsistent",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthApplicationIdentity {
    pub namespace_id: Uuid,
    pub client_id: Uuid,
    pub app_id: Uuid,
}

impl OAuthApplicationIdentity {
    pub fn verify_scope(&self, namespace_id: Uuid, client_id: Uuid) -> Result<(), PortError> {
        if namespace_id.is_nil()
            || client_id.is_nil()
            || self.namespace_id != namespace_id
            || self.client_id != client_id
            || self.app_id.is_nil()
        {
            return Err(PortError::invariant_violation(
                "auth.oauth_identity_scope_invalid",
                "OAuth application identity is inconsistent",
            ));
        }
        Ok(())
    }
}

/// Trusted host read boundary. The caller must already admit the namespace
/// and read permission or authenticated client evidence. This is not an
/// authentication endpoint or an independently exposed directory.
#[async_trait]
pub trait OAuthApplicationReadPort: Send + Sync {
    async fn read_active_oauth_application_options(
        &self,
        namespace_id: Uuid,
        requested_locale: Option<&str>,
        fallback_locale: Option<&str>,
    ) -> Result<OAuthApplicationDirectory, PortError>;
    async fn read_active_oauth_application_id_by_client(
        &self,
        namespace_id: Uuid,
        client_id: Uuid,
    ) -> Result<Option<OAuthApplicationIdentity>, PortError>;
}

pub type SharedOAuthApplicationReadPort = Arc<dyn OAuthApplicationReadPort>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthApplicationReference {
    pub namespace_id: Uuid,
    pub app_id: Uuid,
}

impl OAuthApplicationReference {
    pub fn matches(&self, namespace_id: Uuid, app_id: Uuid) -> bool {
        !namespace_id.is_nil()
            && !app_id.is_nil()
            && self.namespace_id == namespace_id
            && self.app_id == app_id
    }
}

/// Verify the exact, ordered proof for all distinct parents. An absent or
/// substituted parent cannot authorize a cascading consumer write.
pub fn verify_pinned_oauth_applications(
    namespace_id: Uuid,
    app_ids: &[Uuid],
    proofs: &[OAuthApplicationReference],
) -> bool {
    let mut ids = app_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    !namespace_id.is_nil()
        && ids.len() == proofs.len()
        && ids
            .iter()
            .zip(proofs)
            .all(|(id, proof)| proof.matches(namespace_id, *id))
}

/// Co-located transaction participant. The admitted caller supplies its
/// existing transaction and trusted namespace. The provider must use that
/// exact transaction without beginning, committing or rolling it back.
/// Active admission holds a non-waiting share lock; pinning existing parents
/// (including revoked or inactive) holds ordered key-share locks. No remote
/// transaction or credential authority is implied by this contract.
#[async_trait]
pub trait OAuthApplicationReferencePort: Send + Sync {
    type Transaction: Sync;
    type StorageError: Send;
    async fn lock_active_oauth_application(
        &self,
        txn: &Self::Transaction,
        namespace_id: Uuid,
        app_id: Uuid,
    ) -> Result<Option<OAuthApplicationReference>, Self::StorageError>;
    async fn pin_oauth_application_references(
        &self,
        txn: &Self::Transaction,
        namespace_id: Uuid,
        app_ids: &[Uuid],
    ) -> Result<Option<Vec<OAuthApplicationReference>>, Self::StorageError>;
}

pub type SharedOAuthApplicationReferencePort<T, E> =
    Arc<dyn OAuthApplicationReferencePort<Transaction = T, StorageError = E>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_and_exact_parent_proofs_reject_substitution() {
        let namespace = Uuid::new_v4();
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let proofs = [
            OAuthApplicationReference {
                namespace_id: namespace,
                app_id: a,
            },
            OAuthApplicationReference {
                namespace_id: namespace,
                app_id: b,
            },
        ];
        assert!(verify_pinned_oauth_applications(
            namespace,
            &[b, a, a],
            &proofs
        ));
        assert!(!verify_pinned_oauth_applications(
            namespace,
            &[a, b],
            &proofs[..1]
        ));
        assert!(!verify_pinned_oauth_applications(
            namespace,
            &[a, b],
            &[proofs[1].clone(), proofs[0].clone()]
        ));
        assert!(!verify_pinned_oauth_applications(
            Uuid::new_v4(),
            &[a, b],
            &proofs
        ));
        let identity = OAuthApplicationIdentity {
            namespace_id: namespace,
            client_id: a,
            app_id: b,
        };
        assert!(identity.verify_scope(namespace, a).is_ok());
        assert!(identity.verify_scope(namespace, b).is_err());
        assert!(identity.verify_scope(Uuid::new_v4(), a).is_err());
        let option = OAuthApplicationOption {
            id: a,
            slug: "app".into(),
            name: "App".into(),
            app_type: "storefront".into(),
            is_active: true,
        };
        let directory = OAuthApplicationDirectory {
            namespace_id: namespace,
            options: vec![option.clone()],
        };
        assert!(directory.verify_scope(namespace).is_ok());
        assert!(directory.verify_scope(Uuid::new_v4()).is_err());
        let duplicate = OAuthApplicationDirectory {
            options: vec![option.clone(), option],
            ..directory
        };
        assert!(duplicate.verify_scope(namespace).is_err());
    }
}
