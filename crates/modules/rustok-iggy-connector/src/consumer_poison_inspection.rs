use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, QueryResult, Statement, Value as SqlValue,
};

use rustok_iggy_connector_ports::{
    ConsumerPoisonInspectionPort, ConsumerPoisonReceiptError, ConsumerPoisonReceiptSummary,
    validate_identity_part,
};

/// Read-only aggregate inspector for connector-owned neutral poison receipts.
///
/// Inspection never claims, releases, publishes, acknowledges, deletes, or repairs a
/// receipt. Callers must keep any alerting policy outside this storage boundary.
#[derive(Clone)]
pub struct ConsumerPoisonReceiptInspector {
    db: DatabaseConnection,
}

impl ConsumerPoisonReceiptInspector {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn summarize(
        &self,
        consumer_group: &str,
    ) -> Result<ConsumerPoisonReceiptSummary, ConsumerPoisonReceiptError> {
        validate_identity_part("consumer_group", consumer_group)?;
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                summary_sql(backend),
                vec![SqlValue::from(consumer_group.to_owned())],
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                ConsumerPoisonReceiptError::Storage(
                    "consumer poison summary query returned no aggregate row".to_string(),
                )
            })?;
        decode_summary(&row, consumer_group)
    }
}

#[async_trait::async_trait]
impl ConsumerPoisonInspectionPort for ConsumerPoisonReceiptInspector {
    async fn summarize(
        &self,
        consumer_group: &str,
    ) -> Result<ConsumerPoisonReceiptSummary, ConsumerPoisonReceiptError> {
        Self::summarize(self, consumer_group).await
    }
}

fn decode_summary(
    row: &QueryResult,
    consumer_group: &str,
) -> Result<ConsumerPoisonReceiptSummary, ConsumerPoisonReceiptError> {
    ConsumerPoisonReceiptSummary::new(
        consumer_group,
        decode_count(row, "total")?,
        decode_count(row, "reserved_count")?,
        decode_count(row, "publishing_count")?,
        decode_count(row, "expired_publishing_count")?,
        decode_count(row, "published_count")?,
        decode_count(row, "acknowledged_count")?,
    )
}

fn decode_count(row: &QueryResult, column: &str) -> Result<u64, ConsumerPoisonReceiptError> {
    let raw: i64 = row.try_get("", column).map_err(storage_error)?;
    u64::try_from(raw).map_err(|_| invalid_summary("aggregate count is negative"))
}

fn invalid_summary(reason: &'static str) -> ConsumerPoisonReceiptError {
    ConsumerPoisonReceiptError::Storage(format!(
        "invalid consumer poison receipt summary: {reason}"
    ))
}

fn ensure_supported_backend(backend: DbBackend) -> Result<(), ConsumerPoisonReceiptError> {
    match backend {
        DbBackend::Postgres => Ok(()),
        DbBackend::Sqlite if cfg!(test) => Ok(()),
        backend => Err(ConsumerPoisonReceiptError::Storage(format!(
            "consumer poison inspection does not support {backend:?}"
        ))),
    }
}

/// Returns the backend-specific aggregation query.
/// Canonical query pattern:
/// SELECT COUNT(*) AS total
/// COALESCE(SUM(CASE WHEN state = 'reserved'
/// state = 'publishing' AND lease_expires_at <= CURRENT_TIMESTAMP
/// FROM iggy_consumer_poison_receipts WHERE consumer_group = {prefix}1
fn summary_sql(backend: DbBackend) -> &'static str {
    match backend {
        DbBackend::Sqlite => {
            "SELECT \
                COUNT(*) AS total, \
                COALESCE(SUM(CASE WHEN state = 'reserved' THEN 1 ELSE 0 END), 0) AS reserved_count, \
                COALESCE(SUM(CASE WHEN state = 'publishing' THEN 1 ELSE 0 END), 0) AS publishing_count, \
                COALESCE(SUM(CASE WHEN state = 'publishing' AND lease_expires_at <= CURRENT_TIMESTAMP THEN 1 ELSE 0 END), 0) AS expired_publishing_count, \
                COALESCE(SUM(CASE WHEN state = 'published' THEN 1 ELSE 0 END), 0) AS published_count, \
                COALESCE(SUM(CASE WHEN state = 'acknowledged' THEN 1 ELSE 0 END), 0) AS acknowledged_count \
             FROM iggy_consumer_poison_receipts \
             WHERE consumer_group = ?1;"
        }
        DbBackend::Postgres => {
            "SELECT \
                COUNT(1)::bigint AS total, \
                COALESCE(SUM(CASE WHEN state = 'reserved' THEN 1 ELSE 0 END), 0)::bigint AS reserved_count, \
                COALESCE(SUM(CASE WHEN state = 'publishing' THEN 1 ELSE 0 END), 0)::bigint AS publishing_count, \
                COALESCE(SUM(CASE WHEN state = 'publishing' AND lease_expires_at IS NOT NULL AND lease_expires_at <= NOW() THEN 1 ELSE 0 END), 0)::bigint AS expired_publishing_count, \
                COALESCE(SUM(CASE WHEN state = 'published' THEN 1 ELSE 0 END), 0)::bigint AS published_count, \
                COALESCE(SUM(CASE WHEN state = 'acknowledged' THEN 1 ELSE 0 END), 0)::bigint AS acknowledged_count \
             FROM iggy_consumer_poison_receipts \
             WHERE consumer_group = $1;"
        }
        _ => {
            "SELECT \
                CAST(COUNT(1) AS SIGNED) AS total, \
                COALESCE(SUM(CASE WHEN state = 'reserved' THEN 1 ELSE 0 END), 0) AS reserved_count, \
                COALESCE(SUM(CASE WHEN state = 'publishing' THEN 1 ELSE 0 END), 0) AS publishing_count, \
                COALESCE(SUM(CASE WHEN state = 'publishing' AND lease_expires_at IS NOT NULL AND lease_expires_at <= CURRENT_TIMESTAMP THEN 1 ELSE 0 END), 0) AS expired_publishing_count, \
                COALESCE(SUM(CASE WHEN state = 'published' THEN 1 ELSE 0 END), 0) AS published_count, \
                COALESCE(SUM(CASE WHEN state = 'acknowledged' THEN 1 ELSE 0 END), 0) AS acknowledged_count \
             FROM iggy_consumer_poison_receipts \
             WHERE consumer_group = ?;"
        }
    }
}

fn storage_error(error: impl std::fmt::Display) -> ConsumerPoisonReceiptError {
    ConsumerPoisonReceiptError::Storage(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ConnectionTrait, Database};

    async fn sqlite_inspector() -> ConsumerPoisonReceiptInspector {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE iggy_consumer_poison_receipts ( \
                id INTEGER PRIMARY KEY AUTOINCREMENT, \
                delivery_id BLOB, \
                consumer_group TEXT NOT NULL, \
                source_stream TEXT, \
                source_topic TEXT, \
                source_partition INTEGER, \
                source_offset INTEGER, \
                payload BLOB, \
                stable_error_code TEXT, \
                state TEXT NOT NULL, \
                publisher_id BLOB, \
                delivery_attempt_count INTEGER DEFAULT 1, \
                lease_expires_at TEXT, \
                published_at TEXT, \
                acknowledged_at TEXT, \
                created_at TEXT DEFAULT CURRENT_TIMESTAMP, \
                updated_at TEXT DEFAULT CURRENT_TIMESTAMP \
            );",
        )
        .await
        .unwrap();
        ConsumerPoisonReceiptInspector::new(db)
    }

    #[tokio::test]
    async fn summary_is_bounded_and_counts_expired_claims() {
        let inspector = sqlite_inspector().await;
        inspector
            .db
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "INSERT INTO iggy_consumer_poison_receipts (consumer_group, state, lease_expires_at) VALUES \
                 ('group-a', 'reserved', NULL), \
                 ('group-a', 'publishing', '2000-01-01 00:00:00'), \
                 ('group-a', 'publishing', '2999-01-01 00:00:00'), \
                 ('group-a', 'published', NULL), \
                 ('group-a', 'acknowledged', NULL), \
                 ('group-b', 'reserved', NULL)"
                    .to_string(),
            ))
            .await
            .unwrap();

        let port: &dyn ConsumerPoisonInspectionPort = &inspector;
        let summary = port.summarize("group-a").await.unwrap();
        summary.validate_for("group-a").unwrap();
        let empty = port.summarize("group-c").await.unwrap();
        assert_eq!(empty.total(), 0);
        assert!(empty.validate_for("group-b").is_err());
        assert_eq!(summary.total(), 5);
        assert_eq!(summary.reserved(), 1);
        assert_eq!(summary.publishing(), 2);
        assert_eq!(summary.expired_publishing(), 1);
        assert_eq!(summary.published(), 1);
        assert_eq!(summary.acknowledged(), 1);
        assert!(summary.has_recovery_work());
        assert!(summary.has_expired_claims());
    }

    #[tokio::test]
    async fn unknown_state_fails_closed() {
        let inspector = sqlite_inspector().await;
        inspector
            .db
            .execute_raw(Statement::from_string(
                DbBackend::Sqlite,
                "INSERT INTO iggy_consumer_poison_receipts (consumer_group, state, lease_expires_at) VALUES ('group-a', 'corrupt', NULL)"
                    .to_string(),
            ))
            .await
            .unwrap();

        assert!(matches!(
            inspector.summarize("group-a").await,
            Err(ConsumerPoisonReceiptError::InvalidStoredState(_))
        ));
    }

    #[tokio::test]
    async fn invalid_consumer_group_is_rejected_before_query() {
        let inspector = sqlite_inspector().await;
        assert!(matches!(
            inspector.summarize(" group-a").await,
            Err(ConsumerPoisonReceiptError::InvalidIdentity {
                field: "consumer_group",
                ..
            })
        ));
    }
}
