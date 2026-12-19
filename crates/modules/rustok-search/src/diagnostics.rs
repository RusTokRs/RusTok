use std::{
    cmp::Ordering,
    collections::{BTreeSet, VecDeque},
};

use chrono::{DateTime, Utc};
use sea_orm::FromQueryResult;
use sea_orm::{
    AccessMode, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    IsolationLevel, Statement, TransactionTrait,
};
use uuid::Uuid;

use rustok_core::{Error, ModuleRuntimeExtensions, Result};
use rustok_search_ports::embedded::{
    ContentSearchConsistencyPort, MAX_SEARCH_PROJECTION_PAGE_SIZE, ProductSearchConsistencyPort,
    SearchConsistencyEntry, SearchConsistencyKey, SearchConsistencyReadPort,
};

use crate::projector::{CORE_NODE_SCOPE_SQL, SearchNativeProjectionScopes};

const PRODUCT_DOCUMENT_SCOPE_SQL: &str =
    "(sd.source_module = 'commerce' AND sd.entity_type = 'product')";

#[derive(Debug, Clone, PartialEq)]
pub struct SearchDiagnosticsSnapshot {
    pub tenant_id: Uuid,
    pub total_documents: u64,
    pub public_documents: u64,
    pub content_documents: u64,
    pub product_documents: u64,
    pub stale_documents: u64,
    pub missing_documents: u64,
    pub orphaned_documents: u64,
    pub newest_indexed_at: Option<DateTime<Utc>>,
    pub oldest_indexed_at: Option<DateTime<Utc>>,
    pub max_lag_seconds: u64,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaggingSearchDocument {
    pub document_key: String,
    pub document_id: Uuid,
    pub source_module: String,
    pub entity_type: String,
    pub locale: String,
    pub status: String,
    pub is_public: bool,
    pub title: String,
    pub updated_at: DateTime<Utc>,
    pub indexed_at: DateTime<Utc>,
    pub lag_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, FromQueryResult)]
pub struct SearchConsistencyIssue {
    pub issue_kind: String,
    pub document_key: String,
    pub document_id: Uuid,
    pub source_module: String,
    pub entity_type: String,
    pub locale: String,
    pub status: String,
    pub title: String,
    pub updated_at: DateTime<Utc>,
    pub indexed_at: Option<DateTime<Utc>>,
}

pub struct SearchDiagnosticsService;

impl SearchDiagnosticsService {
    /// Count distinct tenants with selected owner records but no indexed
    /// document. Uses bounded owner pages in the caller's read snapshot.
    pub async fn bootstrap_pending_tenants(
        tx: &DatabaseTransaction,
        extensions: &ModuleRuntimeExtensions,
    ) -> Result<i64> {
        let sources = selected_native_sources(extensions)?;
        let mut after = None;
        let mut pending = 0i64;
        loop {
            let mut ids = BTreeSet::new();
            let mut next = None;
            for (_, _, port) in &sources {
                let page = port
                    .source_tenant_page(tx, after, MAX_SEARCH_PROJECTION_PAGE_SIZE)
                    .await?;
                if page.len() > MAX_SEARCH_PROJECTION_PAGE_SIZE
                    || page
                        .first()
                        .is_some_and(|first| after.is_some_and(|after| *first <= after))
                    || page.windows(2).any(|p| p[0] >= p[1])
                {
                    return Err(Error::Internal("Invalid Search source tenant page".into()));
                }
                if let Some(&last) = page.last() {
                    next = Some(next.map_or(last, |n: Uuid| n.min(last)));
                    ids.extend(page);
                }
            }
            let Some(next) = next else {
                return Ok(pending);
            };
            // Do not advance beyond any source's known frontier.
            ids.retain(|id| *id <= next);
            let args = (1..=ids.len())
                .map(|index| format!("${index}"))
                .collect::<Vec<_>>()
                .join(",");
            let values = ids
                .iter()
                .copied()
                .map(sea_orm::Value::from)
                .collect::<Vec<_>>();
            let row = tx.query_one_raw(Statement::from_sql_and_values(
                tx.get_database_backend(),
                format!("SELECT COUNT(DISTINCT tenant_id) AS indexed FROM search_documents WHERE tenant_id IN ({args})"),
                values,
            )).await.map_err(Error::Database)?.ok_or_else(|| Error::Internal("Search bootstrap count is unavailable".into()))?;
            let indexed: i64 = row.try_get("", "indexed").map_err(Error::Database)?;
            pending += ids.len() as i64 - indexed;
            after = Some(next);
        }
    }

    pub async fn snapshot(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        extensions: &ModuleRuntimeExtensions,
    ) -> Result<SearchDiagnosticsSnapshot> {
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "tenant_id cannot be nil for search diagnostics".to_string(),
            ));
        }
        if db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::External(
                "SearchDiagnosticsService requires PostgreSQL backend".to_string(),
            ));
        }

        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                r#"
            SELECT
                COUNT(*)::bigint AS total_documents,
                COUNT(*) FILTER (WHERE is_public)::bigint AS public_documents,
                COUNT(*) FILTER (WHERE {CORE_NODE_SCOPE_SQL})::bigint AS content_documents,
                COUNT(*) FILTER (WHERE {PRODUCT_DOCUMENT_SCOPE_SQL})::bigint AS product_documents,
                COUNT(*) FILTER (WHERE indexed_at < updated_at)::bigint AS stale_documents,
                MAX(indexed_at) AS newest_indexed_at,
                MIN(indexed_at) AS oldest_indexed_at,
                COALESCE(MAX(GREATEST(EXTRACT(EPOCH FROM (updated_at - indexed_at)), 0)), 0)::bigint AS max_lag_seconds
            FROM search_documents sd
            WHERE tenant_id = $1
            "#
            ),
            vec![tenant_id.into()],
        );

        let transaction = read_snapshot(db).await?;
        let consistency = compare_native_sources(&transaction, tenant_id, extensions, 0).await?;
        let row = transaction
            .query_one_raw(stmt)
            .await
            .map_err(Error::Database)?
            .ok_or_else(|| Error::NotFound("search diagnostics row".to_string()))?;

        let total_documents = row
            .try_get::<i64>("", "total_documents")
            .map_err(Error::Database)?
            .max(0) as u64;
        let stale_documents = row
            .try_get::<i64>("", "stale_documents")
            .map_err(Error::Database)?
            .max(0) as u64;
        let missing_documents = consistency.missing;
        let orphaned_documents = consistency.orphaned;
        let max_lag_seconds = row
            .try_get::<i64>("", "max_lag_seconds")
            .map_err(Error::Database)?
            .max(0) as u64;
        transaction.commit().await.map_err(Error::Database)?;

        let state = compute_diagnostics_state(
            total_documents,
            stale_documents,
            missing_documents,
            orphaned_documents,
            max_lag_seconds,
            consistency.has_sources,
        )
        .to_string();

        Ok(SearchDiagnosticsSnapshot {
            tenant_id,
            total_documents,
            public_documents: row
                .try_get::<i64>("", "public_documents")
                .map_err(Error::Database)?
                .max(0) as u64,
            content_documents: row
                .try_get::<i64>("", "content_documents")
                .map_err(Error::Database)?
                .max(0) as u64,
            product_documents: row
                .try_get::<i64>("", "product_documents")
                .map_err(Error::Database)?
                .max(0) as u64,
            stale_documents,
            missing_documents,
            orphaned_documents,
            newest_indexed_at: row
                .try_get::<Option<DateTime<Utc>>>("", "newest_indexed_at")
                .map_err(Error::Database)?,
            oldest_indexed_at: row
                .try_get::<Option<DateTime<Utc>>>("", "oldest_indexed_at")
                .map_err(Error::Database)?,
            max_lag_seconds,
            state,
        })
    }

    pub async fn lagging_documents(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        limit: usize,
    ) -> Result<Vec<LaggingSearchDocument>> {
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "tenant_id cannot be nil for lagging search documents".to_string(),
            ));
        }
        if db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::External(
                "SearchDiagnosticsService requires PostgreSQL backend".to_string(),
            ));
        }

        let stmt = Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
            SELECT
                document_key,
                document_id,
                source_module,
                entity_type,
                locale,
                status,
                is_public,
                title,
                updated_at,
                indexed_at,
                GREATEST(EXTRACT(EPOCH FROM (updated_at - indexed_at)), 0)::bigint AS lag_seconds
            FROM search_documents
            WHERE tenant_id = $1
              AND indexed_at < updated_at
            ORDER BY lag_seconds DESC, updated_at DESC
            LIMIT $2
            "#,
            vec![tenant_id.into(), (limit.clamp(1, 100) as i64).into()],
        );

        let rows = db.query_all_raw(stmt).await.map_err(Error::Database)?;
        rows.into_iter()
            .map(|row| {
                Ok(LaggingSearchDocument {
                    document_key: row
                        .try_get::<String>("", "document_key")
                        .map_err(Error::Database)?,
                    document_id: row.try_get("", "document_id").map_err(Error::Database)?,
                    source_module: row
                        .try_get::<String>("", "source_module")
                        .map_err(Error::Database)?,
                    entity_type: row
                        .try_get::<String>("", "entity_type")
                        .map_err(Error::Database)?,
                    locale: row
                        .try_get::<String>("", "locale")
                        .map_err(Error::Database)?,
                    status: row
                        .try_get::<String>("", "status")
                        .map_err(Error::Database)?,
                    is_public: row
                        .try_get::<bool>("", "is_public")
                        .map_err(Error::Database)?,
                    title: row
                        .try_get::<String>("", "title")
                        .map_err(Error::Database)?,
                    updated_at: row
                        .try_get::<DateTime<Utc>>("", "updated_at")
                        .map_err(Error::Database)?,
                    indexed_at: row
                        .try_get::<DateTime<Utc>>("", "indexed_at")
                        .map_err(Error::Database)?,
                    lag_seconds: row
                        .try_get::<i64>("", "lag_seconds")
                        .map_err(Error::Database)?
                        .max(0) as u64,
                })
            })
            .collect()
    }

    pub async fn consistency_issues(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        limit: usize,
        extensions: &ModuleRuntimeExtensions,
    ) -> Result<Vec<SearchConsistencyIssue>> {
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "tenant_id cannot be nil for search consistency issues".to_string(),
            ));
        }
        if db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::External(
                "SearchDiagnosticsService requires PostgreSQL backend".to_string(),
            ));
        }
        let transaction = read_snapshot(db).await?;
        let comparison =
            compare_native_sources(&transaction, tenant_id, extensions, limit.clamp(1, 100))
                .await?;
        transaction.commit().await.map_err(Error::Database)?;
        Ok(comparison.issues)
    }
}

async fn read_snapshot(db: &DatabaseConnection) -> Result<DatabaseTransaction> {
    db.begin_with_config(
        Some(IsolationLevel::RepeatableRead),
        Some(AccessMode::ReadOnly),
    )
    .await
    .map_err(Error::Database)
}

#[derive(Default)]
struct Comparison {
    has_sources: bool,
    missing: u64,
    orphaned: u64,
    issues: Vec<SearchConsistencyIssue>,
}

impl Comparison {
    fn push(&mut self, issue: SearchConsistencyIssue, limit: usize) {
        if limit == 0 {
            return;
        }
        let index = self.issues.partition_point(|previous| {
            previous
                .updated_at
                .cmp(&issue.updated_at)
                .reverse()
                .then_with(|| previous.issue_kind.cmp(&issue.issue_kind))
                .then_with(|| previous.document_key.cmp(&issue.document_key))
                != Ordering::Greater
        });
        if index < limit {
            self.issues.insert(index, issue);
            self.issues.truncate(limit);
        }
    }
}

type NativeConsistencySource<'a> = (
    &'static str,
    &'static str,
    &'a dyn SearchConsistencyReadPort,
);

fn selected_native_sources(
    extensions: &ModuleRuntimeExtensions,
) -> Result<Vec<NativeConsistencySource<'_>>> {
    let scopes = extensions
        .get::<SearchNativeProjectionScopes>()
        .ok_or_else(|| {
            Error::Internal("Search diagnostic source selection is unavailable".into())
        })?;
    let mut selected = Vec::new();
    for (active, entity_type, scope, port) in [
        (
            scopes.content,
            "node",
            CORE_NODE_SCOPE_SQL,
            extensions
                .get::<ContentSearchConsistencyPort>()
                .map(|p| p.0.as_ref()),
        ),
        (
            scopes.product,
            "product",
            PRODUCT_DOCUMENT_SCOPE_SQL,
            extensions
                .get::<ProductSearchConsistencyPort>()
                .map(|p| p.0.as_ref()),
        ),
    ] {
        if !active {
            continue;
        }
        let port = port.ok_or_else(|| {
            Error::Internal(format!(
                "Selected Search diagnostic source for {entity_type} is unavailable"
            ))
        })?;
        selected.push((entity_type, scope, port));
    }
    Ok(selected)
}

async fn compare_native_sources(
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    extensions: &ModuleRuntimeExtensions,
    limit: usize,
) -> Result<Comparison> {
    let mut comparison = Comparison::default();
    for (entity_type, scope, port) in selected_native_sources(extensions)? {
        compare_source(
            transaction,
            tenant_id,
            entity_type,
            scope,
            port,
            limit,
            &mut comparison,
        )
        .await?;
    }
    Ok(comparison)
}

async fn compare_source(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    entity_type: &str,
    scope: &str,
    port: &dyn SearchConsistencyReadPort,
    limit: usize,
    comparison: &mut Comparison,
) -> Result<()> {
    let mut source = VecDeque::<SearchConsistencyEntry>::new();
    let mut indexed = VecDeque::<SearchConsistencyIssue>::new();
    let mut source_cursor = None;
    let mut index_cursor = None;
    let (mut source_done, mut index_done) = (false, false);
    loop {
        if !source_done && source.is_empty() {
            let page = port
                .page(
                    tx,
                    tenant_id,
                    source_cursor.as_ref(),
                    MAX_SEARCH_PROJECTION_PAGE_SIZE,
                )
                .await?;
            if page.len() > MAX_SEARCH_PROJECTION_PAGE_SIZE {
                return Err(Error::Internal(
                    "Search diagnostic source exceeded its page limit".into(),
                ));
            }
            source_done = page.is_empty();
            comparison.has_sources |= !source_done;
            for entry in page {
                let key = entry.key();
                if source_cursor
                    .as_ref()
                    .is_some_and(|previous| previous >= &key)
                {
                    return Err(Error::Internal(
                        "Search diagnostic source returned unordered keys".into(),
                    ));
                }
                source_cursor = Some(key);
                source.push_back(entry);
            }
        }
        if !index_done && indexed.is_empty() {
            let page = index_page(tx, tenant_id, scope, index_cursor.as_ref()).await?;
            index_done = page.is_empty();
            if let Some(last) = page.last() {
                index_cursor = Some((
                    last.document_id,
                    last.locale.clone(),
                    last.document_key.clone(),
                ));
            }
            indexed.extend(page);
        }
        let order = match (source.front(), indexed.front()) {
            (Some(expected), Some(actual)) => {
                expected.key().cmp(&index_key(actual)).then_with(|| {
                    expected_document_key(entity_type, expected).cmp(&actual.document_key)
                })
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => break,
        };
        match order {
            Ordering::Less => {
                let row = source.pop_front().expect("source row after comparison");
                comparison.missing += 1;
                comparison.push(
                    SearchConsistencyIssue {
                        issue_kind: "missing".into(),
                        document_key: expected_document_key(entity_type, &row),
                        document_id: row.document_id,
                        source_module: row.source_module,
                        entity_type: entity_type.to_owned(),
                        locale: row.locale,
                        status: row.status,
                        title: row.title,
                        updated_at: row.updated_at,
                        indexed_at: None,
                    },
                    limit,
                );
            }
            Ordering::Greater => {
                comparison.orphaned += 1;
                comparison.push(
                    indexed.pop_front().expect("index row after comparison"),
                    limit,
                );
            }
            Ordering::Equal => {
                let _ = source.pop_front();
                let _ = indexed.pop_front();
            }
        }
    }
    Ok(())
}

fn expected_document_key(entity_type: &str, entry: &SearchConsistencyEntry) -> String {
    let prefix = if entity_type == "product" {
        "commerce:product"
    } else {
        entity_type
    };
    format!("{prefix}:{}:{}", entry.document_id, entry.locale)
}

fn index_key(issue: &SearchConsistencyIssue) -> SearchConsistencyKey {
    SearchConsistencyKey {
        document_id: issue.document_id,
        locale: issue.locale.clone(),
    }
}

async fn index_page(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    scope: &str,
    after: Option<&(Uuid, String, String)>,
) -> Result<Vec<SearchConsistencyIssue>> {
    let mut values = vec![
        tenant_id.into(),
        (MAX_SEARCH_PROJECTION_PAGE_SIZE as i64).into(),
    ];
    let seek = if let Some((document_id, locale, document_key)) = after {
        values.push((*document_id).into());
        values.push(locale.clone().into());
        values.push(document_key.clone().into());
        r#" AND (sd.document_id, sd.locale COLLATE "C", sd.document_key COLLATE "C") > ($3, $4, $5)"#
    } else {
        ""
    };
    let sql = format!(
        r#"SELECT 'orphaned'::text AS issue_kind, sd.document_key, sd.document_id,
                  sd.source_module, sd.entity_type, sd.locale, sd.status, sd.title,
                  sd.updated_at, sd.indexed_at
           FROM search_documents sd WHERE sd.tenant_id = $1 AND {scope}{seek}
           ORDER BY sd.document_id, sd.locale COLLATE "C", sd.document_key COLLATE "C" LIMIT $2"#
    );
    let rows = tx
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            values,
        ))
        .await
        .map_err(Error::Database)?;
    rows.iter()
        .map(|row| SearchConsistencyIssue::from_query_result(row, ""))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Error::Database)
}

fn compute_diagnostics_state(
    total_documents: u64,
    stale_documents: u64,
    missing_documents: u64,
    orphaned_documents: u64,
    max_lag_seconds: u64,
    has_indexable_sources: bool,
) -> &'static str {
    if total_documents == 0 && has_indexable_sources {
        "bootstrap_pending"
    } else if missing_documents > 0 || orphaned_documents > 0 {
        "inconsistent"
    } else if stale_documents > 0 || max_lag_seconds > 300 {
        "lagging"
    } else {
        "healthy"
    }
}

#[cfg(test)]
mod tests {
    use super::compute_diagnostics_state;

    #[test]
    fn empty_tenant_without_sources_is_healthy() {
        assert_eq!(compute_diagnostics_state(0, 0, 0, 0, 0, false), "healthy");
    }

    #[test]
    fn empty_tenant_with_sources_is_bootstrap_pending() {
        assert_eq!(
            compute_diagnostics_state(0, 0, 3, 0, 0, true),
            "bootstrap_pending"
        );
    }

    #[test]
    fn missing_or_orphaned_documents_are_inconsistent() {
        assert_eq!(
            compute_diagnostics_state(4, 0, 1, 0, 0, true),
            "inconsistent"
        );
        assert_eq!(
            compute_diagnostics_state(4, 0, 0, 2, 0, true),
            "inconsistent"
        );
    }

    #[test]
    fn inconsistent_takes_precedence_over_lagging() {
        assert_eq!(
            compute_diagnostics_state(4, 2, 1, 0, 900, true),
            "inconsistent"
        );
    }

    #[test]
    fn lagging_state_covers_stale_documents_without_consistency_issues() {
        assert_eq!(compute_diagnostics_state(4, 2, 0, 0, 45, true), "lagging");
    }
}
