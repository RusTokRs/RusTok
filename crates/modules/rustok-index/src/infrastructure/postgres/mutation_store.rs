use rust_decimal::Decimal;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait, Value as SqlValue,
};
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::{EntityKey, IndexMutation, IndexValue, LocaleKey, SchemaRef, SchemaRegistry};

use super::source_job_lease::{live_lease_where, placeholder_prefix};
use super::{
    schema_registration::PostgresSchemaRegistrationStore,
    schema_registration::SchemaRegistrationError,
};

mod current_delivery;

const MAX_SOURCE_NAME_BYTES: usize = 128;
const MAX_DELIVERY_ID_BYTES: usize = 191;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationDelivery {
    source_name: String,
    delivery_id: String,
    mutation: IndexMutation,
}

impl MutationDelivery {
    pub fn new(
        source_name: impl Into<String>,
        delivery_id: impl Into<String>,
        mutation: IndexMutation,
    ) -> Result<Self, MutationStorageError> {
        let source_name = source_name.into();
        let delivery_id = delivery_id.into();
        validate_delivery_part("source name", &source_name, MAX_SOURCE_NAME_BYTES)?;
        validate_delivery_part("delivery id", &delivery_id, MAX_DELIVERY_ID_BYTES)?;
        Ok(Self {
            source_name,
            delivery_id,
            mutation,
        })
    }

    pub fn from_event(
        source_name: impl Into<String>,
        mutation: IndexMutation,
    ) -> Result<Self, MutationStorageError> {
        let delivery_id = mutation.event_id().to_string();
        Self::new(source_name, delivery_id, mutation)
    }

    pub fn source_name(&self) -> &str {
        &self.source_name
    }

    pub fn delivery_id(&self) -> &str {
        &self.delivery_id
    }

    pub fn mutation(&self) -> &IndexMutation {
        &self.mutation
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationApplyOutcome {
    Applied {
        source_version: u64,
    },
    Duplicate {
        source_version: u64,
    },
    StaleIgnored {
        incoming_source_version: u64,
        current_source_version: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MutationStorageError {
    #[error(transparent)]
    Validation(#[from] crate::RecordValidationError),
    #[error("invalid mutation delivery {field}: {reason}")]
    InvalidDelivery {
        field: &'static str,
        reason: &'static str,
    },
    #[error("mutation delivery identity was reused for a different payload")]
    DeliveryConflict,
    #[error("source published different Index content at the same revision")]
    SourceRevisionConflict,
    #[error("durable Index job no longer owns the mutation lease")]
    JobLeaseLost,
    #[error("mutation delivery is already in non-terminal state {state}")]
    DeliveryInProgress { state: String },
    #[error("mutation delivery was rejected previously")]
    DeliveryRejected,
    #[error("stored source version is invalid: {value}")]
    InvalidStoredSourceVersion { value: String },
    #[error("source version {source_version} exceeds the SQLite contract-test range")]
    SqliteSourceVersionOutOfRange { source_version: u64 },
    #[error("mutation payload serialization failed: {0}")]
    Serialization(String),
    #[error("mutation storage operation failed")]
    Storage(String),
    #[error("mutation lost entity-key serialization")]
    ConcurrentMutationConflict,
    #[error("mutation inbox completion lost ownership")]
    InboxCompletionLost,
}

#[derive(Clone)]
pub(super) struct JobMutationFence {
    pub(super) tenant_id: Uuid,
    pub(super) job_id: Uuid,
    pub(super) schema: SchemaRef,
    pub(super) locale: Option<LocaleKey>,
    pub(super) source_name: String,
    pub(super) worker_id: String,
    pub(super) attempt_count: u32,
    pub(super) kind: &'static str,
}

impl JobMutationFence {
    async fn assert_active(
        &self,
        transaction: &DatabaseTransaction,
        delivery: &MutationDelivery,
    ) -> Result<(), MutationStorageError> {
        let key = delivery.mutation().key();
        if key.tenant_id != self.tenant_id
            || key.schema != self.schema
            || self
                .locale
                .as_ref()
                .is_some_and(|locale| key.locale.as_ref() != Some(locale))
            || delivery.source_name() != self.source_name
        {
            return Err(MutationStorageError::JobLeaseLost);
        }
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;
        let lease = live_lease_where(backend, self.kind, 1, false);
        let owned = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                format!("SELECT job_id FROM index_jobs WHERE {lease}"),
                vec![
                    uuid_value(self.tenant_id, backend),
                    uuid_value(self.job_id, backend),
                    self.worker_id.clone().into(),
                    i64::from(self.attempt_count).into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        if owned.is_none() {
            return Err(MutationStorageError::JobLeaseLost);
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum SourceRefreshBatchError {
    #[error("source refresh batch is empty or outside its tenant or schema")]
    InvalidScope,
    #[error(transparent)]
    Schema(#[from] SchemaRegistrationError),
    #[error(transparent)]
    Mutation(#[from] MutationStorageError),
}

#[derive(Debug, Error)]
pub enum ProjectionBatchError {
    #[error("projection batch has an unknown schema or a mutation outside its tenant or schema")]
    InvalidScope,
    #[error(transparent)]
    Schema(#[from] SchemaRegistrationError),
    #[error(transparent)]
    Mutation(#[from] MutationStorageError),
}

#[derive(Clone)]
pub struct PostgresMutationStore {
    db: DatabaseConnection,
    fence: Option<JobMutationFence>,
}

impl PostgresMutationStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db, fence: None }
    }

    pub(super) fn with_job_fence(mut self, fence: JobMutationFence) -> Self {
        self.fence = Some(fence);
        self
    }

    /// Persists an owner snapshot batch before the caller acknowledges the transport.
    /// Prevalidate the entire batch; committed keys are safely replayable if a later
    /// mutation fails. The owner's immutable source event IDs are the inbox identities.
    pub async fn persist_source_refresh_batch(
        &self,
        registry: &SchemaRegistry,
        tenant_id: Uuid,
        schema: &crate::IndexSchema,
        source_name: &str,
        mutations: Vec<IndexMutation>,
    ) -> Result<(), SourceRefreshBatchError> {
        if mutations.is_empty()
            || mutations.iter().any(|mutation| {
                let key = mutation.key();
                key.tenant_id != tenant_id || key.schema != schema.reference
            })
        {
            return Err(SourceRefreshBatchError::InvalidScope);
        }
        let deliveries = mutations
            .into_iter()
            .map(|mutation| {
                registry.validate_mutation(&mutation)?;
                MutationDelivery::from_event(source_name, mutation)
            })
            .collect::<Result<Vec<_>, MutationStorageError>>()?;
        PostgresSchemaRegistrationStore::new(self.db.clone())
            .register(tenant_id, schema)
            .await?;
        for delivery in deliveries {
            self.apply(registry, &delivery).await?;
        }
        Ok(())
    }

    /// Registers the selected schema and applies its bounded projection batch
    /// with inbox receipts in a caller-owned PostgreSQL transaction. The caller
    /// binds the destination and rolls back on error. Empty batches register
    /// only the schema. A duplicate receipt is not a freshness proof; callers
    /// that acknowledge current materialization must also check current deliveries.
    pub async fn apply_projection_batch_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        registry: &SchemaRegistry,
        tenant_id: Uuid,
        schema_ref: &SchemaRef,
        deliveries: &[MutationDelivery],
    ) -> Result<Vec<MutationApplyOutcome>, ProjectionBatchError> {
        let schema = registry
            .get(schema_ref)
            .ok_or(ProjectionBatchError::InvalidScope)?;
        for delivery in deliveries {
            let mutation = delivery.mutation();
            let key = mutation.key();
            if key.tenant_id != tenant_id || &key.schema != schema_ref {
                return Err(ProjectionBatchError::InvalidScope);
            }
            registry
                .validate_mutation(mutation)
                .map_err(MutationStorageError::from)?;
        }
        PostgresSchemaRegistrationStore::new(self.db.clone())
            .register_in_mutation_transaction(transaction, tenant_id, &schema.schema)
            .await?;
        let mut outcomes = Vec::with_capacity(deliveries.len());
        for delivery in deliveries {
            outcomes.push(
                self.apply_in_transaction(transaction, registry, delivery)
                    .await?,
            );
        }
        Ok(outcomes)
    }

    pub async fn apply(
        &self,
        registry: &SchemaRegistry,
        delivery: &MutationDelivery,
    ) -> Result<MutationApplyOutcome, MutationStorageError> {
        let transaction = self.db.begin().await.map_err(storage_error)?;
        match self
            .apply_in_transaction(&transaction, registry, delivery)
            .await
        {
            Ok(outcome) => {
                transaction.commit().await.map_err(storage_error)?;
                Ok(outcome)
            }
            Err(error) => {
                transaction.rollback().await.map_err(storage_error)?;
                Err(error)
            }
        }
    }

    /// Applies a mutation and its durable inbox receipt inside a caller-owned
    /// transaction without committing it.
    ///
    /// Owners may use this boundary to atomically commit their terminal receipt
    /// and an exact Outbox consumer acknowledgement with the Index projection.
    /// The caller owns commit/rollback; any returned error must roll back the
    /// whole transaction. Job mutation fences are checked before and after the
    /// mutation exactly as they are in Self::apply.
    pub async fn apply_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        registry: &SchemaRegistry,
        delivery: &MutationDelivery,
    ) -> Result<MutationApplyOutcome, MutationStorageError> {
        registry.validate_mutation(delivery.mutation())?;
        let payload_hash = delivery_payload_hash(delivery.mutation())?;
        let record_fingerprint = revision_fingerprint(delivery.mutation())?;

        if let Some(fence) = &self.fence {
            fence.assert_active(transaction, delivery).await?;
        }
        let outcome = self
            .apply_mutation_in_transaction(
                transaction,
                registry,
                delivery,
                &payload_hash,
                &record_fingerprint,
            )
            .await?;
        if let Some(fence) = &self.fence {
            fence.assert_active(transaction, delivery).await?;
        }
        Ok(outcome)
    }

    /// Confirms that this exact mutation already has a durable terminal inbox receipt.
    ///
    /// The payload hash is recomputed from the mutation, so a reused delivery ID with
    /// different tenant, source, or payload is never treated as an existing receipt.
    pub async fn has_terminal_delivery(
        &self,
        delivery: &MutationDelivery,
    ) -> Result<bool, MutationStorageError> {
        Self::has_terminal_delivery_on(&self.db, delivery).await
    }

    /// Same exact Index receipt check on an already admitted owner transaction.
    pub async fn has_terminal_delivery_in_transaction(
        transaction: &DatabaseTransaction,
        delivery: &MutationDelivery,
    ) -> Result<bool, MutationStorageError> {
        Self::has_terminal_delivery_on(transaction, delivery).await
    }

    async fn has_terminal_delivery_on<C: ConnectionTrait>(
        connection: &C,
        delivery: &MutationDelivery,
    ) -> Result<bool, MutationStorageError> {
        validate_delivery_part("source name", delivery.source_name(), MAX_SOURCE_NAME_BYTES)?;
        validate_delivery_part("delivery id", delivery.delivery_id(), MAX_DELIVERY_ID_BYTES)?;
        if delivery.mutation().event_id().is_nil() || delivery.mutation().key().tenant_id.is_nil() {
            return Err(MutationStorageError::InvalidDelivery {
                field: "delivery identity",
                reason: "event and tenant IDs must not be nil",
            });
        }
        let payload_hash = delivery_payload_hash(delivery.mutation())?;
        let backend = connection.get_database_backend();
        ensure_supported_backend(backend)?;
        let (sql, values) = match backend {
            DbBackend::Postgres => (
                "SELECT 1 AS present FROM index_inbox WHERE tenant_id = $1 AND source_name = $2 AND delivery_id = $3 AND payload_hash = $4 AND state = 'applied' LIMIT 1",
                vec![
                    uuid_value(delivery.mutation().key().tenant_id, backend),
                    delivery.source_name().to_owned().into(),
                    delivery.delivery_id().to_owned().into(),
                    payload_hash.into(),
                ],
            ),
            DbBackend::Sqlite => (
                "SELECT 1 AS present FROM index_inbox WHERE tenant_id = ?1 AND source_name = ?2 AND delivery_id = ?3 AND payload_hash = ?4 AND state = 'applied' LIMIT 1",
                vec![
                    uuid_value(delivery.mutation().key().tenant_id, backend),
                    delivery.source_name().to_owned().into(),
                    delivery.delivery_id().to_owned().into(),
                    payload_hash.into(),
                ],
            ),
            backend => {
                return Err(MutationStorageError::Storage(format!(
                    "Index mutation storage does not support {backend:?}"
                )));
            }
        };
        Ok(connection
            .query_one_raw(Statement::from_sql_and_values(backend, sql, values))
            .await
            .map_err(storage_error)?
            .is_some())
    }

    /// Returns bounded, keyset-paginated terminal inbox identities for one source.
    ///
    /// This is intended for trusted startup backfill of Outbox consumer receipts.
    /// Only applied inbox rows are returned; callers must bind the source name to
    /// the owner contract and validate each delivery ID before using it.
    pub async fn terminal_delivery_identities_after(
        &self,
        source_name: &str,
        after: Option<(Uuid, String)>,
        limit: usize,
    ) -> Result<Vec<(Uuid, String)>, MutationStorageError> {
        validate_delivery_part("source name", source_name, MAX_SOURCE_NAME_BYTES)?;
        if !(1..=1_000).contains(&limit) {
            return Err(MutationStorageError::InvalidDelivery {
                field: "page limit",
                reason: "must be between 1 and 1000",
            });
        }
        if let Some((tenant_id, delivery_id)) = &after {
            if tenant_id.is_nil() {
                return Err(MutationStorageError::InvalidDelivery {
                    field: "after tenant id",
                    reason: "must not be nil",
                });
            }
            validate_delivery_part("after delivery id", delivery_id, MAX_DELIVERY_ID_BYTES)?;
        }
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let limit = i64::try_from(limit).map_err(storage_error)?;
        let (sql, values) = match (backend, after) {
            (DbBackend::Postgres, None) => (
                "SELECT tenant_id, delivery_id FROM index_inbox WHERE source_name = $1 AND state = 'applied' ORDER BY tenant_id, delivery_id LIMIT $2",
                vec![source_name.to_owned().into(), limit.into()],
            ),
            (DbBackend::Postgres, Some((tenant_id, delivery_id))) => (
                "SELECT tenant_id, delivery_id FROM index_inbox WHERE source_name = $1 AND state = 'applied' AND (tenant_id > $2 OR (tenant_id = $2 AND delivery_id > $3)) ORDER BY tenant_id, delivery_id LIMIT $4",
                vec![
                    source_name.to_owned().into(),
                    uuid_value(tenant_id, backend),
                    delivery_id.into(),
                    limit.into(),
                ],
            ),
            (DbBackend::Sqlite, None) => (
                "SELECT tenant_id, delivery_id FROM index_inbox WHERE source_name = ?1 AND state = 'applied' ORDER BY tenant_id, delivery_id LIMIT ?2",
                vec![source_name.to_owned().into(), limit.into()],
            ),
            (DbBackend::Sqlite, Some((tenant_id, delivery_id))) => (
                "SELECT tenant_id, delivery_id FROM index_inbox WHERE source_name = ?1 AND state = 'applied' AND (tenant_id > ?2 OR (tenant_id = ?2 AND delivery_id > ?3)) ORDER BY tenant_id, delivery_id LIMIT ?4",
                vec![
                    source_name.to_owned().into(),
                    uuid_value(tenant_id, backend),
                    delivery_id.into(),
                    limit.into(),
                ],
            ),
            (backend, _) => {
                return Err(MutationStorageError::Storage(format!(
                    "Index mutation storage does not support {backend:?}"
                )));
            }
        };
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(backend, sql, values))
            .await
            .map_err(storage_error)?;
        rows.into_iter()
            .map(|row| {
                let tenant_id = stored_uuid(&row, "tenant_id", backend)?;
                let delivery_id: String = row.try_get("", "delivery_id").map_err(storage_error)?;
                validate_delivery_part("stored delivery id", &delivery_id, MAX_DELIVERY_ID_BYTES)?;
                Ok((tenant_id, delivery_id))
            })
            .collect()
    }

    async fn apply_mutation_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        registry: &SchemaRegistry,
        delivery: &MutationDelivery,
        payload_hash: &str,
        record_fingerprint: &str,
    ) -> Result<MutationApplyOutcome, MutationStorageError> {
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;
        let mutation = delivery.mutation();
        let key = mutation.key();
        let source_version = mutation.source_version();
        let locale_key = key
            .locale
            .as_ref()
            .map_or_else(String::new, |locale| locale.as_str().to_owned());
        let mutation_kind = match mutation {
            IndexMutation::Upsert { .. } => "upsert",
            IndexMutation::Delete { .. } => "delete",
        };

        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                insert_inbox_sql(backend),
                vec![
                    uuid_value(key.tenant_id, backend),
                    delivery.source_name().to_owned().into(),
                    delivery.delivery_id().to_owned().into(),
                    mutation_kind.into(),
                    key.schema.module.as_str().to_owned().into(),
                    key.schema.entity.as_str().to_owned().into(),
                    i64::from(key.schema.version.get()).into(),
                    uuid_value(key.entity_id, backend),
                    locale_key.clone().into(),
                    source_version_value(source_version, backend)?,
                    payload_hash.to_owned().into(),
                ],
            ))
            .await
            .map_err(storage_error)?;

        if inserted.rows_affected() == 0 {
            return self
                .resolve_existing_delivery(transaction, delivery, payload_hash, backend)
                .await;
        }

        lock_entity_key(transaction, key, backend).await?;
        let registered = registry.get(&key.schema).ok_or_else(|| {
            MutationStorageError::Storage(
                "validated mutation schema disappeared from the registry".to_owned(),
            )
        })?;
        let schema_fingerprint = registered.fingerprint.to_string();
        if let Some(row) = self.current_record(transaction, mutation, backend).await? {
            let current_source_version = stored_source_version(&row)?;
            if current_source_version >= source_version {
                let outcome = if current_source_version == source_version {
                    let saved_fingerprint: String = row
                        .try_get("", "record_fingerprint")
                        .map_err(storage_error)?;
                    let saved_schema: String = row
                        .try_get("", "schema_fingerprint")
                        .map_err(storage_error)?;
                    if saved_fingerprint != record_fingerprint || saved_schema != schema_fingerprint
                    {
                        return Err(MutationStorageError::SourceRevisionConflict);
                    }
                    MutationApplyOutcome::Duplicate { source_version }
                } else {
                    MutationApplyOutcome::StaleIgnored {
                        incoming_source_version: source_version,
                        current_source_version,
                    }
                };
                self.complete_inbox(transaction, delivery, payload_hash, backend)
                    .await?;
                return Ok(outcome);
            }
        }

        self.delete_existing_links(transaction, mutation, backend)
            .await?;
        match mutation {
            IndexMutation::Upsert { record, .. } => {
                let payload = serde_json::to_value(&record.fields)
                    .map_err(|error| MutationStorageError::Serialization(error.to_string()))?;
                let applied = self
                    .upsert_entity(
                        transaction,
                        mutation,
                        &schema_fingerprint,
                        record_fingerprint,
                        Some(payload),
                        false,
                        backend,
                    )
                    .await?;
                if !applied {
                    return Err(MutationStorageError::ConcurrentMutationConflict);
                }
                self.insert_links(transaction, record, backend).await?;
            }
            IndexMutation::Delete { .. } => {
                let applied = self
                    .upsert_entity(
                        transaction,
                        mutation,
                        &schema_fingerprint,
                        record_fingerprint,
                        None,
                        true,
                        backend,
                    )
                    .await?;
                if !applied {
                    return Err(MutationStorageError::ConcurrentMutationConflict);
                }
            }
        }
        self.complete_inbox(transaction, delivery, payload_hash, backend)
            .await?;
        Ok(MutationApplyOutcome::Applied { source_version })
    }

    async fn resolve_existing_delivery(
        &self,
        transaction: &DatabaseTransaction,
        delivery: &MutationDelivery,
        payload_hash: &str,
        backend: DbBackend,
    ) -> Result<MutationApplyOutcome, MutationStorageError> {
        let key = delivery.mutation().key();
        let existing = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_inbox_sql(backend),
                vec![
                    uuid_value(key.tenant_id, backend),
                    delivery.source_name().to_owned().into(),
                    delivery.delivery_id().to_owned().into(),
                ],
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                MutationStorageError::Storage(
                    "inbox conflict row disappeared before it could be read".to_owned(),
                )
            })?;

        let stored_hash: String = existing
            .try_get("", "payload_hash")
            .map_err(storage_error)?;
        let stored_kind: String = existing
            .try_get("", "mutation_kind")
            .map_err(storage_error)?;
        let stored_module: String = existing.try_get("", "module_name").map_err(storage_error)?;
        let stored_entity: String = existing.try_get("", "entity_name").map_err(storage_error)?;
        let stored_schema_version: i64 = existing
            .try_get("", "schema_version_value")
            .map_err(storage_error)?;
        let stored_entity_id = stored_uuid(&existing, "entity_id", backend)?;
        let stored_locale: String = existing.try_get("", "locale_key").map_err(storage_error)?;
        let stored_source_version = stored_source_version(&existing)?;
        let state: String = existing.try_get("", "state").map_err(storage_error)?;

        let mutation_kind = match delivery.mutation() {
            IndexMutation::Upsert { .. } => "upsert",
            IndexMutation::Delete { .. } => "delete",
        };
        let locale_key = key
            .locale
            .as_ref()
            .map_or_else(String::new, |locale| locale.as_str().to_owned());
        if stored_hash != payload_hash
            || stored_kind != mutation_kind
            || stored_module != key.schema.module.as_str()
            || stored_entity != key.schema.entity.as_str()
            || stored_schema_version != i64::from(key.schema.version.get())
            || stored_entity_id != key.entity_id
            || stored_locale != locale_key
            || stored_source_version != delivery.mutation().source_version()
        {
            return Err(MutationStorageError::DeliveryConflict);
        }

        match state.as_str() {
            "applied" => Ok(MutationApplyOutcome::Duplicate {
                source_version: stored_source_version,
            }),
            "rejected" => Err(MutationStorageError::DeliveryRejected),
            _ => Err(MutationStorageError::DeliveryInProgress { state }),
        }
    }

    async fn current_record(
        &self,
        transaction: &DatabaseTransaction,
        mutation: &IndexMutation,
        backend: DbBackend,
    ) -> Result<Option<sea_orm::QueryResult>, MutationStorageError> {
        let key = mutation.key();
        let locale_key = key
            .locale
            .as_ref()
            .map_or_else(String::new, |locale| locale.as_str().to_owned());
        transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_entity_version_sql(backend),
                vec![
                    uuid_value(key.tenant_id, backend),
                    key.schema.module.as_str().to_owned().into(),
                    key.schema.entity.as_str().to_owned().into(),
                    i64::from(key.schema.version.get()).into(),
                    uuid_value(key.entity_id, backend),
                    locale_key.into(),
                ],
            ))
            .await
            .map_err(storage_error)
    }

    async fn delete_existing_links(
        &self,
        transaction: &DatabaseTransaction,
        mutation: &IndexMutation,
        backend: DbBackend,
    ) -> Result<(), MutationStorageError> {
        let key = mutation.key();
        let locale_key = key
            .locale
            .as_ref()
            .map_or_else(String::new, |locale| locale.as_str().to_owned());
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                delete_links_sql(backend),
                vec![
                    uuid_value(key.tenant_id, backend),
                    key.schema.module.as_str().to_owned().into(),
                    key.schema.entity.as_str().to_owned().into(),
                    i64::from(key.schema.version.get()).into(),
                    uuid_value(key.entity_id, backend),
                    locale_key.into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        Ok(())
    }

    async fn upsert_entity(
        &self,
        transaction: &DatabaseTransaction,
        mutation: &IndexMutation,
        schema_fingerprint: &str,
        record_fingerprint: &str,
        payload: Option<JsonValue>,
        is_deleted: bool,
        backend: DbBackend,
    ) -> Result<bool, MutationStorageError> {
        let key = mutation.key();
        let locale_key = key
            .locale
            .as_ref()
            .map_or_else(String::new, |locale| locale.as_str().to_owned());
        let payload = SqlValue::Json(payload.map(Box::new));
        let result = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                upsert_entity_sql(backend),
                vec![
                    uuid_value(key.tenant_id, backend),
                    key.schema.module.as_str().to_owned().into(),
                    key.schema.entity.as_str().to_owned().into(),
                    i64::from(key.schema.version.get()).into(),
                    uuid_value(key.entity_id, backend),
                    locale_key.into(),
                    source_version_value(mutation.source_version(), backend)?,
                    schema_fingerprint.to_owned().into(),
                    record_fingerprint.to_owned().into(),
                    payload,
                    is_deleted.into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        Ok(result.rows_affected() == 1)
    }

    async fn insert_links(
        &self,
        transaction: &DatabaseTransaction,
        record: &crate::IndexRecord,
        backend: DbBackend,
    ) -> Result<(), MutationStorageError> {
        let source_locale = record
            .key
            .locale
            .as_ref()
            .map_or_else(String::new, |locale| locale.as_str().to_owned());
        for link in &record.links {
            for (ordinal, target) in link.targets.iter().enumerate() {
                let target_locale = target
                    .locale
                    .as_ref()
                    .map_or_else(String::new, |locale| locale.as_str().to_owned());
                transaction
                    .execute_raw(Statement::from_sql_and_values(
                        backend,
                        insert_link_sql(backend),
                        vec![
                            uuid_value(record.key.tenant_id, backend),
                            record.key.schema.module.as_str().to_owned().into(),
                            record.key.schema.entity.as_str().to_owned().into(),
                            i64::from(record.key.schema.version.get()).into(),
                            uuid_value(record.key.entity_id, backend),
                            source_locale.clone().into(),
                            source_version_value(record.source_version, backend)?,
                            link.name.as_str().to_owned().into(),
                            i64::try_from(ordinal)
                                .map_err(|_| {
                                    MutationStorageError::Storage(
                                        "link ordinal exceeds database integer range".to_owned(),
                                    )
                                })?
                                .into(),
                            target.schema.module.as_str().to_owned().into(),
                            target.schema.entity.as_str().to_owned().into(),
                            i64::from(target.schema.version.get()).into(),
                            uuid_value(target.entity_id, backend),
                            target_locale.into(),
                        ],
                    ))
                    .await
                    .map_err(storage_error)?;
            }
        }
        Ok(())
    }

    async fn complete_inbox(
        &self,
        transaction: &DatabaseTransaction,
        delivery: &MutationDelivery,
        payload_hash: &str,
        backend: DbBackend,
    ) -> Result<(), MutationStorageError> {
        let key = delivery.mutation().key();
        let completed = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                complete_inbox_sql(backend),
                vec![
                    uuid_value(key.tenant_id, backend),
                    delivery.source_name().to_owned().into(),
                    delivery.delivery_id().to_owned().into(),
                    payload_hash.to_owned().into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        if completed.rows_affected() != 1 {
            return Err(MutationStorageError::InboxCompletionLost);
        }
        Ok(())
    }
}

pub(super) async fn lock_entity_key(
    transaction: &DatabaseTransaction,
    key: &EntityKey,
    backend: DbBackend,
) -> Result<(), MutationStorageError> {
    if backend == DbBackend::Sqlite {
        return Ok(());
    }
    let locale_key = key
        .locale
        .as_ref()
        .map_or_else(String::new, |locale| locale.as_str().to_owned());
    let lock_key = format!(
        "{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        key.tenant_id,
        key.schema.module.as_str(),
        key.schema.entity.as_str(),
        key.schema.version.get(),
        key.entity_id,
        locale_key,
    );
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend,
            "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
            vec![lock_key.into()],
        ))
        .await
        .map_err(storage_error)?;
    Ok(())
}

fn delivery_payload_hash(mutation: &IndexMutation) -> Result<String, MutationStorageError> {
    let payload = serde_json::to_vec(mutation)
        .map_err(|error| MutationStorageError::Serialization(error.to_string()))?;
    Ok(hex::encode(Sha256::digest(payload)))
}

fn revision_fingerprint(mutation: &IndexMutation) -> Result<String, MutationStorageError> {
    fn normalize(value: &mut IndexValue) {
        match value {
            IndexValue::Decimal(number) => *number = number.normalize(),
            IndexValue::List(values) => values.iter_mut().for_each(normalize),
            _ => {}
        }
    }
    // The key and revision are compared independently. Different transport paths may identify
    // the same source revision with different delivery IDs. Link target order is significant.
    let bytes = match mutation {
        IndexMutation::Upsert { record, .. } => {
            let mut fields = record.fields.clone();
            fields.values_mut().for_each(normalize);
            let mut links: Vec<_> = record
                .links
                .iter()
                .filter(|link| !link.targets.is_empty())
                .collect();
            links.sort_by(|left, right| left.name.cmp(&right.name));
            serde_json::to_vec(&("upsert", fields, links))
                .map_err(|error| MutationStorageError::Serialization(error.to_string()))?
        }
        IndexMutation::Delete { .. } => b"delete".to_vec(),
    };
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn validate_delivery_part(
    field: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<(), MutationStorageError> {
    if value.is_empty() {
        return Err(MutationStorageError::InvalidDelivery {
            field,
            reason: "must not be empty",
        });
    }
    if value.trim() != value {
        return Err(MutationStorageError::InvalidDelivery {
            field,
            reason: "must not contain leading or trailing whitespace",
        });
    }
    if value.len() > max_bytes {
        return Err(MutationStorageError::InvalidDelivery {
            field,
            reason: "exceeds the storage limit",
        });
    }
    if value.chars().any(char::is_control) {
        return Err(MutationStorageError::InvalidDelivery {
            field,
            reason: "must not contain control characters",
        });
    }
    Ok(())
}

fn ensure_supported_backend(backend: DbBackend) -> Result<(), MutationStorageError> {
    match backend {
        DbBackend::Postgres | DbBackend::Sqlite => Ok(()),
        backend => Err(MutationStorageError::Storage(format!(
            "Index mutation storage does not support {backend:?}"
        ))),
    }
}

fn storage_error(error: impl std::fmt::Display) -> MutationStorageError {
    MutationStorageError::Storage(error.to_string())
}

fn source_version_expression(backend: DbBackend, index: usize) -> String {
    format!("{}{index}", placeholder_prefix(backend))
}

fn uuid_value(value: Uuid, backend: DbBackend) -> SqlValue {
    match backend {
        DbBackend::Postgres => value.into(),
        DbBackend::Sqlite => value.to_string().into(),
        // INVARIANT: unsupported database backend was validated
        _ => unreachable!("unsupported database backend was validated"),
    }
}

fn source_version_value(
    source_version: u64,
    backend: DbBackend,
) -> Result<SqlValue, MutationStorageError> {
    match backend {
        DbBackend::Postgres => Ok(Decimal::from(source_version).into()),
        DbBackend::Sqlite => i64::try_from(source_version)
            .map(Into::into)
            .map_err(|_| MutationStorageError::SqliteSourceVersionOutOfRange { source_version }),
        // INVARIANT: unsupported database backend was validated
        _ => unreachable!("unsupported database backend was validated"),
    }
}

fn stored_uuid(
    row: &sea_orm::QueryResult,
    column: &str,
    backend: DbBackend,
) -> Result<Uuid, MutationStorageError> {
    match backend {
        DbBackend::Postgres => row.try_get("", column).map_err(storage_error),
        DbBackend::Sqlite => {
            let value: String = row.try_get("", column).map_err(storage_error)?;
            Uuid::parse_str(&value).map_err(storage_error)
        }
        // INVARIANT: unsupported database backend was validated
        _ => unreachable!("unsupported database backend was validated"),
    }
}

fn stored_source_version(row: &sea_orm::QueryResult) -> Result<u64, MutationStorageError> {
    let value: String = row
        .try_get("", "source_version_text")
        .map_err(storage_error)?;
    value
        .parse()
        .map_err(|_| MutationStorageError::InvalidStoredSourceVersion { value })
}

fn insert_inbox_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    let source_version = source_version_expression(backend, 10);
    format!(
        "INSERT INTO index_inbox (tenant_id, source_name, delivery_id, mutation_kind, module_name, entity_name, schema_version, entity_id, locale_key, source_version, payload_hash, state, attempt_count) VALUES ({prefix}1, {prefix}2, {prefix}3, {prefix}4, {prefix}5, {prefix}6, {prefix}7, {prefix}8, {prefix}9, {source_version}, {prefix}11, 'pending', 1) ON CONFLICT (tenant_id, source_name, delivery_id) DO NOTHING"
    )
}

fn select_inbox_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "SELECT mutation_kind, module_name, entity_name, CAST(schema_version AS BIGINT) AS schema_version_value, entity_id, locale_key, CAST(source_version AS TEXT) AS source_version_text, payload_hash, state FROM index_inbox WHERE tenant_id = {prefix}1 AND source_name = {prefix}2 AND delivery_id = {prefix}3 LIMIT 1"
    )
}

fn select_entity_version_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    let lock = match backend {
        DbBackend::Postgres => " FOR UPDATE",
        DbBackend::Sqlite => "",
        // INVARIANT: unsupported database backend was validated
        _ => unreachable!("unsupported database backend was validated"),
    };
    format!(
        "SELECT CAST(source_version AS TEXT) AS source_version_text, schema_fingerprint, record_fingerprint FROM index_entities WHERE tenant_id = {prefix}1 AND module_name = {prefix}2 AND entity_name = {prefix}3 AND schema_version = {prefix}4 AND entity_id = {prefix}5 AND locale_key = {prefix}6{lock}"
    )
}

fn delete_links_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "DELETE FROM index_links WHERE tenant_id = {prefix}1 AND source_module = {prefix}2 AND source_entity = {prefix}3 AND source_schema_version = {prefix}4 AND source_entity_id = {prefix}5 AND source_locale_key = {prefix}6"
    )
}

fn upsert_entity_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    let source_version = source_version_expression(backend, 7);
    format!(
        "INSERT INTO index_entities (tenant_id, module_name, entity_name, schema_version, entity_id, locale_key, source_version, schema_fingerprint, record_fingerprint, payload, is_deleted) VALUES ({prefix}1, {prefix}2, {prefix}3, {prefix}4, {prefix}5, {prefix}6, {source_version}, {prefix}8, {prefix}9, {prefix}10, {prefix}11) ON CONFLICT (tenant_id, module_name, entity_name, schema_version, entity_id, locale_key) DO UPDATE SET source_version = excluded.source_version, schema_fingerprint = excluded.schema_fingerprint, record_fingerprint = excluded.record_fingerprint, payload = excluded.payload, is_deleted = excluded.is_deleted, updated_at = CURRENT_TIMESTAMP WHERE excluded.source_version > index_entities.source_version"
    )
}

fn insert_link_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    let source_version = source_version_expression(backend, 7);
    format!(
        "INSERT INTO index_links (tenant_id, source_module, source_entity, source_schema_version, source_entity_id, source_locale_key, source_version, link_name, ordinal, target_module, target_entity, target_schema_version, target_entity_id, target_locale_key) VALUES ({prefix}1, {prefix}2, {prefix}3, {prefix}4, {prefix}5, {prefix}6, {source_version}, {prefix}8, {prefix}9, {prefix}10, {prefix}11, {prefix}12, {prefix}13, {prefix}14)"
    )
}

fn complete_inbox_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "UPDATE index_inbox SET state = 'applied', completed_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP, lease_owner = NULL, lease_expires_at = NULL, error_code = NULL, error_details = NULL WHERE tenant_id = {prefix}1 AND source_name = {prefix}2 AND delivery_id = {prefix}3 AND payload_hash = {prefix}4 AND state = 'pending'"
    )
}
