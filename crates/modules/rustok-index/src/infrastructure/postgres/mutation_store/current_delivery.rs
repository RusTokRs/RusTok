use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use serde_json::{Value as JsonValue, json};

use crate::{IndexMutation, SchemaRegistry};

use super::{
    MutationDelivery, MutationStorageError, PostgresMutationStore, delivery_payload_hash,
    revision_fingerprint, storage_error,
};

const RECEIPT_LOCK_BATCH: usize = 256;

impl PostgresMutationStore {
    /// A terminal receipt alone can describe a stale delivery. Verify and hold
    /// both the receipt and the matching current entity (including a tombstone).
    /// The caller owns the PostgreSQL destination, statement deadline and rollback
    /// on false or error. Locks cover only this transaction; contested rows fail
    /// immediately. No mutations or acknowledgements are written.
    pub async fn lock_current_deliveries_in_transaction(
        transaction: &DatabaseTransaction,
        registry: &SchemaRegistry,
        deliveries: &[MutationDelivery],
    ) -> Result<bool, MutationStorageError> {
        if transaction.get_database_backend() != DbBackend::Postgres {
            return Err(MutationStorageError::Storage(
                "current Index deliveries require PostgreSQL".to_owned(),
            ));
        }
        if deliveries.is_empty() {
            return Err(MutationStorageError::InvalidDelivery {
                field: "batch",
                reason: "current delivery evidence requires a nonempty batch",
            });
        }
        for batch in deliveries.chunks(RECEIPT_LOCK_BATCH) {
            let witnesses = batch
                .iter()
                .map(|delivery| {
                    let mutation = delivery.mutation();
                    registry.validate_mutation(mutation)?;
                    let key = mutation.key();
                    let schema = registry.get(&key.schema).ok_or_else(|| {
                        MutationStorageError::Storage(
                            "validated mutation schema disappeared from the registry".to_owned(),
                        )
                    })?;
                    Ok(json!({
                        "tenant_id": key.tenant_id,
                        "module_name": key.schema.module.as_str(),
                        "entity_name": key.schema.entity.as_str(),
                        "schema_version": key.schema.version.get(),
                        "entity_id": key.entity_id,
                        "locale_key": key.locale.as_ref().map_or("", |locale| locale.as_str()),
                        "source_version": mutation.source_version(),
                        "schema_fingerprint": schema.fingerprint.to_string(),
                        "record_fingerprint": revision_fingerprint(mutation)?,
                        "payload": match mutation {
                            IndexMutation::Upsert { record, .. } => Some(&record.fields),
                            IndexMutation::Delete { .. } => None,
                        },
                        "is_deleted": matches!(mutation, IndexMutation::Delete { .. }),
                        "source_name": delivery.source_name(),
                        "delivery_id": delivery.delivery_id(),
                        "payload_hash": delivery_payload_hash(mutation)?,
                    }))
                })
                .collect::<Result<Vec<_>, MutationStorageError>>()?;
            let rows = transaction
                .query_all_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    CURRENT_DELIVERY_SQL,
                    [JsonValue::Array(witnesses).into()],
                ))
                .await
                .map_err(storage_error)?;
            if rows.len() != batch.len() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

const CURRENT_DELIVERY_SQL: &str = r#"
SELECT live.entity_id
FROM jsonb_to_recordset($1::jsonb) AS expected(
    tenant_id uuid, module_name text, entity_name text, schema_version bigint,
    entity_id uuid, locale_key text, source_version numeric, schema_fingerprint text,
    record_fingerprint text, payload jsonb, is_deleted boolean, source_name text, delivery_id text,
    payload_hash text
)
JOIN index_entities live
    ON live.tenant_id = expected.tenant_id AND live.module_name = expected.module_name
    AND live.entity_name = expected.entity_name AND live.schema_version = expected.schema_version
    AND live.entity_id = expected.entity_id AND live.locale_key = expected.locale_key
    AND live.source_version = expected.source_version
    AND live.schema_fingerprint = expected.schema_fingerprint
    AND live.record_fingerprint = expected.record_fingerprint
    AND live.is_deleted = expected.is_deleted AND live.payload IS NOT DISTINCT FROM expected.payload
JOIN index_inbox receipt
    ON receipt.tenant_id = expected.tenant_id AND receipt.source_name = expected.source_name
    AND receipt.delivery_id = expected.delivery_id AND receipt.payload_hash = expected.payload_hash
    AND receipt.state = 'applied'
ORDER BY live.tenant_id, live.module_name, live.entity_name, live.schema_version, live.entity_id, live.locale_key
FOR SHARE OF live, receipt NOWAIT
"#;
