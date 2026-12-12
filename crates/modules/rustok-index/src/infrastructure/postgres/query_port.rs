use std::{collections::BTreeSet, future::Future, sync::Arc, time::Instant};

use async_trait::async_trait;
use futures_util::{TryStreamExt, future::BoxFuture};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, QueryResult,
    RuntimeErr, Statement, StreamTrait, TransactionTrait, Value as SqlValue,
};
use serde_json::Value as JsonValue;
use uuid::Uuid;

use crate::{
    application::postgres_value_sql::PROJECTION_LIMIT_TAG,
    application::{
        CompiledPostgresCell, CompiledPostgresCount, CompiledPostgresLocalizedPageQuery,
        CompiledPostgresPageQuery, CompiledPostgresQuery, CompiledPostgresRow, CompiledQueryColumn,
        IndexQueryExecutionError, IndexQueryPage, IndexQueryPort, PersistedSchemaReadinessFailure,
        PostgresBindValue, PostgresQueryDecodeError, SchemaRegistry,
    },
    domain::{IndexQuery, IndexSchema, LocalizedEntityQuery, SchemaRef},
};

use super::PostgresIndexQueryAdmissionCatalog;

const EXACT_COUNT_ALIAS: &str = "__exact_count";
const READ_ONLY_SNAPSHOT_SQL: &str = "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY";
const SELECT_SCHEMA_READINESS_SQL: &str = "SELECT schema_fingerprint, schema_json, status FROM index_schemas WHERE tenant_id = $1 AND module_name = $2 AND entity_name = $3 AND schema_version = $4";

const PAGE_STATEMENT_TIMEOUT_MS: u32 = 2_000;
const COUNT_STATEMENT_TIMEOUT_MS: u32 = 1_000;
const MAX_PAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub(super) struct RequiredSchemaContract {
    reference: SchemaRef,
    fingerprint: String,
    schema_json: JsonValue,
}

/// PostgreSQL execution adapter for the transport-neutral [`IndexQueryPort`].
///
/// The adapter compiles through the owned immutable registry, applies query-path-scoped generic
/// link-target availability and trusted owner entity admission before filter/order/pagination/count
/// execution, verifies every schema touched by the plan against tenant-scoped persisted registration,
/// and executes the page plus optional exact count inside one read-only repeatable-read snapshot.
#[derive(Clone)]
pub struct PostgresIndexQueryPort {
    db: DatabaseConnection,
    registry: Arc<SchemaRegistry>,
    admissions: PostgresIndexQueryAdmissionCatalog,
}

impl PostgresIndexQueryPort {
    pub fn new(db: DatabaseConnection, registry: Arc<SchemaRegistry>) -> Self {
        Self::with_admissions(db, registry, PostgresIndexQueryAdmissionCatalog::new())
    }

    pub fn with_admissions(
        db: DatabaseConnection,
        registry: Arc<SchemaRegistry>,
        admissions: PostgresIndexQueryAdmissionCatalog,
    ) -> Self {
        Self {
            db,
            registry,
            admissions,
        }
    }

    pub fn connection(&self) -> &DatabaseConnection {
        &self.db
    }

    pub fn registry(&self) -> &SchemaRegistry {
        &self.registry
    }

    pub fn admissions(&self) -> &PostgresIndexQueryAdmissionCatalog {
        &self.admissions
    }

    /// Build an ordinary query from bounded owner reads on this port's own
    /// PostgreSQL connection. Owner reads, Index schema admission, page and
    /// count share one read-only repeatable-read snapshot and total deadline.
    /// The closure is trusted application code; it must read through the
    /// supplied transaction rather than another pool or a remote owner.
    pub async fn execute_query_from_snapshot<F>(
        &self,
        deadline: Instant,
        build: F,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError>
    where
        F: for<'tx> FnOnce(&'tx DatabaseTransaction) -> BoxFuture<'tx, Result<IndexQuery, DbErr>>,
    {
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(IndexQueryExecutionError::UnsupportedBackend);
        }
        let budget = Some(deadline);
        let transaction =
            execute_storage_before(budget, "begin query snapshot", self.db.begin()).await?;
        let result = async {
            execute_storage_before(
                budget,
                "configure read-only snapshot",
                transaction.execute_unprepared(READ_ONLY_SNAPSHOT_SQL),
            )
            .await?;
            set_remaining_statement_timeout(
                &transaction,
                deadline,
                PAGE_STATEMENT_TIMEOUT_MS,
                "owner read",
            )
            .await?;
            let query = execute_storage_before(budget, "owner read", build(&transaction)).await?;
            let schemas = required_schema_contracts(&self.registry, &query)?;
            let page_query = self.registry.compile_postgres_page_query(&query)?;
            let compiled = self.admitted_compiled_query(&query, &page_query)?;
            verify_persisted_schemas(&transaction, query.scope.tenant_id, &schemas, budget).await?;
            set_remaining_statement_timeout(
                &transaction,
                deadline,
                PAGE_STATEMENT_TIMEOUT_MS,
                "page",
            )
            .await?;
            let rows = wait_before(
                budget,
                "page",
                execute_page_rows(&transaction, &compiled, page_query.requested_page_size()),
            )
            .await??;
            let count = if let Some(count) = compiled.exact_count.as_ref() {
                set_remaining_statement_timeout(
                    &transaction,
                    deadline,
                    COUNT_STATEMENT_TIMEOUT_MS,
                    "exact count",
                )
                .await?;
                Some(
                    wait_before(budget, "exact count", read_exact_count(&transaction, count))
                        .await??,
                )
            } else {
                None
            };
            self.registry
                .decode_postgres_query_page(&query, &page_query, rows, count)
                .map_err(IndexQueryExecutionError::from)
        }
        .await;
        Self::finish_transaction(transaction, result, budget).await
    }

    fn admitted_compiled_query(
        &self,
        query: &IndexQuery,
        page_query: &CompiledPostgresPageQuery,
    ) -> Result<CompiledPostgresQuery, IndexQueryExecutionError> {
        let mut compiled = page_query.compiled().clone();
        self.apply_admissions(query, &mut compiled)?;
        Ok(compiled)
    }

    fn admitted_localized_page_query(
        &self,
        query: &LocalizedEntityQuery,
        mut page_query: CompiledPostgresLocalizedPageQuery,
    ) -> Result<CompiledPostgresLocalizedPageQuery, IndexQueryExecutionError> {
        self.apply_admissions(&query.query, page_query.compiled_mut())?;
        Ok(page_query)
    }

    fn apply_admissions(
        &self,
        query: &IndexQuery,
        compiled: &mut CompiledPostgresQuery,
    ) -> Result<(), IndexQueryExecutionError> {
        self.admissions
            .apply_query_admissions(query, compiled, &self.registry)
            .map_err(|error| {
                IndexQueryExecutionError::contract_preparation(query.schema.clone(), error)
            })
    }

    pub(super) async fn configure_snapshot_and_verify(
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        required_schemas: &[RequiredSchemaContract],
    ) -> Result<(), IndexQueryExecutionError> {
        transaction
            .execute_unprepared(READ_ONLY_SNAPSHOT_SQL)
            .await
            .map_err(|error| {
                IndexQueryExecutionError::storage("configure read-only snapshot", error)
            })?;
        cap_statement_timeout(
            transaction,
            PAGE_STATEMENT_TIMEOUT_MS,
            "configure page budget",
        )
        .await?;
        verify_persisted_schemas(transaction, tenant_id, required_schemas, None).await
    }

    async fn execute_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        query: &IndexQuery,
        page_query: &CompiledPostgresPageQuery,
        compiled: &CompiledPostgresQuery,
        required_schemas: &[RequiredSchemaContract],
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        Self::configure_snapshot_and_verify(transaction, query.scope.tenant_id, required_schemas)
            .await?;

        let page_size = page_query.requested_page_size();
        let page_rows = execute_page_rows(transaction, compiled, page_size).await?;
        let exact_count_row = match compiled.exact_count.as_ref() {
            Some(count) => Some(execute_exact_count(transaction, count).await?),
            None => None,
        };

        self.registry
            .decode_postgres_query_page(query, page_query, page_rows, exact_count_row)
            .map_err(IndexQueryExecutionError::from)
    }

    async fn execute_localized_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        query: &LocalizedEntityQuery,
        page_query: &CompiledPostgresLocalizedPageQuery,
        required_schemas: &[RequiredSchemaContract],
        deadline: Option<Instant>,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        if let Some(deadline) = deadline {
            execute_storage_before(
                Some(deadline),
                "configure read-only snapshot",
                transaction.execute_unprepared(READ_ONLY_SNAPSHOT_SQL),
            )
            .await?;
            verify_persisted_schemas(
                transaction,
                query.query.scope.tenant_id,
                required_schemas,
                Some(deadline),
            )
            .await?;
            set_remaining_statement_timeout(
                transaction,
                deadline,
                PAGE_STATEMENT_TIMEOUT_MS,
                "page",
            )
            .await?;
        } else {
            Self::configure_snapshot_and_verify(
                transaction,
                query.query.scope.tenant_id,
                required_schemas,
            )
            .await?;
        }

        let compiled = page_query.compiled();
        let page_size = page_query.requested_page_size();
        let page_rows = wait_before(
            deadline,
            "page",
            execute_page_rows(transaction, compiled, page_size),
        )
        .await??;
        let exact_count_row = match (compiled.exact_count.as_ref(), deadline) {
            (Some(count), Some(deadline)) => {
                set_remaining_statement_timeout(
                    transaction,
                    deadline,
                    COUNT_STATEMENT_TIMEOUT_MS,
                    "exact count",
                )
                .await?;
                Some(
                    wait_before(
                        Some(deadline),
                        "exact count",
                        read_exact_count(transaction, count),
                    )
                    .await??,
                )
            }
            (Some(count), None) => Some(execute_exact_count(transaction, count).await?),
            (None, _) => None,
        };
        if let Some(deadline) = deadline {
            remaining_statement_ms(
                deadline,
                PAGE_STATEMENT_TIMEOUT_MS,
                "finalize localized query",
            )?;
        }

        self.registry
            .decode_postgres_localized_query_page(query, page_query, page_rows, exact_count_row)
            .map_err(IndexQueryExecutionError::from)
    }

    async fn finish_transaction(
        transaction: DatabaseTransaction,
        result: Result<IndexQueryPage, IndexQueryExecutionError>,
        deadline: Option<Instant>,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        const STAGE: &str = "commit query snapshot";
        // SQL and decoding must leave enough time to commit a usable page.
        let result = result.and_then(|page| {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(IndexQueryExecutionError::BudgetExceeded { stage: STAGE });
            }
            Ok(page)
        });
        match result {
            Ok(page) => {
                if let Some(deadline) = deadline {
                    execute_storage_before(Some(deadline), STAGE, transaction.commit()).await?;
                } else {
                    transaction
                        .commit()
                        .await
                        .map_err(|error| IndexQueryExecutionError::storage(STAGE, error))?;
                }
                Ok(page)
            }
            Err(error) => {
                const STAGE: &str = "rollback query snapshot";
                if let Some(deadline) = deadline {
                    match execute_storage_before(Some(deadline), STAGE, transaction.rollback())
                        .await
                    {
                        // Dropping the unfinished transaction queues rollback. Keep the
                        // original failure, including a typed server-side SQL timeout.
                        Ok(()) | Err(IndexQueryExecutionError::BudgetExceeded { .. }) => {}
                        Err(rollback_error) => return Err(rollback_error),
                    }
                } else {
                    transaction.rollback().await.map_err(|rollback_error| {
                        IndexQueryExecutionError::storage(STAGE, rollback_error)
                    })?;
                }
                Err(error)
            }
        }
    }
}

#[async_trait]
impl IndexQueryPort for PostgresIndexQueryPort {
    async fn execute_query(
        &self,
        query: IndexQuery,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(IndexQueryExecutionError::UnsupportedBackend);
        }

        let required_schemas = required_schema_contracts(&self.registry, &query)?;
        let page_query = self.registry.compile_postgres_page_query(&query)?;
        let compiled = self.admitted_compiled_query(&query, &page_query)?;
        let transaction =
            self.db.begin().await.map_err(|error| {
                IndexQueryExecutionError::storage("begin query snapshot", error)
            })?;
        let result = self
            .execute_in_transaction(
                &transaction,
                &query,
                &page_query,
                &compiled,
                &required_schemas,
            )
            .await;
        Self::finish_transaction(transaction, result, None).await
    }

    async fn execute_localized_query(
        &self,
        query: LocalizedEntityQuery,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        self.run_localized_query(query, None).await
    }

    async fn execute_localized_query_before(
        &self,
        query: LocalizedEntityQuery,
        deadline: Instant,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        self.run_localized_query(query, Some(deadline)).await
    }
}

impl PostgresIndexQueryPort {
    async fn run_localized_query(
        &self,
        query: LocalizedEntityQuery,
        deadline: Option<Instant>,
    ) -> Result<IndexQueryPage, IndexQueryExecutionError> {
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(IndexQueryExecutionError::UnsupportedBackend);
        }

        // Do not start synchronous preparation for an expired request. If it
        // consumes the remaining budget, discard its result before opening PostgreSQL.
        let (required_schemas, page_query) =
            wait_before(deadline, "prepare localized query", async {
                let required_schemas = required_schema_contracts(&self.registry, &query.query)?;
                let page_query = self
                    .registry
                    .compile_postgres_localized_page_query(&query)?;
                // Apply trusted owner/link admission to every physical fold alias
                // before either statement can execute.
                let page_query = self.admitted_localized_page_query(&query, page_query)?;
                Ok::<_, IndexQueryExecutionError>((required_schemas, page_query))
            })
            .await??;
        let stage = "begin localized query snapshot";
        let transaction = if let Some(deadline) = deadline {
            remaining_statement_ms(deadline, PAGE_STATEMENT_TIMEOUT_MS, stage)?;
            execute_storage_before(Some(deadline), stage, self.db.begin()).await?
        } else {
            self.db
                .begin()
                .await
                .map_err(|error| query_error(stage, error))?
        };
        let result = self
            .execute_localized_in_transaction(
                &transaction,
                &query,
                &page_query,
                &required_schemas,
                deadline,
            )
            .await;
        Self::finish_transaction(transaction, result, deadline).await
    }
}

fn required_schema_contracts(
    registry: &SchemaRegistry,
    query: &IndexQuery,
) -> Result<Vec<RequiredSchemaContract>, IndexQueryExecutionError> {
    let plan = registry.plan_query(query)?;
    let mut references = BTreeSet::new();
    references.insert(plan.root_schema.clone());
    for join in &plan.joins {
        references.insert(join.source_schema.clone());
        references.insert(join.target_schema.clone());
    }

    references
        .into_iter()
        .map(|reference| required_schema_contract(registry, reference))
        .collect()
}

pub(super) fn required_schema_contract(
    registry: &SchemaRegistry,
    reference: SchemaRef,
) -> Result<RequiredSchemaContract, IndexQueryExecutionError> {
    let registered =
        registry
            .get(&reference)
            .ok_or_else(|| IndexQueryExecutionError::SchemaNotReady {
                reference: reference.clone(),
                reason: PersistedSchemaReadinessFailure::Missing,
            })?;
    let canonical = registered.schema.canonical();
    let schema_json = serde_json::to_value(&canonical).map_err(|error| {
        IndexQueryExecutionError::contract_preparation(reference.clone(), error)
    })?;
    Ok(RequiredSchemaContract {
        reference,
        fingerprint: registered.fingerprint.to_string(),
        schema_json,
    })
}

async fn verify_persisted_schemas(
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    required_schemas: &[RequiredSchemaContract],
    deadline: Option<Instant>,
) -> Result<(), IndexQueryExecutionError> {
    for required in required_schemas {
        if let Some(deadline) = deadline {
            set_remaining_statement_timeout(
                transaction,
                deadline,
                PAGE_STATEMENT_TIMEOUT_MS,
                "load persisted schema readiness",
            )
            .await?;
        }
        let row = execute_storage_before(
            deadline,
            "load persisted schema readiness",
            transaction.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                SELECT_SCHEMA_READINESS_SQL,
                vec![
                    tenant_id.into(),
                    required.reference.module.as_str().to_owned().into(),
                    required.reference.entity.as_str().to_owned().into(),
                    i64::from(required.reference.version.get()).into(),
                ],
            )),
        )
        .await?
        .ok_or_else(|| IndexQueryExecutionError::SchemaNotReady {
            reference: required.reference.clone(),
            reason: PersistedSchemaReadinessFailure::Missing,
        })?;

        let fingerprint: String = row.try_get("", "schema_fingerprint").map_err(|error| {
            IndexQueryExecutionError::storage("decode persisted schema fingerprint", error)
        })?;
        let schema_json: JsonValue = row.try_get("", "schema_json").map_err(|error| {
            IndexQueryExecutionError::storage("decode persisted schema contract", error)
        })?;
        let status: String = row.try_get("", "status").map_err(|error| {
            IndexQueryExecutionError::storage("decode persisted schema status", error)
        })?;

        if status != "active" {
            return Err(IndexQueryExecutionError::SchemaNotReady {
                reference: required.reference.clone(),
                reason: PersistedSchemaReadinessFailure::Inactive,
            });
        }
        if fingerprint != required.fingerprint {
            return Err(IndexQueryExecutionError::SchemaNotReady {
                reference: required.reference.clone(),
                reason: PersistedSchemaReadinessFailure::FingerprintMismatch,
            });
        }
        let canonical_persisted_json = serde_json::from_value::<IndexSchema>(schema_json.clone())
            .ok()
            .and_then(|s| serde_json::to_value(s.canonical()).ok());
        let contract_matches = if schema_json == required.schema_json {
            true
        } else if let Some(ref persisted_norm) = canonical_persisted_json {
            persisted_norm == &required.schema_json
        } else {
            false
        };

        if !contract_matches {
            return Err(IndexQueryExecutionError::SchemaNotReady {
                reference: required.reference.clone(),
                reason: PersistedSchemaReadinessFailure::ContractMismatch,
            });
        }
    }
    Ok(())
}

async fn execute_storage_before<T>(
    deadline: Option<Instant>,
    stage: &'static str,
    operation: impl Future<Output = Result<T, DbErr>>,
) -> Result<T, IndexQueryExecutionError> {
    wait_before(deadline, stage, operation)
        .await?
        .map_err(|error| query_error(stage, error))
}

/// Check the absolute deadline both before dispatch and after completion.
/// This bounds response waits independently of PostgreSQL's statement timeout.
/// Synchronous work cannot be interrupted mid-poll, but its late result is discarded.
async fn wait_before<T>(
    deadline: Option<Instant>,
    stage: &'static str,
    operation: impl Future<Output = T>,
) -> Result<T, IndexQueryExecutionError> {
    let Some(deadline) = deadline.map(tokio::time::Instant::from_std) else {
        return Ok(operation.await);
    };
    let budget_error = || IndexQueryExecutionError::BudgetExceeded { stage };
    if tokio::time::Instant::now() >= deadline {
        return Err(budget_error());
    }
    let result = tokio::time::timeout_at(deadline, operation)
        .await
        .map_err(|_| budget_error())?;
    // Tokio may poll an operation that becomes ready on the same tick.
    if tokio::time::Instant::now() >= deadline {
        return Err(budget_error());
    }
    Ok(result)
}

fn remaining_statement_ms(
    deadline: Instant,
    cap_ms: u32,
    stage: &'static str,
) -> Result<u32, IndexQueryExecutionError> {
    let remaining_ms = deadline
        .saturating_duration_since(Instant::now())
        .as_millis();
    if remaining_ms == 0 {
        // PostgreSQL interprets zero as no timeout. Never send it.
        return Err(IndexQueryExecutionError::BudgetExceeded { stage });
    }
    Ok(u32::try_from(remaining_ms).unwrap_or(u32::MAX).min(cap_ms))
}

async fn set_remaining_statement_timeout(
    transaction: &DatabaseTransaction,
    deadline: Instant,
    cap_ms: u32,
    stage: &'static str,
) -> Result<(), IndexQueryExecutionError> {
    let remaining = remaining_statement_ms(deadline, cap_ms, stage)?;
    wait_before(
        Some(deadline),
        stage,
        cap_statement_timeout(transaction, remaining, stage),
    )
    .await??;
    remaining_statement_ms(deadline, cap_ms, stage)?;
    Ok(())
}

/// Cap the current timeout without overriding a stricter operator setting.
/// PostgreSQL reports this setting in milliseconds; zero means unlimited.
async fn cap_statement_timeout(
    transaction: &DatabaseTransaction,
    cap_ms: u32,
    stage: &'static str,
) -> Result<(), IndexQueryExecutionError> {
    transaction
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config(
                'statement_timeout',
                LEAST(COALESCE(NULLIF(setting::bigint, 0), $1::bigint), $1::bigint)::text,
                true
             ) FROM pg_settings WHERE name = 'statement_timeout'",
            [i64::from(cap_ms).into()],
        ))
        .await
        .map_err(|error| query_error(stage, error))?;
    Ok(())
}

fn query_error(stage: &'static str, error: DbErr) -> IndexQueryExecutionError {
    if let DbErr::Query(RuntimeErr::SqlxError(driver)) | DbErr::Exec(RuntimeErr::SqlxError(driver)) =
        &error
        && driver
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref()
            == Some("57014")
    {
        return IndexQueryExecutionError::BudgetExceeded { stage };
    }
    IndexQueryExecutionError::storage(stage, error)
}

async fn execute_page_rows(
    transaction: &DatabaseTransaction,
    compiled: &CompiledPostgresQuery,
    page_size: u32,
) -> Result<Vec<CompiledPostgresRow>, IndexQueryExecutionError> {
    let stream = transaction
        .stream_raw(compiled_statement(compiled))
        .await
        .map_err(|error| query_error("page", error))?;
    futures_util::pin_mut!(stream);
    let page_size = page_size as usize;
    let mut rows = Vec::new();
    let mut bytes = 0usize;
    while let Some(row) = stream
        .try_next()
        .await
        .map_err(|error| query_error("page", error))?
    {
        if rows.len() > page_size {
            return Err(PostgresQueryDecodeError::TooManyRows {
                maximum: page_size + 1,
                actual: rows.len() + 1,
            }
            .into());
        }
        if rows.len() == page_size {
            // The decoder uses only the presence of the extra row to signal
            // continuation. Its projections belong to the next page.
            rows.push(CompiledPostgresRow::new());
            continue;
        }
        let row = map_page_row(row, compiled)?;
        bytes = bytes.saturating_add(row.serialized_size().map_err(|error| {
            IndexQueryExecutionError::invalid_row_column("page", "a serializable row", error)
        })?);
        if bytes > MAX_PAGE_BYTES {
            return Err(IndexQueryExecutionError::BudgetExceeded {
                stage: "page bytes",
            });
        }
        rows.push(row);
    }
    Ok(rows)
}

fn compiled_statement(compiled: &CompiledPostgresQuery) -> Statement {
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        compiled.sql.clone(),
        compiled
            .binds
            .iter()
            .cloned()
            .map(postgres_bind_value)
            .collect::<Vec<_>>(),
    )
}

fn count_statement(compiled: &CompiledPostgresCount) -> Statement {
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        compiled.sql.clone(),
        compiled
            .binds
            .iter()
            .cloned()
            .map(postgres_bind_value)
            .collect::<Vec<_>>(),
    )
}

fn postgres_bind_value(value: PostgresBindValue) -> SqlValue {
    match value {
        PostgresBindValue::Boolean(value) => value.into(),
        PostgresBindValue::Integer(value) => value.into(),
        PostgresBindValue::Decimal(value) => value.into(),
        PostgresBindValue::Text(value) => value.into(),
        PostgresBindValue::Uuid(value) => value.into(),
        PostgresBindValue::Json(value) => SqlValue::Json(Some(Box::new(value))),
    }
}

fn map_page_row(
    row: QueryResult,
    compiled: &CompiledPostgresQuery,
) -> Result<CompiledPostgresRow, IndexQueryExecutionError> {
    let mut values = Vec::with_capacity(compiled.columns.len() + compiled.many_relations.len());
    for column in &compiled.columns {
        match column {
            CompiledQueryColumn::EntityId { output_alias, .. } => {
                values.push((
                    output_alias.clone(),
                    optional_uuid_cell(&row, output_alias)?,
                ));
            }
            CompiledQueryColumn::RelationIdentity { output_alias, .. }
            | CompiledQueryColumn::Field { output_alias, .. }
            | CompiledQueryColumn::OrderValue { output_alias, .. } => {
                values.push((
                    output_alias.clone(),
                    optional_json_cell(&row, output_alias)?,
                ));
            }
        }
    }
    for column in &compiled.many_relations {
        values.push((
            column.output_alias.clone(),
            match optional_json_cell(&row, &column.output_alias)? {
                CompiledPostgresCell::Null => {
                    return Err(IndexQueryExecutionError::BudgetExceeded {
                        stage: "nested projection",
                    });
                }
                cell => cell,
            },
        ));
    }
    Ok(CompiledPostgresRow::from_values(values))
}

fn optional_uuid_cell(
    row: &QueryResult,
    alias: &str,
) -> Result<CompiledPostgresCell, IndexQueryExecutionError> {
    let value: Option<Uuid> = row.try_get("", alias).map_err(|error| {
        IndexQueryExecutionError::invalid_row_column(alias, "a UUID or SQL null", error)
    })?;
    Ok(value.map_or(CompiledPostgresCell::Null, CompiledPostgresCell::Uuid))
}

fn optional_json_cell(
    row: &QueryResult,
    alias: &str,
) -> Result<CompiledPostgresCell, IndexQueryExecutionError> {
    let value: Option<JsonValue> = row.try_get("", alias).map_err(|error| {
        IndexQueryExecutionError::invalid_row_column(alias, "JSONB or SQL null", error)
    })?;
    if value
        .as_ref()
        .and_then(|json| json.get("type"))
        .and_then(JsonValue::as_str)
        == Some(PROJECTION_LIMIT_TAG)
    {
        return Err(IndexQueryExecutionError::BudgetExceeded {
            stage: "projected value",
        });
    }
    Ok(value.map_or(CompiledPostgresCell::Null, CompiledPostgresCell::Json))
}

async fn execute_exact_count(
    transaction: &DatabaseTransaction,
    count: &CompiledPostgresCount,
) -> Result<CompiledPostgresRow, IndexQueryExecutionError> {
    cap_statement_timeout(
        transaction,
        COUNT_STATEMENT_TIMEOUT_MS,
        "configure exact-count budget",
    )
    .await?;
    read_exact_count(transaction, count).await
}

async fn read_exact_count(
    transaction: &DatabaseTransaction,
    count: &CompiledPostgresCount,
) -> Result<CompiledPostgresRow, IndexQueryExecutionError> {
    let row = transaction
        .query_one_raw(count_statement(count))
        .await
        .map_err(|error| query_error("exact count", error))?
        .ok_or(IndexQueryExecutionError::MissingExactCountRow)?;
    let value: i64 = row.try_get("", EXACT_COUNT_ALIAS).map_err(|error| {
        IndexQueryExecutionError::invalid_row_column(
            EXACT_COUNT_ALIAS,
            "a non-null PostgreSQL bigint",
            error,
        )
    })?;
    Ok(CompiledPostgresRow::from_values([(
        EXACT_COUNT_ALIAS.to_owned(),
        CompiledPostgresCell::Integer(value),
    )]))
}

#[cfg(test)]
mod tests {
    use std::{future, time::Duration};

    use super::*;
    use tokio::time::{Instant, sleep_until};

    #[tokio::test(start_paused = true)]
    async fn snapshot_lifecycle_never_accepts_a_result_at_its_deadline() {
        let stage = "commit query snapshot";
        let deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            execute_storage_before(Some(deadline.into_std()), stage, future::ready(Ok(7)))
                .await
                .unwrap(),
            7
        );

        let at_deadline = execute_storage_before(Some(deadline.into_std()), stage, async {
            sleep_until(deadline).await;
            Ok(())
        })
        .await;
        assert!(matches!(
            at_deadline,
            Err(IndexQueryExecutionError::BudgetExceeded {
                stage: "commit query snapshot"
            })
        ));

        let deadline = Instant::now() + Duration::from_secs(1);
        let stalled = execute_storage_before(
            Some(deadline.into_std()),
            stage,
            future::pending::<Result<(), DbErr>>(),
        )
        .await;
        assert!(matches!(
            stalled,
            Err(IndexQueryExecutionError::BudgetExceeded {
                stage: "commit query snapshot"
            })
        ));
    }
}
