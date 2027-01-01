//! Durable queue settlement checks shared by retirement, retention and transport admission.

use rustok_core::{Error, Result};
use sea_orm::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, EntityTrait,
    ExprTrait, IsolationLevel, QueryFilter, QuerySelect, Statement, TransactionTrait,
    sea_query::Expr,
};
use uuid::Uuid;

use crate::entity;

/// Checks whether the existing Outbox can stop delivering. The caller owns
/// cross-process quiescence before and after this read-only preflight.
pub async fn verify_standalone_drain(db: &DatabaseConnection) -> Result<()> {
    let backend = db.get_database_backend();
    let txn = match backend {
        DatabaseBackend::Postgres => {
            db.begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                .await?
        }
        DatabaseBackend::Sqlite => db.begin().await?,
        _ => {
            return Err(Error::Validation(
                "unsupported Outbox drain database".into(),
            ));
        }
    };
    verify_standalone_drain_in_tx(&txn).await?;
    txn.commit().await?;
    Ok(())
}

/// Rechecks the drain at the caller's commit boundary. On PostgreSQL, use
/// READ COMMITTED and hold this transaction through the profile change.
pub async fn verify_standalone_drain_in_tx(txn: &DatabaseTransaction) -> Result<()> {
    let backend = txn.get_database_backend();
    match backend {
        DatabaseBackend::Postgres => {
            txn.execute_unprepared(
                "LOCK TABLE sys_event_consumers, sys_events, outbox_delivery_checkpoints,
                            outbox_dispatch_attempts, sys_event_consumer_receipts,
                            outbox_consumer_positions IN SHARE MODE NOWAIT",
            )
            .await?;
            txn.execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT")
                .await?;
        }
        DatabaseBackend::Sqlite => {}
        _ => {
            return Err(Error::Validation(
                "unsupported Outbox drain database".into(),
            ));
        }
    }

    // A fresh, unrouted pending row may remain when changing the relay
    // target, but it would be stranded when the relay itself stops.
    let unresolved = txn
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT id, status FROM sys_events WHERE status IN ('pending', 'failed') LIMIT 1",
        ))
        .await?;
    if let Some(row) = unresolved {
        let id = row.try_get::<Uuid>("", "id")?;
        let status = row.try_get::<String>("", "status")?;
        return Err(Error::Validation(format!(
            "Outbox drain blocked by event {id} in {status} status"
        )));
    }

    let unsettled = txn
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT outbox_event_id FROM outbox_consumer_positions LIMIT 1",
        ))
        .await?;
    if let Some(row) = unsettled {
        let id = row.try_get::<Uuid>("", "outbox_event_id")?;
        return Err(Error::Validation(format!(
            "Outbox drain blocked by unsettled Iggy cursor for event {id}"
        )));
    }

    let now = crate::database_now(txn).await?;
    let blocked = entity::Entity::find()
        .select_only()
        .column(entity::Column::Id)
        .filter(
            no_open_dispatch_attempt_predicate()
                .not()
                .or(required_consumers_acknowledged_predicate(backend, now).not()),
        )
        .into_tuple::<Uuid>()
        .one(txn)
        .await?;
    if let Some(id) = blocked {
        return Err(Error::Validation(format!(
            "Outbox drain blocked by an open dispatch attempt or missing required consumer acknowledgement for event {id}"
        )));
    }
    Ok(())
}

/// Commit-time admission to resume local delivery. The caller retains
/// the queue and historical-route locks through profile persistence.
/// This is a native shared-storage invariant, not a broker command.
/// Keep the queue -> cutover lock ordering used by profile retirement.
pub async fn verify_local_resume_in_tx(txn: &DatabaseTransaction) -> Result<()> {
    verify_standalone_drain_in_tx(txn).await?;
    if txn.get_database_backend() == DatabaseBackend::Postgres {
        txn.execute_unprepared("LOCK TABLE outbox_iggy_cutovers IN SHARE MODE NOWAIT")
            .await?;
    }
    crate::OutboxConsumer::verify_local_resume(txn).await
}

/// Correlated guard against deleting or abandoning an open dispatch attempt.
pub fn no_open_dispatch_attempt_predicate() -> Expr {
    Expr::cust(
        "NOT EXISTS (SELECT 1 FROM outbox_dispatch_attempts WHERE event_id = sys_events.id AND state = 'open')",
    )
}

/// Shared by drain verification and retention candidate selection and deletion.
pub fn required_consumers_acknowledged_predicate(
    backend: DatabaseBackend,
    now: chrono::DateTime<chrono::Utc>,
) -> Expr {
    let (time_sql, time_value) = crate::consumers::receipt_time_predicate(backend, now);
    let route_scope = crate::consumers::subscription_route_predicate(
        "required_consumer.route_key",
        "sys_events.id",
        "outbox_delivery_checkpoints",
    );
    Expr::cust_with_values(
        format!(
            r#"
NOT EXISTS (
    SELECT 1
    FROM sys_event_consumers AS required_consumer
    WHERE required_consumer.event_type = sys_events.event_type
      AND {route_scope}
      AND NOT EXISTS (
          SELECT 1
          FROM sys_event_consumer_receipts
          WHERE sys_event_consumer_receipts.outbox_event_id = sys_events.id
            AND sys_event_consumer_receipts.consumer_key = required_consumer.consumer_key
            AND sys_event_consumer_receipts.event_type = required_consumer.event_type
            AND ({time_sql})
      )
)
"#
        ),
        [time_value],
    )
}
