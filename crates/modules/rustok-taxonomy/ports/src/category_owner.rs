//! Native Category owner identity/revision and lifecycle collaborator contracts.
//! Transaction type is supplied by the selected backend; no ORM in the package.
use async_trait::async_trait;
use rustok_api::PortError;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;

pub const MAX_TAXONOMY_CATEGORY_OWNER_PAGE: u16 = 200;

#[async_trait]
pub trait TaxonomyCategoryDeleteCleanupPort<T: Sync, E>: Send + Sync {
    /// Caller owns the Category lock and transaction. Capability cleanup must
    /// complete before the canonical row is deleted, including disabled data.
    async fn cleanup_in_tx(&self, tx: &T, tenant_id: Uuid, category_id: Uuid) -> Result<(), E>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxonomyCategoryRevisionProof {
    pub tenant_id: Uuid,
    pub category_id: Uuid,
    pub revision: i64,
}
fn invalid_proof() -> PortError {
    PortError::invariant_violation(
        "taxonomy.category_revision_proof_invalid",
        "Category owner revision evidence is invalid",
    )
}
impl TaxonomyCategoryRevisionProof {
    pub fn verify(&self, tenant_id: Uuid, category_id: Uuid) -> Result<(), PortError> {
        if tenant_id.is_nil()
            || category_id.is_nil()
            || self.tenant_id != tenant_id
            || self.category_id != category_id
            || self.revision <= 0
        {
            return Err(invalid_proof());
        }
        Ok(())
    }
    pub fn verify_advanced(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        expected: i64,
    ) -> Result<(), PortError> {
        self.verify(tenant_id, category_id)?;
        if expected.checked_add(1) != Some(self.revision) || expected <= 0 {
            return Err(invalid_proof());
        }
        Ok(())
    }
}

pub fn validate_category_revision_ids(tenant_id: Uuid, ids: &[Uuid]) -> Result<(), PortError> {
    let mut seen = HashSet::new();
    if tenant_id.is_nil()
        || ids.len() > usize::from(MAX_TAXONOMY_CATEGORY_OWNER_PAGE)
        || ids.iter().any(|id| id.is_nil() || !seen.insert(*id))
    {
        return Err(PortError::validation(
            "taxonomy.category_revision_scope_invalid",
            "Category revision requires bounded distinct identities",
        ));
    }
    Ok(())
}
pub fn verify_category_revision_batch(
    tenant_id: Uuid,
    ids: &[Uuid],
    rows: &[TaxonomyCategoryRevisionProof],
) -> Result<(), PortError> {
    validate_category_revision_ids(tenant_id, ids)?;
    let allowed: HashSet<_> = ids.iter().copied().collect();
    let mut seen = HashSet::new();
    for row in rows {
        row.verify(tenant_id, row.category_id)?;
        if !allowed.contains(&row.category_id) || !seen.insert(row.category_id) {
            return Err(invalid_proof());
        }
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaxonomyCategoryRevisionPage {
    pub tenant_id: Uuid,
    pub after: Option<Uuid>,
    pub limit: u16,
    pub categories: Vec<TaxonomyCategoryRevisionProof>,
    pub next_after: Option<Uuid>,
}
impl TaxonomyCategoryRevisionPage {
    pub fn verify(
        &self,
        tenant_id: Uuid,
        after: Option<Uuid>,
        limit: u16,
    ) -> Result<(), PortError> {
        if tenant_id.is_nil()
            || after.is_some_and(|id| id.is_nil())
            || limit == 0
            || limit > MAX_TAXONOMY_CATEGORY_OWNER_PAGE
            || self.tenant_id != tenant_id
            || self.after != after
            || self.limit != limit
            || self.categories.len() > usize::from(limit)
        {
            return Err(invalid_proof());
        }
        let mut previous = after;
        for row in &self.categories {
            row.verify(tenant_id, row.category_id)?;
            if previous.is_some_and(|id| id >= row.category_id) {
                return Err(invalid_proof());
            }
            previous = Some(row.category_id);
        }
        if self.next_after.is_some()
            && (self.categories.len() != usize::from(limit) || self.next_after != previous)
        {
            return Err(invalid_proof());
        }
        Ok(())
    }
}

/// Native snapshot and revision serialization contract. No independent
/// transactions are allowed; callers verify every returned scope and revision.
#[async_trait]
pub trait TaxonomyCategoryRevisionPort<T: Sync>: Send + Sync {
    async fn read_on(
        &self,
        tx: &T,
        tenant_id: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<TaxonomyCategoryRevisionProof>, PortError>;
    async fn list_on(
        &self,
        tx: &T,
        tenant_id: Uuid,
        after: Option<Uuid>,
        limit: u16,
    ) -> Result<TaxonomyCategoryRevisionPage, PortError>;
    async fn lock_in_tx(
        &self,
        tx: &T,
        tenant_id: Uuid,
        category_id: Uuid,
    ) -> Result<TaxonomyCategoryRevisionProof, PortError>;
    async fn advance_in_tx(
        &self,
        tx: &T,
        tenant_id: Uuid,
        category_id: Uuid,
        expected: i64,
    ) -> Result<TaxonomyCategoryRevisionProof, PortError>;
}
pub type SharedTaxonomyCategoryRevisionPort<T> = Arc<dyn TaxonomyCategoryRevisionPort<T>>;
