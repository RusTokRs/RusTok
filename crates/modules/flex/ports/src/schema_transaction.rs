//! Native generic definition authority; schema locks remain owned by Flex.
use async_trait::async_trait;
use rustok_api::PortError;
use std::sync::Arc;
use uuid::Uuid;

use crate::{FlexAttachedSchema, TAXONOMY_CATEGORY_ENTITY_TYPE};

pub const ACCOUNTING_DOCUMENT_ENTITY_TYPE: &str = "accounting.document";

/// Generation fences are not aggregate or Translation resource revisions.
#[derive(Clone, Debug, PartialEq)]
pub struct FlexAttachedSchemaLease {
    pub generation: i64,
    pub schema: FlexAttachedSchema,
}
impl FlexAttachedSchemaLease {
    pub fn verify(&self, tenant_id: Uuid, entity_type: &str) -> Result<(), PortError> {
        validate_generic_schema_scope(tenant_id, entity_type)?;
        if self.generation < 0 {
            return Err(PortError::invariant_violation(
                "flex.schema_generation_invalid",
                "Attached schema generation is invalid",
            ));
        }
        self.schema.verify_scope(tenant_id, entity_type)
    }
}

pub fn validate_generic_schema_scope(tenant_id: Uuid, entity_type: &str) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || !matches!(
            entity_type,
            ACCOUNTING_DOCUMENT_ENTITY_TYPE | TAXONOMY_CATEGORY_ENTITY_TYPE
        )
    {
        return Err(PortError::validation(
            "flex.generic_schema_scope_invalid",
            "Generic attached schema requires a registered tenant and donor",
        ));
    }
    Ok(())
}

/// Use an existing owner transaction. Read uses its consistent snapshot;
/// lock holds the shared schema-generation fence to commit. Acquire it before
/// locking an annotation or aggregate row; the participant never commits.
#[async_trait]
pub trait FlexGenericSchemaTransactionPort<T: Sync>: Send + Sync {
    async fn read_on(
        &self,
        tx: &T,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Result<FlexAttachedSchema, PortError>;
    async fn lock_in_tx(
        &self,
        tx: &T,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Result<FlexAttachedSchemaLease, PortError>;
}
pub type SharedFlexGenericSchemaTransactionPort<T> = Arc<dyn FlexGenericSchemaTransactionPort<T>>;
