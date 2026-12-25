//! Native generic schema adapter over the one Flex definition store.
use async_trait::async_trait;
use flex_ports::{
    FieldDefinitionView, FlexAttachedSchema, FlexAttachedSchemaLease,
    FlexGenericSchemaTransactionPort, SharedFlexGenericSchemaTransactionPort,
    validate_generic_schema_scope,
};
use rustok_api::PortError;
use sea_orm::DatabaseTransaction;
use std::sync::Arc;
use uuid::Uuid;

struct NativeGenericSchema(flex_ports::FlexDonorRegistry);

pub fn in_process_generic_schema_transaction_port(
    donors: flex_ports::FlexDonorRegistry,
) -> SharedFlexGenericSchemaTransactionPort<DatabaseTransaction> {
    Arc::new(NativeGenericSchema(donors))
}

#[async_trait]
impl FlexGenericSchemaTransactionPort<DatabaseTransaction> for NativeGenericSchema {
    async fn read_on(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Result<FlexAttachedSchema, PortError> {
        validate_generic_schema_scope(tenant_id, entity_type)?;
        if !self.0.get(entity_type).is_some_and(|descriptor| {
            matches!(
                descriptor.storage,
                flex_ports::FlexDonorStorage::FlexValues
                    | flex_ports::FlexDonorStorage::OwnerAnnotations
            )
        }) {
            return Err(PortError::forbidden(
                "flex.donor_unregistered",
                "Generic definition donor is not registered",
            ));
        }
        let rows =
            crate::attached_definitions::read_active_definition_rows(tx, tenant_id, entity_type)
                .await
                .map_err(|err| {
                    tracing::warn!(%err, "Generic attached schema unavailable");
                    unavailable()
                })?;
        crate::attached_field_read::verified_schema(
            tenant_id,
            entity_type,
            rows.iter().map(FieldDefinitionView::from_source).collect(),
        )
    }

    async fn lock_in_tx(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Result<FlexAttachedSchemaLease, PortError> {
        validate_generic_schema_scope(tenant_id, entity_type)?;
        if !self.0.get(entity_type).is_some_and(|descriptor| {
            matches!(
                descriptor.storage,
                flex_ports::FlexDonorStorage::FlexValues
                    | flex_ports::FlexDonorStorage::OwnerAnnotations
            )
        }) {
            return Err(PortError::forbidden(
                "flex.donor_unregistered",
                "Generic definition donor is not registered",
            ));
        }
        let generation = crate::lock_field_definition_generation_in_tx(tx)
            .await
            .map_err(|err| {
                tracing::warn!(%err, "Generic attached schema fence unavailable");
                unavailable()
            })?;
        let schema = self.read_on(tx, tenant_id, entity_type).await?;
        let lease = FlexAttachedSchemaLease { generation, schema };
        lease.verify(tenant_id, entity_type)?;
        Ok(lease)
    }
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "flex.generic_schema_unavailable",
        "Generic attached schema is unavailable",
    )
}
