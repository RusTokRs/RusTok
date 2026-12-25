use super::{PostgresMutationStore, PostgresSchemaRegistrationStore};
use crate::SchemaRegistry;
use async_trait::async_trait;
use rustok_index_ports::{
    IndexMutationProjectionPort, IndexProjectionFactoryError, IndexSchema,
    MAX_MUTATION_SOURCE_NAME_BYTES, MutationApplyOutcome, MutationDelivery, MutationStorageError,
    SchemaRegistrationError, validate_mutation_delivery_part,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use std::sync::Arc;
use uuid::Uuid;

struct NativeIndexMutationProjection {
    source: String,
    schema: IndexSchema,
    registry: SchemaRegistry,
    schema_store: PostgresSchemaRegistrationStore,
    store: PostgresMutationStore,
}

impl NativeIndexMutationProjection {
    fn require_scope(&self, delivery: &MutationDelivery) -> Result<(), MutationStorageError> {
        if delivery.source_name() != self.source
            || delivery.mutation().key().schema != self.schema.reference
        {
            return Err(MutationStorageError::InvalidDelivery {
                field: "selected source/schema",
                reason: "does not match the selected projection",
            });
        }
        Ok(())
    }
}

pub fn in_process_index_mutation_projection(
    db: DatabaseConnection,
    schema: IndexSchema,
    source: String,
) -> Result<Arc<dyn IndexMutationProjectionPort<DatabaseTransaction>>, IndexProjectionFactoryError>
{
    validate_mutation_delivery_part("source name", &source, MAX_MUTATION_SOURCE_NAME_BYTES)?;
    let mut registry = SchemaRegistry::new();
    registry.register(schema.clone())?;
    Ok(Arc::new(NativeIndexMutationProjection {
        source,
        schema,
        registry,
        schema_store: PostgresSchemaRegistrationStore::new(db.clone()),
        store: PostgresMutationStore::new(db),
    }))
}

#[async_trait]
impl IndexMutationProjectionPort<DatabaseTransaction> for NativeIndexMutationProjection {
    async fn register_tenant_schema(&self, tenant_id: Uuid) -> Result<(), SchemaRegistrationError> {
        self.schema_store
            .register(tenant_id, &self.schema)
            .await
            .map(|_| ())
    }
    async fn apply(
        &self,
        delivery: &MutationDelivery,
    ) -> Result<MutationApplyOutcome, MutationStorageError> {
        self.require_scope(delivery)?;
        self.store.apply(&self.registry, delivery).await
    }
    async fn apply_on(
        &self,
        transaction: &DatabaseTransaction,
        delivery: &MutationDelivery,
    ) -> Result<MutationApplyOutcome, MutationStorageError> {
        self.require_scope(delivery)?;
        self.store
            .apply_in_transaction(transaction, &self.registry, delivery)
            .await
    }
    async fn has_terminal_delivery(
        &self,
        delivery: &MutationDelivery,
    ) -> Result<bool, MutationStorageError> {
        self.require_scope(delivery)?;
        self.store.has_terminal_delivery(delivery).await
    }
    async fn has_terminal_delivery_on(
        &self,
        transaction: &DatabaseTransaction,
        delivery: &MutationDelivery,
    ) -> Result<bool, MutationStorageError> {
        self.require_scope(delivery)?;
        PostgresMutationStore::has_terminal_delivery_in_transaction(transaction, delivery).await
    }
    async fn terminal_delivery_identities_after(
        &self,
        after: Option<(Uuid, String)>,
        limit: usize,
    ) -> Result<Vec<(Uuid, String)>, MutationStorageError> {
        self.store
            .terminal_delivery_identities_after(&self.source, after, limit)
            .await
    }
}
