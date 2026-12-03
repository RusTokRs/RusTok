use std::num::NonZeroU64;

use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use uuid::Uuid;

use crate::{IndexQueryExecutionError, LocaleKey, SchemaRef, SchemaRegistry};

use super::query_port::{PostgresIndexQueryPort, required_schema_contract};

/// Internal discovery candidate. A consumer must obtain owner admission before serving it.
pub struct LocalizedBrowseCandidate {
    pub id: Uuid,
    pub revision: NonZeroU64,
}

pub async fn scan_localized_browse_candidates(
    db: &DatabaseConnection,
    registry: &SchemaRegistry,
    tenant: Uuid,
    schema: &SchemaRef,
    locale: &LocaleKey,
    after: Option<Uuid>,
    limit: u16,
) -> Result<Vec<LocalizedBrowseCandidate>, IndexQueryExecutionError> {
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(IndexQueryExecutionError::UnsupportedBackend);
    }
    if tenant.is_nil() || after.is_some_and(|id| id.is_nil()) || !(1..=257).contains(&limit) {
        return Err(IndexQueryExecutionError::contract_preparation(
            schema.clone(),
            "Invalid localized Index candidate scan",
        ));
    }
    let version = i32::try_from(schema.version.get())
        .map_err(|error| IndexQueryExecutionError::contract_preparation(schema.clone(), error))?;
    let required = required_schema_contract(registry, schema.clone())?;
    let mut bind = vec![
        tenant.into(),
        schema.module.as_str().into(),
        schema.entity.as_str().into(),
        version.into(),
        locale.as_str().into(),
        i64::from(limit).into(),
    ];
    let query = if let Some(after) = after {
        bind.push(after.into());
        "SELECT entity_id, source_version::text AS revision FROM index_entities
         WHERE tenant_id = $1 AND module_name = $2 AND entity_name = $3 AND schema_version = $4
           AND locale_key = $5 AND NOT is_deleted AND entity_id > $7
         ORDER BY entity_id LIMIT $6"
    } else {
        "SELECT entity_id, source_version::text AS revision FROM index_entities
         WHERE tenant_id = $1 AND module_name = $2 AND entity_name = $3 AND schema_version = $4
           AND locale_key = $5 AND NOT is_deleted
         ORDER BY entity_id LIMIT $6"
    };
    let transaction = db.begin().await.map_err(|error| {
        IndexQueryExecutionError::storage("begin localized candidate snapshot", error)
    })?;
    PostgresIndexQueryPort::configure_snapshot_and_verify(&transaction, tenant, &[required])
        .await?;
    let rows = transaction
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            query,
            bind,
        ))
        .await
        .map_err(|error| IndexQueryExecutionError::storage("load localized candidates", error))?;
    transaction.commit().await.map_err(|error| {
        IndexQueryExecutionError::storage("close localized candidate snapshot", error)
    })?;
    rows.into_iter()
        .map(|row| {
            let id: Uuid = row.try_get("", "entity_id").map_err(|error| {
                IndexQueryExecutionError::invalid_row_column("entity_id", "UUID", error)
            })?;
            if id.is_nil() {
                return Err(IndexQueryExecutionError::invalid_row_column(
                    "entity_id",
                    "non-nil UUID",
                    id,
                ));
            }
            let revision = row
                .try_get::<String>("", "revision")
                .map_err(|error| {
                    IndexQueryExecutionError::invalid_row_column("revision", "revision text", error)
                })?
                .parse::<NonZeroU64>()
                .map_err(|error| {
                    IndexQueryExecutionError::invalid_row_column("revision", "positive u64", error)
                })?;
            Ok(LocalizedBrowseCandidate { id, revision })
        })
        .collect()
}
