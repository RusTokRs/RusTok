//! Native storage contract for registered donors whose shared and localized values
//! are both Flex-owned. The caller admits and locks the canonical aggregate.
use async_trait::async_trait;
use rustok_api::PortError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

pub const TAXONOMY_CATEGORY_ENTITY_TYPE: &str = "taxonomy.category";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlexGenericDonor {
    TaxonomyCategory,
}
impl FlexGenericDonor {
    pub const fn entity_type(self) -> &'static str {
        match self {
            Self::TaxonomyCategory => TAXONOMY_CATEGORY_ENTITY_TYPE,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexGenericScope {
    pub tenant_id: Uuid,
    pub donor: FlexGenericDonor,
    pub entity_id: Uuid,
}
impl FlexGenericScope {
    pub fn validate(&self) -> Result<(), PortError> {
        if self.tenant_id.is_nil() || self.entity_id.is_nil() {
            return Err(PortError::validation(
                "flex.generic_scope_invalid",
                "Generic attached scope requires exact identities",
            ));
        }
        Ok(())
    }
}

fn invalid_proof() -> PortError {
    PortError::invariant_violation(
        "flex.generic_proof_mismatch",
        "Generic attached evidence does not match the requested operation",
    )
}

/// Native generation evidence is transaction-local, not a resource revision.
/// Acquire it before locking the donor owner row, then keep both locks to commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexGenericSchemaFence {
    pub tenant_id: Uuid,
    pub donor: FlexGenericDonor,
    pub generation: i64,
}
impl FlexGenericSchemaFence {
    pub fn verify(&self, scope: &FlexGenericScope) -> Result<(), PortError> {
        scope.validate()?;
        if self.tenant_id != scope.tenant_id || self.donor != scope.donor || self.generation < 0 {
            return Err(invalid_proof());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlexGenericReadProof {
    pub scope: FlexGenericScope,
    pub preferred_locale: String,
    pub fallback_locale: String,
    pub values: Option<Value>,
}
impl FlexGenericReadProof {
    pub fn verify(
        self,
        scope: &FlexGenericScope,
        preferred: &str,
        fallback: &str,
    ) -> Result<Option<Value>, PortError> {
        scope.validate()?;
        crate::validate_exact_attached_locale(preferred)?;
        crate::validate_exact_attached_locale(fallback)?;
        if &self.scope != scope
            || self.preferred_locale != preferred
            || self.fallback_locale != fallback
            || self.values.as_ref().is_some_and(|value| !value.is_object())
        {
            return Err(invalid_proof());
        }
        Ok(self.values)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FlexGenericWriteKind {
    Update,
    Clear,
    DeleteDonor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlexGenericWriteProof {
    pub scope: FlexGenericScope,
    pub kind: FlexGenericWriteKind,
    pub locale: Option<String>,
    /// Whether the owner-visible semantic values changed.
    pub changed: bool,
    /// The exact final tombstone if prior Translation state existed.
    pub tombstone_revision: Option<String>,
}
impl FlexGenericWriteProof {
    pub fn verify(
        self,
        scope: &FlexGenericScope,
        kind: FlexGenericWriteKind,
        locale: Option<&str>,
    ) -> Result<bool, PortError> {
        scope.validate()?;
        if let Some(locale) = locale {
            crate::validate_exact_attached_locale(locale)?;
        }
        if &self.scope != scope
            || self.kind != kind
            || self.locale.as_deref() != locale
            || (kind == FlexGenericWriteKind::Update) != locale.is_some()
            || self.tombstone_revision.as_ref().is_some_and(|revision| {
                kind != FlexGenericWriteKind::DeleteDonor
                    || revision
                        != &format!("deleted:{}:{}", scope.donor.entity_type(), scope.entity_id)
            })
        {
            return Err(invalid_proof());
        }
        Ok(self.changed)
    }
}

/// All methods operate on the caller's existing transaction. For writes the
/// caller must lock the canonical owner; for update acquire schema fence first.
/// Clear/delete deliberately do not acquire a schema lock after the owner lock:
/// they remove all data, not just fields in a current schema.
#[async_trait]
pub trait FlexGenericAttachedValuesTransactionPort<T: Sync>: Send + Sync {
    async fn lock_schema_in_tx(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericSchemaFence, PortError>;
    async fn read_on(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
        preferred_locale: &str,
        fallback_locale: &str,
    ) -> Result<FlexGenericReadProof, PortError>;
    async fn update_in_tx(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
        fence: &FlexGenericSchemaFence,
        locale: &str,
        payload: Option<Value>,
    ) -> Result<FlexGenericWriteProof, PortError>;
    async fn clear_in_tx(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericWriteProof, PortError>;
    async fn delete_donor_in_tx(
        &self,
        tx: &T,
        scope: &FlexGenericScope,
    ) -> Result<FlexGenericWriteProof, PortError>;
}
pub type SharedFlexGenericAttachedValuesTransactionPort<T> =
    Arc<dyn FlexGenericAttachedValuesTransactionPort<T>>;
