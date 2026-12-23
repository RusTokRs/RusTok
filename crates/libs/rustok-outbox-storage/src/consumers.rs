use std::collections::{BTreeMap, BTreeSet};

use sea_orm::{
    ActiveValue::Set,
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction,
    EntityTrait, QueryFilter, QuerySelect, QueryTrait, Statement, TransactionTrait,
    sea_query::{Expr, LockBehavior, LockType, OnConflict},
};
use uuid::Uuid;

use rustok_core::{Error, Result};
use rustok_events::ContractEventEnvelope;

use crate::entity as sys_event;

mod positions;
pub use positions::ConsumerPositionScope;

/// Matches a durable obligation with the route bound to the source event.
/// SQL arguments are trusted column references, table names or placeholders.
pub fn subscription_route_predicate(route: &str, event_id: &str, checkpoints: &str) -> String {
    let matches = source_route_predicate(route, event_id, checkpoints);
    format!("({route} IS NULL OR {matches})")
}

fn source_route_predicate(route: &str, event_id: &str, checkpoints: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM {checkpoints} AS consumer_checkpoint \
         WHERE consumer_checkpoint.event_id = {event_id} AND consumer_checkpoint.route_key = {route})"
    )
}

/// Correlated ACK time predicate for queries over sys_events and the receipt
/// table under its canonical name. Bind the already validated SQL time.
pub fn receipt_time_predicate(
    backend: DatabaseBackend,
    now: chrono::DateTime<chrono::Utc>,
) -> (&'static str, sea_orm::Value) {
    if backend == DatabaseBackend::Sqlite {
        (
            "julianday(sys_event_consumer_receipts.acknowledged_at) >= julianday(sys_events.created_at) AND CAST(ROUND((julianday(sys_event_consumer_receipts.acknowledged_at) - 2440587.5) * 86400000) AS INTEGER) <= ?",
            now.timestamp_millis().into(),
        )
    } else {
        (
            "sys_event_consumer_receipts.acknowledged_at >= sys_events.created_at AND sys_event_consumer_receipts.acknowledged_at <= $1",
            now.into(),
        )
    }
}

mod subscription {
    use chrono::{DateTime, Utc};
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "sys_event_consumers")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub event_type: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub consumer_key: String,
        pub created_at: DateTime<Utc>,
        pub route_key: Option<String>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

mod receipt {
    use chrono::{DateTime, Utc};
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "sys_event_consumer_receipts")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub outbox_event_id: Uuid,
        #[sea_orm(primary_key, auto_increment = false)]
        pub consumer_key: String,
        pub event_type: String,
        pub acknowledged_at: DateTime<Utc>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Durable acknowledgement boundary for consumers that must observe an Outbox
/// event before the canonical row can be pruned.
#[derive(Clone, Debug)]
pub struct OutboxConsumer {
    db: DatabaseConnection,
}

#[derive(Clone, Copy)]
enum ReceiptAction {
    Inspect,
    Record,
    Backfill,
}

impl OutboxConsumer {
    /// Verify that switching to local delivery cannot abandon consumer work
    /// already bound to another historical route. This is a storage invariant,
    /// not a broker operation, and does not require the Iggy client.
    pub async fn verify_local_resume(db: &impl ConnectionTrait) -> Result<()> {
        Self::verify_completion_schema(db).await?;
        Self::verify_other_consumer_routes_drained(db, None).await
    }

    /// Check outstanding durable obligations on every initialized route
    /// except the explicitly retained route, when supplied.
    pub async fn verify_other_consumer_routes_drained(
        db: &impl ConnectionTrait,
        retained_route: Option<&str>,
    ) -> Result<()> {
        let backend = db.get_database_backend();
        let route_filter = match (retained_route, backend) {
            (None, _) => "",
            (Some(_), DatabaseBackend::Postgres) => "AND cutover.target_route <> $1",
            (Some(_), _) => "AND cutover.target_route <> ?",
        };
        let blocker = db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                format!(
                    "SELECT source.id
             FROM sys_events source
             JOIN outbox_delivery_checkpoints checkpoint ON checkpoint.event_id = source.id
             JOIN outbox_iggy_cutovers cutover ON cutover.target_route = checkpoint.route_key
             JOIN sys_event_consumers obligation ON obligation.event_type = source.event_type
                  AND obligation.route_key = cutover.target_route
             WHERE cutover.initialized = true
               {route_filter}
               AND NOT EXISTS (
                   SELECT 1 FROM sys_event_consumer_receipts receipt
                   WHERE receipt.outbox_event_id = source.id
                     AND receipt.event_type = obligation.event_type
                     AND receipt.consumer_key = obligation.consumer_key
               )
             LIMIT 1"
                ),
                retained_route.into_iter().map(Into::into),
            ))
            .await?;
        if let Some(blocker) = blocker {
            let id = blocker.try_get::<Uuid>("", "id")?;
            return Err(Error::Validation(format!(
                "Iggy module delivery is still pending for event {id}; drain its route before changing delivery"
            )));
        }
        Ok(())
    }

    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Registration is additive and idempotent. Disabling a worker does not
    /// silently release its retention obligation.
    pub async fn register_required_event_types(
        &self,
        consumer_key: &str,
        event_types: &[String],
    ) -> Result<()> {
        self.register_delivery_obligations(&[consumer_key], event_types)
            .await
    }

    /// Admit a decoder's complete event-type claim set. Registration remains
    /// additive, but the caller must still be able to handle every previously
    /// registered type for this consumer. Reject an incomplete decoder before
    /// adding new obligations, under the same registry-write fence.
    ///
    /// This is not retirement. Removing a historical claim requires the
    /// explicit drained-retirement operation after its producers are quiesced.
    pub async fn register_complete_required_event_types(
        &self,
        consumer_key: &str,
        event_types: &[String],
    ) -> Result<()> {
        self.register_obligations(&[consumer_key], event_types, None, true)
            .await
    }

    /// Registers all obligations for the same event set atomically. This lets a
    /// broker consumer retain the source independently of its result receipt.
    pub async fn register_delivery_obligations(
        &self,
        consumer_keys: &[&str],
        event_types: &[String],
    ) -> Result<()> {
        self.register_obligations(consumer_keys, event_types, None, false)
            .await
    }

    /// Registers obligations only for sources pinned to this exact relay route.
    pub async fn register_route_obligations(
        &self,
        consumer_keys: &[&str],
        event_types: &[String],
        route: &str,
    ) -> Result<()> {
        validate_consumer_key(route)?;
        self.register_obligations(consumer_keys, event_types, Some(route), false)
            .await
    }

    async fn register_obligations(
        &self,
        consumer_keys: &[&str],
        event_types: &[String],
        route: Option<&str>,
        require_complete_claims: bool,
    ) -> Result<()> {
        if consumer_keys.is_empty() {
            return Err(Error::Validation(
                "outbox delivery must register a consumer".into(),
            ));
        }
        for &consumer_key in consumer_keys {
            validate_consumer_key(consumer_key)?;
        }
        let mut normalized = BTreeSet::new();
        for event_type in event_types {
            if event_type.contains('\0')
                || event_type.trim() != event_type
                || event_type.is_empty()
                || event_type.len() > 255
            {
                return Err(Error::Validation(
                    "outbox consumer event type must contain 1 to 255 unpadded bytes".to_string(),
                ));
            }
            normalized.insert(event_type.clone());
        }

        if normalized.is_empty() {
            return Err(Error::Validation(
                "outbox consumer must register at least one event type".to_string(),
            ));
        }

        let txn = self.begin_registry_write().await?;
        let mut expected = BTreeMap::new();
        for &consumer_key in consumer_keys {
            let subscriptions = Self::registry_snapshot(&txn, consumer_key).await?;
            if require_complete_claims
                && let Some(missing) = subscriptions
                    .keys()
                    .find(|event_type| !normalized.contains(*event_type))
            {
                return Err(Error::Validation(format!(
                    "outbox consumer {consumer_key} no longer claims registered event type {missing}; restore its decoder or explicitly drain and retire the consumer"
                )));
            }
            expected.insert(consumer_key, subscriptions);
        }
        for (&consumer_key, subscriptions) in &mut expected {
            Self::register_on(&txn, consumer_key, &normalized, route, subscriptions).await?;
        }
        for (consumer_key, subscriptions) in expected {
            if Self::registry_snapshot(&txn, consumer_key).await? != subscriptions {
                return Err(Error::Validation(
                    "outbox consumer registration readback mismatch".into(),
                ));
            }
        }
        txn.commit().await?;
        Ok(())
    }

    async fn register_on(
        txn: &DatabaseTransaction,
        consumer_key: &str,
        event_types: &BTreeSet<String>,
        route: Option<&str>,
        expected: &mut BTreeMap<String, subscription::Model>,
    ) -> Result<()> {
        for event_type in event_types {
            if let Some(existing) = expected.get(event_type) {
                if existing.route_key.as_deref() != route {
                    return Err(Error::Validation(format!(
                        "outbox consumer {consumer_key} is already registered for {event_type} with a different route scope"
                    )));
                }
                continue;
            }
            // A new subscription needs the clock under the registry fence.
            // Never wait behind temporal DDL while holding that fence.
            if txn.get_database_backend() == DatabaseBackend::Postgres {
                txn.execute_unprepared(
                    "LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT",
                )
                .await?;
            }
            let created_at = crate::database_now(txn).await?;
            let registration = subscription::Model {
                event_type: event_type.clone(),
                consumer_key: consumer_key.to_owned(),
                created_at,
                route_key: route.map(str::to_owned),
            };
            let affected =
                subscription::Entity::insert(subscription::ActiveModel::from(registration.clone()))
                    .on_conflict(
                        OnConflict::columns([
                            subscription::Column::EventType,
                            subscription::Column::ConsumerKey,
                        ])
                        .do_nothing()
                        .to_owned(),
                    )
                    .exec_without_returning(txn)
                    .await?;
            if affected != 1 {
                return Err(Error::Validation(
                    "outbox consumer registration admission mismatch".into(),
                ));
            }
            expected.insert(event_type.clone(), registration);
        }
        Ok(())
    }

    // Compare the entire consumer-local subscription set, including prior
    // registrations, so a later insert cannot silently rewrite an earlier one.
    async fn registry_snapshot(
        txn: &DatabaseTransaction,
        consumer_key: &str,
    ) -> Result<BTreeMap<String, subscription::Model>> {
        Ok(subscription::Entity::find()
            .filter(subscription::Column::ConsumerKey.eq(consumer_key))
            .all(txn)
            .await?
            .into_iter()
            .map(|row| (row.event_type.clone(), row))
            .collect())
    }

    // Serialize registry mutations, including inserts of absent keys.
    async fn begin_registry_write(&self) -> Result<DatabaseTransaction> {
        let txn = self.db.begin().await?;
        match txn.get_database_backend() {
            DatabaseBackend::Postgres => {
                txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                    .await?;
                txn.execute_unprepared(
                    "LOCK TABLE sys_event_consumers IN SHARE ROW EXCLUSIVE MODE",
                )
                .await?;
            }
            DatabaseBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE sys_event_consumers SET consumer_key = consumer_key WHERE 1 = 0",
                )
                .await?;
            }
            _ => {
                return Err(Error::Validation(
                    "unsupported outbox consumer database".to_string(),
                ));
            }
        }
        Ok(txn)
    }

    /// Acknowledges a terminal owner receipt during startup backfill. A missing
    /// event row is already outside Outbox retention and needs no further hold,
    /// but the consumer must still have an active registration.
    pub async fn acknowledge_existing(
        &self,
        consumer_key: &str,
        outbox_event_id: Uuid,
    ) -> Result<()> {
        validate_consumer_key(consumer_key)?;
        if outbox_event_id.is_nil() {
            return Err(Error::Validation(
                "outbox consumer acknowledgement event id must not be nil".to_string(),
            ));
        }

        let txn = self.db.begin().await?;
        Self::acknowledge_on(
            &txn,
            consumer_key,
            outbox_event_id,
            None,
            None,
            None,
            ReceiptAction::Backfill,
        )
        .await?;
        txn.commit().await?;
        Ok(())
    }

    /// Retires a consumer only after every existing event for its registered
    /// event types and routes has a terminal acknowledgement. Stop the worker
    /// and quiesce producers of those event types before calling.
    pub async fn retire_if_drained(&self, consumer_key: &str) -> Result<()> {
        validate_consumer_key(consumer_key)?;

        let txn = self.begin_registry_write().await?;
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            // Never wait for this later fence while holding the registry:
            // an event writer may need to acknowledge in its owner transaction.
            txn.execute_unprepared("LOCK TABLE sys_events IN SHARE MODE NOWAIT")
                .await?;
            txn.execute_unprepared("LOCK TABLE sys_event_consumer_receipts, outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT")
                .await?;
            Self::reserve_checkpoint_read(&txn).await?;
        }
        let now = crate::database_now(&txn).await?;
        let subscriptions = subscription::Entity::find()
            .filter(subscription::Column::ConsumerKey.eq(consumer_key))
            .all(&txn)
            .await?;

        let expected = subscriptions.len() as u64;
        let (time_sql, time_value) = receipt_time_predicate(txn.get_database_backend(), now);
        for subscription in subscriptions {
            let acknowledgements = receipt::Entity::find()
                .select_only()
                .column(receipt::Column::OutboxEventId)
                .filter(receipt::Column::ConsumerKey.eq(consumer_key))
                .filter(receipt::Column::EventType.eq(subscription.event_type.as_str()))
                .filter(Expr::cust_with_values(time_sql, [time_value.clone()]))
                .into_query();
            let mut pending = sys_event::Entity::find()
                .filter(sys_event::Column::EventType.eq(subscription.event_type))
                .filter(sys_event::Column::Id.not_in_subquery(acknowledgements));
            if let Some(route) = subscription.route_key {
                let bind = if txn.get_database_backend() == DatabaseBackend::Postgres {
                    "$1"
                } else {
                    "?"
                };
                pending = pending.filter(Expr::cust_with_values(
                    source_route_predicate(bind, "sys_events.id", "outbox_delivery_checkpoints"),
                    [route],
                ));
            }

            if let Some(event) = pending.one(&txn).await? {
                txn.rollback().await?;
                return Err(Error::Validation(format!(
                    "cannot retire Outbox consumer {consumer_key}: event {} is not acknowledged",
                    event.id
                )));
            }
        }

        let removed = subscription::Entity::delete_many()
            .filter(subscription::Column::ConsumerKey.eq(consumer_key))
            .exec(&txn)
            .await?;
        if removed.rows_affected != expected {
            return Err(Error::Validation(
                "outbox consumer retirement affected unexpected rows".into(),
            ));
        }
        if !Self::registry_snapshot(&txn, consumer_key)
            .await?
            .is_empty()
        {
            return Err(Error::Validation(
                "outbox consumer retirement readback mismatch".into(),
            ));
        }
        txn.commit().await?;
        Ok(())
    }

    /// Persists the acknowledgement in the caller's transaction so the owner's
    /// terminal receipt and its Outbox acknowledgement commit together.
    pub async fn acknowledge_in_transaction(
        txn: &DatabaseTransaction,
        consumer_key: &str,
        outbox_event_id: Uuid,
        event_type: &str,
    ) -> std::result::Result<(), sea_orm::DbErr> {
        Self::reserve_effect_in_transaction(txn, consumer_key, outbox_event_id, event_type)
            .await
            .map(|_| ())
    }

    /// Acknowledge a decoded sealed envelope only when the complete canonical
    /// payload also matches the durable Outbox source row.
    pub async fn acknowledge_contract_envelope_in_transaction(
        txn: &DatabaseTransaction,
        consumer_key: &str,
        envelope: &ContractEventEnvelope,
    ) -> std::result::Result<(), sea_orm::DbErr> {
        let payload = serde_json::to_value(envelope).map_err(|error| {
            sea_orm::DbErr::Custom(format!(
                "outbox consumer envelope serialization failed: {error}"
            ))
        })?;
        Self::acknowledge_payload_in_transaction(
            txn,
            consumer_key,
            envelope.id(),
            envelope.tenant_id(),
            envelope.event_type(),
            &payload,
        )
        .await
    }

    /// Acknowledge an exact decoded payload in the caller's transaction.
    ///
    /// The source UUID, event type and serialized payload must all match the
    /// canonical sys_events row. This is intended for poison deliveries whose
    /// envelope decoded but failed a later schema/owner validation step.
    pub async fn acknowledge_payload_in_transaction(
        txn: &DatabaseTransaction,
        consumer_key: &str,
        outbox_event_id: Uuid,
        tenant_id: Uuid,
        event_type: &str,
        payload: &serde_json::Value,
    ) -> std::result::Result<(), sea_orm::DbErr> {
        if consumer_key.contains('\0')
            || consumer_key.trim().is_empty()
            || consumer_key.trim() != consumer_key
            || consumer_key.len() > 128
            || outbox_event_id.is_nil()
            || tenant_id.is_nil()
            || event_type.contains('\0')
            || event_type.trim().is_empty()
            || event_type.trim() != event_type
            || event_type.len() > 255
        {
            return Err(sea_orm::DbErr::Custom(
                "invalid outbox consumer effect identity".into(),
            ));
        }
        Self::acknowledge_on(
            txn,
            consumer_key,
            outbox_event_id,
            Some(event_type),
            Some(tenant_id),
            Some(payload),
            ReceiptAction::Record,
        )
        .await
        .map(|_| ())
    }

    /// Backfills a terminal owner receipt for a sealed contract event.
    ///
    /// The caller must first prove a durable terminal owner receipt. If the
    /// source row still exists, tenant and event type are checked before the
    /// Outbox receipt is inserted. An absent row is accepted only through this
    /// terminal-receipt backfill API (startup sweep or post-commit cursor retry) and only for the exact registered event type.
    pub async fn backfill_contract_acknowledgement(
        &self,
        consumer_key: &str,
        outbox_event_id: Uuid,
        tenant_id: Uuid,
        event_type: &str,
    ) -> std::result::Result<bool, sea_orm::DbErr> {
        validate_consumer_key(consumer_key)
            .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?;
        if outbox_event_id.is_nil()
            || tenant_id.is_nil()
            || event_type.contains('\0')
            || event_type.trim().is_empty()
            || event_type.trim() != event_type
            || event_type.len() > 255
        {
            return Err(sea_orm::DbErr::Custom(
                "invalid outbox consumer backfill identity".to_string(),
            ));
        }
        let transaction = self.db.begin().await?;
        let result = Self::acknowledge_on(
            &transaction,
            consumer_key,
            outbox_event_id,
            Some(event_type),
            Some(tenant_id),
            None,
            ReceiptAction::Backfill,
        )
        .await;
        match result {
            Ok(backfilled) => {
                transaction.commit().await?;
                Ok(backfilled)
            }
            Err(error) => {
                transaction.rollback().await?;
                Err(error)
            }
        }
    }

    /// Backfills a terminal decoded payload receipt. If the source row exists,
    /// its tenant, event type, and complete canonical payload are verified. An
    /// absent source is accepted only because the caller has already established
    /// a durable terminal owner/poison receipt.
    pub async fn backfill_payload_acknowledgement(
        &self,
        consumer_key: &str,
        outbox_event_id: Uuid,
        tenant_id: Uuid,
        event_type: &str,
        payload: &serde_json::Value,
    ) -> std::result::Result<bool, sea_orm::DbErr> {
        validate_consumer_key(consumer_key)
            .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?;
        if outbox_event_id.is_nil()
            || tenant_id.is_nil()
            || event_type.contains('\0')
            || event_type.trim().is_empty()
            || event_type.trim() != event_type
            || event_type.len() > 255
        {
            return Err(sea_orm::DbErr::Custom(
                "invalid outbox consumer payload backfill identity".to_string(),
            ));
        }
        let transaction = self.db.begin().await?;
        let result = Self::acknowledge_on(
            &transaction,
            consumer_key,
            outbox_event_id,
            Some(event_type),
            Some(tenant_id),
            Some(payload),
            ReceiptAction::Backfill,
        )
        .await;
        match result {
            Ok(backfilled) => {
                transaction.commit().await?;
                Ok(backfilled)
            }
            Err(error) => {
                transaction.rollback().await?;
                Err(error)
            }
        }
    }

    /// Backfills a terminal decoded contract envelope, preserving its exact payload.
    pub async fn backfill_contract_envelope_acknowledgement(
        &self,
        consumer_key: &str,
        envelope: &ContractEventEnvelope,
    ) -> std::result::Result<bool, sea_orm::DbErr> {
        let payload = serde_json::to_value(envelope).map_err(|error| {
            sea_orm::DbErr::Custom(format!(
                "outbox consumer envelope serialization failed: {error}"
            ))
        })?;
        self.backfill_payload_acknowledgement(
            consumer_key,
            envelope.id(),
            envelope.tenant_id(),
            envelope.event_type(),
            &payload,
        )
        .await
    }

    /// Trusted terminal-receipt backfill on the caller's transaction.
    /// The caller must already have established an exact durable duplicate.
    /// In particular, do not use this to accept missing sources for new effects.
    pub async fn backfill_contract_envelope_acknowledgement_in_transaction(
        txn: &DatabaseTransaction,
        consumer_key: &str,
        envelope: &ContractEventEnvelope,
    ) -> std::result::Result<(), sea_orm::DbErr> {
        validate_consumer_key(consumer_key)
            .map_err(|error| sea_orm::DbErr::Custom(error.to_string()))?;
        if envelope.id().is_nil()
            || envelope.tenant_id().is_nil()
            || envelope.event_type().contains('\0')
            || envelope.event_type().trim().is_empty()
            || envelope.event_type().trim() != envelope.event_type()
            || envelope.event_type().len() > 255
        {
            return Err(sea_orm::DbErr::Custom(
                "invalid outbox consumer payload backfill identity".to_owned(),
            ));
        }
        let payload = serde_json::to_value(envelope).map_err(|error| {
            sea_orm::DbErr::Custom(format!(
                "outbox consumer envelope serialization failed: {error}"
            ))
        })?;
        Self::acknowledge_on(
            txn,
            consumer_key,
            envelope.id(),
            Some(envelope.event_type()),
            Some(envelope.tenant_id()),
            Some(&payload),
            ReceiptAction::Backfill,
        )
        .await
        .map(|_| ())
    }

    /// Reserve an exact consumer effect in the caller's SQL transaction.
    /// True admits a new effect; false is an exact prior receipt. The caller
    /// MUST commit the new receipt and owner writes together, and roll back
    /// the whole transaction on any error. Never use for external I/O or
    /// commit the reservation before the effect. Missing events fail closed.
    pub async fn reserve_effect_in_transaction(
        txn: &DatabaseTransaction,
        consumer_key: &str,
        outbox_event_id: Uuid,
        event_type: &str,
    ) -> std::result::Result<bool, sea_orm::DbErr> {
        if consumer_key.contains('\0')
            || consumer_key.trim().is_empty()
            || consumer_key.trim() != consumer_key
            || consumer_key.len() > 128
            || outbox_event_id.is_nil()
            || event_type.contains('\0')
            || event_type.trim().is_empty()
            || event_type.trim() != event_type
            || event_type.len() > 255
        {
            return Err(sea_orm::DbErr::Custom(
                "invalid outbox consumer effect identity".into(),
            ));
        }
        Self::acknowledge_on(
            txn,
            consumer_key,
            outbox_event_id,
            Some(event_type),
            None,
            None,
            ReceiptAction::Record,
        )
        .await
    }

    /// Checks the registered consumer's receipt against the exact validated
    /// source snapshot without releasing its retention hold.
    pub async fn delivery_needs_ack(
        &self,
        consumer_key: &str,
        source: &sys_event::Model,
    ) -> Result<bool> {
        validate_consumer_key(consumer_key)?;
        let txn = self.db.begin().await?;
        let pending =
            Self::acknowledge_source_on(&txn, consumer_key, source, ReceiptAction::Inspect).await?;
        txn.commit().await?;
        Ok(pending)
    }

    async fn acknowledge_source_on(
        txn: &DatabaseTransaction,
        consumer_key: &str,
        source: &sys_event::Model,
        action: ReceiptAction,
    ) -> std::result::Result<bool, sea_orm::DbErr> {
        Self::acknowledge_on(
            txn,
            consumer_key,
            source.id,
            Some(&source.event_type),
            Some(source.tenant_id.unwrap_or(Uuid::nil())),
            Some(&source.payload),
            action,
        )
        .await
    }

    // Only trusted backfill of an already-durable terminal owner/poison receipt may
    // accept a previously pruned event.
    async fn acknowledge_on(
        txn: &DatabaseTransaction,
        consumer_key: &str,
        outbox_event_id: Uuid,
        expected_event_type: Option<&str>,
        expected_tenant_id: Option<Uuid>,
        expected_payload: Option<&serde_json::Value>,
        action: ReceiptAction,
    ) -> std::result::Result<bool, sea_orm::DbErr> {
        let allow_missing_source = matches!(action, ReceiptAction::Backfill);
        let backend = txn.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => {
                // ACK can run late in an owner transaction. Fail fast on
                // registry contention rather than inverting owner locks.
                txn.execute_unprepared("LOCK TABLE sys_event_consumers IN SHARE MODE NOWAIT")
                    .await?;
                // Row-level NOWAIT does not cover the implicit table lock.
                // Do not wait behind a table writer while holding owner locks.
                txn.execute_unprepared("LOCK TABLE sys_events IN ROW SHARE MODE NOWAIT")
                    .await?;
            }
            DatabaseBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE sys_event_consumers SET consumer_key = consumer_key WHERE 1 = 0",
                )
                .await?;
            }
            _ => {
                return Err(sea_orm::DbErr::Custom(
                    "unsupported outbox consumer database".to_string(),
                ));
            }
        }

        let query = sys_event::Entity::find_by_id(outbox_event_id);
        let mut event = if backend == DatabaseBackend::Postgres {
            // Serialize canonical ACKs for this event without waiting with owner locks.
            query
                .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
                .one(txn)
                .await?
        } else {
            query.one(txn).await?
        };
        if event.is_none() && allow_missing_source && backend == DatabaseBackend::Postgres {
            // Exclude a concurrent source insert before accepting an absent row.
            // This stronger lock is used only by the trusted terminal-receipt backfill path.
            txn.execute_unprepared("LOCK TABLE sys_events IN SHARE MODE NOWAIT")
                .await?;
            event = sys_event::Entity::find_by_id(outbox_event_id)
                .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
                .one(txn)
                .await?;
        }
        let Some(event) = event else {
            if expected_event_type.is_some() && !allow_missing_source {
                return Err(sea_orm::DbErr::RecordNotFound(format!(
                    "sys_events row {outbox_event_id}"
                )));
            }
            // Missing source is accepted only for a trusted backfill and only
            // for an active route-independent subscription. A scoped receipt
            // requires the source and its durable route binding as evidence.
            let mut registered_query = subscription::Entity::find()
                .filter(subscription::Column::ConsumerKey.eq(consumer_key));
            if let Some(event_type) = expected_event_type {
                registered_query =
                    registered_query.filter(subscription::Column::EventType.eq(event_type));
            }
            if registered_query
                .filter(subscription::Column::RouteKey.is_null())
                .one(txn)
                .await?
                .is_none()
            {
                return Err(sea_orm::DbErr::Custom(
                    "outbox consumer is not registered for this event type".to_string(),
                ));
            }
            return Ok(false);
        };
        let event_type = expected_event_type.unwrap_or(event.event_type.as_str());
        if event.event_type != event_type {
            return Err(sea_orm::DbErr::Custom(
                "outbox consumer acknowledgement event type mismatch".to_string(),
            ));
        }
        if expected_tenant_id
            .is_some_and(|expected| event.tenant_id != (!expected.is_nil()).then_some(expected))
        {
            return Err(sea_orm::DbErr::Custom(
                "outbox consumer acknowledgement tenant mismatch".to_string(),
            ));
        }
        if expected_payload.is_some_and(|expected| &event.payload != expected) {
            return Err(sea_orm::DbErr::Custom(
                "outbox consumer acknowledgement payload mismatch".to_string(),
            ));
        }

        let query = subscription::Entity::find()
            .filter(subscription::Column::ConsumerKey.eq(consumer_key))
            .filter(subscription::Column::EventType.eq(event_type));
        let registered = if backend == DatabaseBackend::Postgres {
            query
                .lock_with_behavior(LockType::Share, LockBehavior::Nowait)
                .one(txn)
                .await?
        } else {
            query.one(txn).await?
        };
        let registered = registered.ok_or_else(|| {
            sea_orm::DbErr::Custom(
                "outbox consumer is not registered for this event type".to_string(),
            )
        })?;

        if let Some(route) = &registered.route_key {
            Self::ensure_bound_route_on(txn, event.id, route).await?;
        }

        if backend == DatabaseBackend::Postgres {
            // Reserve the write-compatible table mode before the lookup so
            // neither the read nor its subsequent INSERT can wait on a table
            // maintenance fence. Ordinary ACK writers remain compatible.
            txn.execute_unprepared(
                "LOCK TABLE sys_event_consumer_receipts IN ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        let lookup = || {
            receipt::Entity::find()
                .filter(receipt::Column::OutboxEventId.eq(outbox_event_id))
                .filter(receipt::Column::ConsumerKey.eq(consumer_key))
        };
        // Both fresh admission and replay need the same SQL-time authority.
        if backend == DatabaseBackend::Postgres {
            txn.execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT")
                .await?;
        }
        let acknowledged_at = crate::database_now(txn).await?;
        // Source row/writer ownership serializes this read and the insert.
        if let Some(existing) = lookup().one(txn).await? {
            if existing.event_type != event_type {
                return Err(sea_orm::DbErr::Custom(
                    "outbox consumer acknowledgement conflicts with its prior event type".into(),
                ));
            }
            // A previous receipt may predate re-registration, but it
            // cannot predate its source or attest a future effect.
            if existing.acknowledged_at < event.created_at
                || existing.acknowledged_at > acknowledged_at
            {
                return Err(sea_orm::DbErr::Custom(
                    "outbox consumer acknowledgement timestamp is outside source lifetime".into(),
                ));
            }
            return Ok(false);
        }
        if acknowledged_at < event.created_at {
            return Err(sea_orm::DbErr::Custom(
                "outbox consumer acknowledgement precedes source creation".into(),
            ));
        }
        if matches!(action, ReceiptAction::Inspect) {
            return Ok(true);
        }
        let affected = receipt::Entity::insert(receipt::ActiveModel {
            outbox_event_id: Set(outbox_event_id),
            consumer_key: Set(consumer_key.to_string()),
            event_type: Set(event_type.to_string()),
            acknowledged_at: Set(acknowledged_at),
        })
        .on_conflict(
            OnConflict::columns([receipt::Column::OutboxEventId, receipt::Column::ConsumerKey])
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(txn)
        .await?;

        if affected != 1 {
            return Err(sea_orm::DbErr::Custom(format!(
                "new outbox consumer acknowledgement affected {affected} rows"
            )));
        }
        let existing = lookup().one(txn).await?.ok_or_else(|| {
            sea_orm::DbErr::RecordNotFound(format!(
                "sys_event_consumer_receipts row {consumer_key}/{outbox_event_id}"
            ))
        })?;
        if existing.event_type != event_type || existing.acknowledged_at != acknowledged_at {
            return Err(sea_orm::DbErr::Custom(
                "new outbox consumer acknowledgement readback mismatch".into(),
            ));
        }
        // Receipt insertion can execute cross-table triggers. Do not admit
        // the owner effect if its immutable source or subscription changed.
        if sys_event::Entity::find_by_id(outbox_event_id)
            .one(txn)
            .await?
            .as_ref()
            != Some(&event)
            || subscription::Entity::find()
                .filter(subscription::Column::ConsumerKey.eq(consumer_key))
                .filter(subscription::Column::EventType.eq(event_type))
                .one(txn)
                .await?
                .as_ref()
                != Some(&registered)
        {
            return Err(sea_orm::DbErr::Custom(
                "outbox consumer acknowledgement authority changed during insertion".into(),
            ));
        }
        Ok(true)
    }

    async fn reserve_checkpoint_read(
        txn: &DatabaseTransaction,
    ) -> std::result::Result<(), sea_orm::DbErr> {
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared(
                "LOCK TABLE outbox_delivery_checkpoints IN ACCESS SHARE MODE NOWAIT",
            )
            .await?;
        }
        Ok(())
    }

    async fn ensure_bound_route_on(
        txn: &DatabaseTransaction,
        event_id: Uuid,
        route: &str,
    ) -> std::result::Result<(), sea_orm::DbErr> {
        Self::reserve_checkpoint_read(txn).await?;
        let backend = txn.get_database_backend();
        let (id_bind, route_bind) = if backend == DatabaseBackend::Postgres {
            ("$1", "$2")
        } else {
            ("?", "?")
        };
        let predicate = source_route_predicate(route_bind, id_bind, "outbox_delivery_checkpoints");
        if txn
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                format!("SELECT 1 WHERE {predicate}"),
                [event_id.into(), route.into()],
            ))
            .await?
            .is_none()
        {
            return Err(sea_orm::DbErr::Custom(
                "outbox consumer acknowledgement route mismatch".into(),
            ));
        }
        Ok(())
    }
}

fn validate_consumer_key(consumer_key: &str) -> Result<()> {
    if consumer_key.contains('\0')
        || consumer_key.trim().is_empty()
        || consumer_key.trim() != consumer_key
        || consumer_key.len() > 128
    {
        return Err(Error::Validation(
            "outbox consumer key must contain 1 to 128 unpadded bytes".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{OutboxConsumer, receipt, sys_event};
    use crate::OutboxTransport;
    use rustok_core::events::EventTransport;
    use rustok_events::{
        ContractEventEnvelope, DomainEvent, EventEnvelope, SocialGraphRelationEvent,
    };
    use sea_orm::{ConnectionTrait, Database, EntityTrait, TransactionTrait};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use uuid::Uuid;

    async fn test_db() -> sea_orm::DatabaseConnection {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        crate::SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("outbox schema");
        db
    }

    #[tokio::test]
    async fn paired_delivery_registration_rolls_back_if_the_second_hold_fails() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        db.execute_unprepared(
            "CREATE TRIGGER fail_handler_registration BEFORE INSERT ON sys_event_consumers
             WHEN NEW.consumer_key = 'modules.handlers'
             BEGIN SELECT RAISE(ABORT, 'handler registration failed'); END",
        )
        .await
        .unwrap();
        assert!(
            consumer
                .register_delivery_obligations(
                    &["modules.cursor", "modules.handlers"],
                    &["tenant.updated".into()]
                )
                .await
                .is_err()
        );
        let txn = db.begin().await.unwrap();
        for key in ["modules.cursor", "modules.handlers"] {
            assert!(
                OutboxConsumer::registry_snapshot(&txn, key)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
        txn.commit().await.unwrap();
    }

    #[tokio::test]
    async fn complete_decoder_registration_preserves_historical_obligations() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let key = "consumer.decoder";
        let tenant_id = Uuid::new_v4();
        let old_event =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        let old_type = old_event.event_type.clone();
        let new_type = "tenant.created".to_string();
        consumer
            .register_required_event_types(key, std::slice::from_ref(&old_type))
            .await
            .unwrap();
        OutboxTransport::new(db.clone())
            .publish(old_event.clone())
            .await
            .unwrap();

        let txn = db.begin().await.unwrap();
        let original = OutboxConsumer::registry_snapshot(&txn, key).await.unwrap();
        txn.rollback().await.unwrap();
        // A replacement decoder dropping a registered type cannot admit its
        // new types or silently release the old source's retention hold.
        let error = consumer
            .register_complete_required_event_types(key, std::slice::from_ref(&new_type))
            .await
            .expect_err("omitted durable decoder must reject registration");
        assert!(error.to_string().contains(old_type.as_str()), "{error}");
        let txn = db.begin().await.unwrap();
        assert_eq!(
            OutboxConsumer::registry_snapshot(&txn, key).await.unwrap(),
            original
        );
        txn.rollback().await.unwrap();
        assert!(consumer.retire_if_drained(key).await.is_err());

        // A superset may expand the decoder and preserve prior registration.
        let both = [old_type.clone(), new_type.clone()];
        consumer
            .register_complete_required_event_types(key, &both)
            .await
            .unwrap();
        consumer
            .register_complete_required_event_types(key, &both)
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        let expanded = OutboxConsumer::registry_snapshot(&txn, key).await.unwrap();
        assert_eq!(expanded.len(), 2);
        assert_eq!(expanded.get(&old_type), original.get(&old_type));
        txn.rollback().await.unwrap();
        assert!(consumer.retire_if_drained(key).await.is_err());
        consumer
            .acknowledge_existing(key, old_event.id)
            .await
            .unwrap();
        consumer.retire_if_drained(key).await.unwrap();
        // Explicit drained retirement, not registration, permits a new set.
        consumer
            .register_complete_required_event_types(key, &[new_type.clone()])
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        let after_retirement = OutboxConsumer::registry_snapshot(&txn, key).await.unwrap();
        assert_eq!(
            after_retirement.keys().cloned().collect::<Vec<_>>(),
            vec![new_type]
        );
        txn.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn consumer_registration_and_acknowledgement_are_idempotent() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let key = "notifications.outbox-intake";
        let event_type = "tenant.updated".to_string();
        consumer
            .register_required_event_types(key, std::slice::from_ref(&event_type))
            .await
            .expect("register");
        consumer
            .register_required_event_types(key, std::slice::from_ref(&event_type))
            .await
            .expect("re-register");

        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        OutboxTransport::new(db.clone())
            .publish(envelope.clone())
            .await
            .expect("persist event");

        for _ in 0..2 {
            let txn = db.begin().await.expect("begin ack");
            OutboxConsumer::acknowledge_in_transaction(
                &txn,
                key,
                envelope.id,
                envelope.event_type.as_str(),
            )
            .await
            .expect("ack event");
            txn.commit().await.expect("commit ack");
        }

        let count = db
            .query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS count FROM sys_event_consumer_receipts".to_string(),
            ))
            .await
            .expect("query")
            .expect("row")
            .try_get::<i64>("", "count")
            .expect("count");
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn terminal_backfill_checks_exact_identity_and_only_skips_missing_source_for_registered_type()
     {
        let db = test_db().await;
        let key = "social_graph.index";
        let tenant_id = Uuid::new_v4();
        let envelope = ContractEventEnvelope::new(
            tenant_id,
            None,
            SocialGraphRelationEvent::RelationStateChanged {
                relation_id: Uuid::new_v4(),
                source_user_id: Uuid::new_v4(),
                target_user_id: Uuid::new_v4(),
                relation_kind: "follow".to_string(),
                active: true,
                revision: 1,
            },
        )
        .expect("sealed relation envelope");
        let event_type = envelope.event_type().to_string();

        assert!(
            OutboxConsumer::new(db.clone())
                .backfill_contract_acknowledgement(key, envelope.id(), tenant_id, &event_type,)
                .await
                .is_err(),
            "a missing source cannot be backfilled without exact consumer registration"
        );
        OutboxConsumer::new(db.clone())
            .register_required_event_types(key, std::slice::from_ref(&event_type))
            .await
            .expect("register exact event type");
        assert!(
            !OutboxConsumer::new(db.clone())
                .backfill_contract_acknowledgement(key, envelope.id(), tenant_id, &event_type,)
                .await
                .expect("registered terminal receipt may have a pruned source"),
            "an absent source is a no-op, not a synthetic receipt"
        );

        let txn = db.begin().await.expect("begin source write");
        OutboxTransport::new(db.clone())
            .write_contract_to_outbox(&txn, envelope.clone())
            .await
            .expect("persist canonical source");
        txn.commit().await.expect("commit source");
        assert!(
            OutboxConsumer::new(db.clone())
                .backfill_contract_acknowledgement(key, envelope.id(), tenant_id, &event_type,)
                .await
                .expect("backfill exact source"),
            "a present source row should receive its terminal receipt"
        );
        assert!(
            !OutboxConsumer::new(db.clone())
                .backfill_contract_acknowledgement(key, envelope.id(), tenant_id, &event_type,)
                .await
                .expect("repeated backfill is idempotent")
        );
    }

    #[tokio::test]
    async fn terminal_payload_backfill_rejects_mismatched_canonical_payload() {
        let db = test_db().await;
        let key = "social_graph.index";
        let tenant_id = Uuid::new_v4();
        let envelope = ContractEventEnvelope::new(
            tenant_id,
            None,
            SocialGraphRelationEvent::RelationStateChanged {
                relation_id: Uuid::new_v4(),
                source_user_id: Uuid::new_v4(),
                target_user_id: Uuid::new_v4(),
                relation_kind: "follow".to_string(),
                active: true,
                revision: 1,
            },
        )
        .expect("sealed relation envelope");
        let event_type = envelope.event_type().to_string();
        OutboxConsumer::new(db.clone())
            .register_required_event_types(key, std::slice::from_ref(&event_type))
            .await
            .expect("register exact event type");
        let exact_payload = serde_json::to_value(&envelope).unwrap();
        assert!(
            !OutboxConsumer::new(db.clone())
                .backfill_payload_acknowledgement(
                    key,
                    envelope.id(),
                    tenant_id,
                    &event_type,
                    &exact_payload,
                )
                .await
                .expect("terminal poison receipt may refer to an already-pruned source"),
            "an absent source is a no-op only through the trusted backfill API"
        );

        let txn = db.begin().await.expect("begin source write");
        OutboxTransport::new(db.clone())
            .write_contract_to_outbox(&txn, envelope.clone())
            .await
            .expect("persist canonical source");
        txn.commit().await.expect("commit source");

        let mut wrong_payload = serde_json::to_value(&envelope).unwrap();
        wrong_payload["__terminal_backfill_mismatch"] = serde_json::json!(true);
        assert!(
            OutboxConsumer::new(db.clone())
                .backfill_payload_acknowledgement(
                    key,
                    envelope.id(),
                    tenant_id,
                    &event_type,
                    &wrong_payload,
                )
                .await
                .is_err(),
            "a terminal receipt cannot backfill against a different canonical payload"
        );
        assert!(
            OutboxConsumer::new(db.clone())
                .backfill_contract_envelope_acknowledgement(key, &envelope)
                .await
                .expect("backfill exact payload"),
            "the exact payload should create its receipt"
        );
    }

    #[tokio::test]
    async fn contract_ack_requires_the_exact_canonical_source_payload() {
        let db = test_db().await;
        let key = "social_graph.index";
        let tenant_id = Uuid::new_v4();
        let envelope = ContractEventEnvelope::new(
            tenant_id,
            None,
            SocialGraphRelationEvent::RelationStateChanged {
                relation_id: Uuid::new_v4(),
                source_user_id: Uuid::new_v4(),
                target_user_id: Uuid::new_v4(),
                relation_kind: "follow".to_string(),
                active: true,
                revision: 1,
            },
        )
        .expect("sealed relation envelope");
        let event_type = envelope.event_type().to_string();
        OutboxConsumer::new(db.clone())
            .register_required_event_types(key, std::slice::from_ref(&event_type))
            .await
            .expect("register exact event type");
        let txn = db.begin().await.expect("begin source write");
        OutboxTransport::new(db.clone())
            .write_contract_to_outbox(&txn, envelope.clone())
            .await
            .expect("persist canonical source");
        txn.commit().await.expect("commit source");

        let mut tampered = serde_json::to_value(&envelope).expect("serialize envelope");
        tampered
            .as_object_mut()
            .expect("object envelope")
            .insert("unexpected".to_string(), serde_json::Value::Bool(true));
        let txn = db.begin().await.expect("begin mismatched ack");
        assert!(
            OutboxConsumer::acknowledge_payload_in_transaction(
                &txn,
                key,
                envelope.id(),
                envelope.tenant_id(),
                envelope.event_type(),
                &tampered,
            )
            .await
            .is_err(),
            "a matching UUID and event type must not acknowledge different payload bytes"
        );
        txn.rollback().await.expect("rollback mismatched ack");

        let txn = db.begin().await.expect("begin mismatched tenant ack");
        assert!(
            OutboxConsumer::acknowledge_payload_in_transaction(
                &txn,
                key,
                envelope.id(),
                Uuid::new_v4(),
                envelope.event_type(),
                &serde_json::to_value(&envelope).expect("serialize exact envelope"),
            )
            .await
            .is_err(),
            "a source UUID and payload must not cross tenant boundaries"
        );
        txn.rollback()
            .await
            .expect("rollback mismatched tenant ack");

        let txn = db.begin().await.expect("begin exact ack");
        OutboxConsumer::acknowledge_contract_envelope_in_transaction(&txn, key, &envelope)
            .await
            .expect("ack exact canonical envelope");
        txn.commit().await.expect("commit exact ack");
        let count = db
            .query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS count FROM sys_event_consumer_receipts".to_string(),
            ))
            .await
            .expect("query receipt")
            .expect("receipt count row")
            .try_get::<i64>("", "count")
            .expect("receipt count");
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn effect_replay_rejects_receipts_outside_source_lifetime() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let tenant_id = Uuid::new_v4();
        let event = EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        OutboxTransport::new(db.clone())
            .publish(event.clone())
            .await
            .unwrap();
        // Simulate legacy history with the additive guard removed.
        crate::migration::drop_outbox_ack_time_integrity(&SchemaManager::new(&db))
            .await
            .unwrap();
        for (key, timestamp) in [
            ("consumer.past", "2000-01-01T00:00:00+00:00"),
            ("consumer.future", "2099-01-01T00:00:00+00:00"),
        ] {
            consumer
                .register_required_event_types(key, std::slice::from_ref(&event.event_type))
                .await
                .unwrap();
            // The legacy SQL guard validates identity, not acknowledgement time.
            db.execute_unprepared(&format!(
                "INSERT INTO sys_event_consumer_receipts
                 (outbox_event_id, consumer_key, event_type, acknowledged_at)
                 SELECT id, '{key}', event_type, '{timestamp}' FROM sys_events",
            ))
            .await
            .unwrap();
            let txn = db.begin().await.unwrap();
            let error = OutboxConsumer::reserve_effect_in_transaction(
                &txn,
                key,
                event.id,
                &event.event_type,
            )
            .await
            .expect_err("invalid existing receipt must not admit or confirm an effect");
            assert!(error.to_string().contains("outside source lifetime"));
            txn.rollback().await.unwrap();
        }
    }

    #[tokio::test]
    async fn sql_ack_time_guard_rejects_invalid_inserts_and_legacy_history() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let tenant_id = Uuid::new_v4();
        let event = EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        OutboxTransport::new(db.clone())
            .publish(event.clone())
            .await
            .unwrap();
        let key = "consumer.sql-time";
        consumer
            .register_required_event_types(key, std::slice::from_ref(&event.event_type))
            .await
            .unwrap();
        let insert = |timestamp: &str| {
            format!(
                "INSERT INTO sys_event_consumer_receipts
             (outbox_event_id, consumer_key, event_type, acknowledged_at)
             SELECT id, '{key}', event_type, '{timestamp}' FROM sys_events"
            )
        };
        for timestamp in [
            "2000-01-01T00:00:00+00:00",
            "2099-01-01T00:00:00+00:00",
            "invalid",
        ] {
            assert!(db.execute_unprepared(&insert(timestamp)).await.is_err());
        }
        let manager = SchemaManager::new(&db);
        crate::migration::drop_outbox_ack_time_integrity(&manager)
            .await
            .unwrap();
        db.execute_unprepared(&insert("2000-01-01T00:00:00+00:00"))
            .await
            .unwrap();
        assert!(
            crate::migration::create_outbox_ack_time_integrity(&manager)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn effect_admission_rolls_back_with_owner_writes_and_replays_once() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        let key = "consumer.effect";
        consumer
            .register_required_event_types(key, std::slice::from_ref(&envelope.event_type))
            .await
            .unwrap();
        OutboxTransport::new(db.clone())
            .publish(envelope.clone())
            .await
            .unwrap();
        db.execute_unprepared("CREATE TABLE test_effects (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        for commit in [false, true] {
            let txn = db.begin().await.unwrap();
            assert!(
                OutboxConsumer::reserve_effect_in_transaction(
                    &txn,
                    key,
                    envelope.id,
                    &envelope.event_type
                )
                .await
                .unwrap()
            );
            txn.execute_unprepared("INSERT INTO test_effects VALUES (1)")
                .await
                .unwrap();
            assert!(
                !OutboxConsumer::reserve_effect_in_transaction(
                    &txn,
                    key,
                    envelope.id,
                    &envelope.event_type
                )
                .await
                .unwrap()
            );
            if commit {
                txn.commit().await.unwrap();
            } else {
                txn.rollback().await.unwrap();
            }
        }
        let txn = db.begin().await.unwrap();
        assert!(
            !OutboxConsumer::reserve_effect_in_transaction(
                &txn,
                key,
                envelope.id,
                &envelope.event_type
            )
            .await
            .unwrap()
        );
        txn.commit().await.unwrap();
        let count = db
            .query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS count FROM test_effects",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "count")
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn acknowledgement_requires_registered_event_type() {
        let db = test_db().await;
        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        OutboxTransport::new(db.clone())
            .publish(envelope.clone())
            .await
            .expect("persist event");

        let txn = db.begin().await.expect("begin ack");
        assert!(
            OutboxConsumer::acknowledge_in_transaction(
                &txn,
                "unregistered.consumer",
                envelope.id,
                envelope.event_type.as_str(),
            )
            .await
            .is_err()
        );
        txn.rollback().await.expect("rollback");
    }

    #[tokio::test]
    async fn missing_event_backfill_requires_an_active_consumer() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let key = "consumer.backfill";
        let event_id = Uuid::new_v4();
        assert!(consumer.acknowledge_existing(key, event_id).await.is_err());
        consumer
            .register_required_event_types(key, &["tenant.updated".to_string()])
            .await
            .expect("register");
        consumer
            .acknowledge_existing(key, event_id)
            .await
            .expect("pruned event");
        let txn = db.begin().await.expect("begin");
        assert!(
            OutboxConsumer::acknowledge_in_transaction(&txn, key, event_id, "tenant.updated")
                .await
                .is_err()
        );
        txn.rollback().await.expect("rollback");
        consumer.retire_if_drained(key).await.expect("retire");
        assert!(consumer.acknowledge_existing(key, event_id).await.is_err());
    }

    #[tokio::test]
    async fn consumer_retirement_requires_a_complete_drain() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let event_type = "tenant.updated".to_string();
        consumer
            .register_required_event_types("consumer.retiring", std::slice::from_ref(&event_type))
            .await
            .expect("register consumer");

        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        OutboxTransport::new(db.clone())
            .publish(envelope.clone())
            .await
            .expect("persist event");

        assert!(
            db.execute_unprepared(
                "DELETE FROM sys_event_consumers WHERE consumer_key = 'consumer.retiring'"
            )
            .await
            .is_err(),
            "raw SQL cannot retire a consumer with unacknowledged events"
        );
        assert!(
            db.execute_unprepared("UPDATE sys_event_consumers SET created_at = CURRENT_TIMESTAMP")
                .await
                .is_err(),
            "consumer registrations are immutable"
        );
        assert!(
            consumer
                .retire_if_drained("consumer.retiring")
                .await
                .is_err()
        );
        consumer
            .acknowledge_existing("consumer.retiring", envelope.id)
            .await
            .expect("acknowledge event");
        consumer
            .retire_if_drained("consumer.retiring")
            .await
            .expect("retire drained consumer");
    }

    #[tokio::test]
    async fn retired_consumer_cannot_acknowledge_and_re_registration_preserves_receipts() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let key = "consumer.lifecycle";
        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        let types = [envelope.event_type.clone()];
        consumer
            .register_required_event_types(key, &types)
            .await
            .expect("register");
        OutboxTransport::new(db.clone())
            .publish(envelope.clone())
            .await
            .expect("event");
        consumer
            .acknowledge_existing(key, envelope.id)
            .await
            .expect("ack");
        consumer.retire_if_drained(key).await.expect("retire");
        assert!(
            consumer
                .acknowledge_existing(key, envelope.id)
                .await
                .is_err()
        );
        consumer
            .register_required_event_types(key, &types)
            .await
            .expect("register again");
        consumer
            .retire_if_drained(key)
            .await
            .expect("prior terminal receipt remains valid");
    }

    #[tokio::test]
    async fn receipt_mutation_cannot_invalidate_a_drained_consumer() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let key = "consumer.lifecycle";
        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        consumer
            .register_required_event_types(key, std::slice::from_ref(&envelope.event_type))
            .await
            .expect("register");
        OutboxTransport::new(db.clone())
            .publish(envelope.clone())
            .await
            .expect("event");
        consumer
            .acknowledge_existing(key, envelope.id)
            .await
            .expect("ack");
        assert!(
            db.execute_unprepared(
                "UPDATE sys_event_consumer_receipts SET event_type = 'wrong.type'"
            )
            .await
            .is_err(),
            "receipt identity is immutable"
        );
        assert!(
            db.execute_unprepared("DELETE FROM sys_event_consumer_receipts")
                .await
                .is_err(),
            "a receipt cannot be removed while its source event exists"
        );
        consumer
            .retire_if_drained(key)
            .await
            .expect("valid terminal receipt remains authoritative");
    }

    #[tokio::test]
    async fn raw_receipt_insert_requires_matching_event_and_active_subscription() {
        let db = test_db().await;
        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        OutboxTransport::new(db.clone())
            .publish(envelope.clone())
            .await
            .expect("event");

        let raw = |consumer: &str, event_type: &str| {
            format!(
                "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at) SELECT id, '{}', '{}', CURRENT_TIMESTAMP FROM sys_events",
                consumer, event_type,
            )
        };
        assert!(
            db.execute_unprepared(&raw("unregistered.consumer", &envelope.event_type))
                .await
                .is_err()
        );
        let consumer = OutboxConsumer::new(db.clone());
        consumer
            .register_required_event_types(
                "consumer.receipt-guard",
                std::slice::from_ref(&envelope.event_type),
            )
            .await
            .expect("register");
        assert!(
            db.execute_unprepared(&raw("consumer.receipt-guard", "wrong.event"))
                .await
                .is_err()
        );

        consumer
            .acknowledge_existing("consumer.receipt-guard", envelope.id)
            .await
            .expect("ack");
        let before = db
            .query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT acknowledged_at FROM sys_event_consumer_receipts",
            ))
            .await
            .expect("query")
            .expect("receipt")
            .try_get::<String>("", "acknowledged_at")
            .expect("timestamp");
        db.execute_unprepared("PRAGMA recursive_triggers = OFF")
            .await
            .expect("recursive triggers off");
        let replace = format!(
            "INSERT OR REPLACE INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at) SELECT id, 'consumer.receipt-guard', '{}', '2000-01-01 00:00:00' FROM sys_events",
            envelope.event_type,
        );
        db.execute_unprepared(&replace)
            .await
            .expect("exact duplicate is ignored");
        let after = db
            .query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT acknowledged_at FROM sys_event_consumer_receipts",
            ))
            .await
            .expect("query")
            .expect("receipt")
            .try_get::<String>("", "acknowledged_at")
            .expect("timestamp");
        assert_eq!(
            after, before,
            "SQLite REPLACE cannot rewrite a terminal ACK"
        );
    }

    #[tokio::test]
    async fn registration_replace_cannot_rewrite_the_original_registry_row() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        consumer
            .register_required_event_types(
                "consumer.registry-guard",
                &["tenant.updated".to_string()],
            )
            .await
            .expect("register");
        let before = db.query_one_raw(sea_orm::Statement::from_string(
            db.get_database_backend(),
            "SELECT created_at FROM sys_event_consumers WHERE consumer_key = 'consumer.registry-guard'",
        )).await.expect("query").expect("registration")
            .try_get::<String>("", "created_at").expect("timestamp");
        db.execute_unprepared(
            "INSERT OR REPLACE INTO sys_event_consumers (event_type, consumer_key, created_at) VALUES ('tenant.updated', 'consumer.registry-guard', '2000-01-01 00:00:00')"
        ).await.expect("exact duplicate is ignored");
        let after = db.query_one_raw(sea_orm::Statement::from_string(
            db.get_database_backend(),
            "SELECT created_at FROM sys_event_consumers WHERE consumer_key = 'consumer.registry-guard'",
        )).await.expect("query").expect("registration")
            .try_get::<String>("", "created_at").expect("timestamp");
        assert_eq!(
            after, before,
            "SQLite REPLACE cannot rewrite registration history"
        );
    }

    #[tokio::test]
    async fn registry_mutations_reject_cross_row_trigger_rewrites() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let key = "consumer.registry-witness";
        let types = ["tenant.created".to_string(), "tenant.updated".to_string()];
        db.execute_unprepared(
            "CREATE TRIGGER remove_earlier_subscription AFTER INSERT ON sys_event_consumers
             WHEN NEW.event_type = 'tenant.updated'
             BEGIN DELETE FROM sys_event_consumers
             WHERE consumer_key = NEW.consumer_key AND event_type = 'tenant.created'; END",
        )
        .await
        .unwrap();
        assert!(
            consumer
                .register_required_event_types(key, &types)
                .await
                .is_err()
        );
        let txn = db.begin().await.unwrap();
        assert!(
            OutboxConsumer::registry_snapshot(&txn, key)
                .await
                .unwrap()
                .is_empty()
        );
        txn.rollback().await.unwrap();
        db.execute_unprepared("DROP TRIGGER remove_earlier_subscription")
            .await
            .unwrap();
        consumer
            .register_required_event_types(key, &types)
            .await
            .unwrap();

        db.execute_unprepared(
            "CREATE TRIGGER restore_subscription AFTER DELETE ON sys_event_consumers
             WHEN OLD.event_type = 'tenant.updated'
             BEGIN INSERT INTO sys_event_consumers (event_type, consumer_key, created_at)
             VALUES (OLD.event_type, OLD.consumer_key, OLD.created_at); END",
        )
        .await
        .unwrap();
        assert!(consumer.retire_if_drained(key).await.is_err());
        let txn = db.begin().await.unwrap();
        assert_eq!(
            OutboxConsumer::registry_snapshot(&txn, key)
                .await
                .unwrap()
                .len(),
            2
        );
        txn.rollback().await.unwrap();
        db.execute_unprepared("DROP TRIGGER restore_subscription")
            .await
            .unwrap();
        consumer.retire_if_drained(key).await.unwrap();
    }

    #[tokio::test]
    async fn suppressed_registration_and_ack_do_not_admit_effects() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let tenant_id = Uuid::new_v4();
        let event = EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        let types = [event.event_type.clone()];
        db.execute_unprepared("CREATE TRIGGER suppress_registration BEFORE INSERT ON sys_event_consumers BEGIN SELECT RAISE(IGNORE); END").await.unwrap();
        assert!(
            consumer
                .register_required_event_types("consumer.suppressed", &types)
                .await
                .is_err()
        );
        db.execute_unprepared("DROP TRIGGER suppress_registration")
            .await
            .unwrap();
        consumer
            .register_required_event_types("consumer.suppressed", &types)
            .await
            .unwrap();
        OutboxTransport::new(db.clone())
            .publish(event.clone())
            .await
            .unwrap();
        db.execute_unprepared("CREATE TRIGGER suppress_ack BEFORE INSERT ON sys_event_consumer_receipts BEGIN SELECT RAISE(IGNORE); END").await.unwrap();
        let txn = db.begin().await.unwrap();
        assert!(
            OutboxConsumer::reserve_effect_in_transaction(
                &txn,
                "consumer.suppressed",
                event.id,
                &event.event_type
            )
            .await
            .is_err()
        );
        txn.rollback().await.unwrap();
        db.execute_unprepared("DROP TRIGGER suppress_ack")
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        assert!(
            OutboxConsumer::reserve_effect_in_transaction(
                &txn,
                "consumer.suppressed",
                event.id,
                &event.event_type
            )
            .await
            .unwrap()
        );
        txn.commit().await.unwrap();
    }

    #[tokio::test]
    async fn receipt_insert_cannot_rewrite_source_before_effect_admission() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db.clone());
        let tenant_id = Uuid::new_v4();
        let event = EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        consumer
            .register_required_event_types(
                "consumer.source",
                std::slice::from_ref(&event.event_type),
            )
            .await
            .unwrap();
        OutboxTransport::new(db.clone())
            .publish(event.clone())
            .await
            .unwrap();
        let before = sys_event::Entity::find_by_id(event.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        // Isolate independent readback from the state guard.
        db.execute_unprepared("DROP TRIGGER outbox_event_state_update_guard")
            .await
            .unwrap();
        db.execute_unprepared(
            "CREATE TRIGGER rewrite_source_after_ack AFTER INSERT ON sys_event_consumer_receipts
             BEGIN UPDATE sys_events SET last_error = 'unexpected rewrite' WHERE id = NEW.outbox_event_id; END",
        ).await.unwrap();
        let txn = db.begin().await.unwrap();
        let error = OutboxConsumer::reserve_effect_in_transaction(
            &txn,
            "consumer.source",
            event.id,
            &event.event_type,
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("acknowledgement authority changed")
        );
        txn.rollback().await.unwrap();
        assert_eq!(
            sys_event::Entity::find_by_id(event.id)
                .one(&db)
                .await
                .unwrap(),
            Some(before)
        );
        assert!(receipt::Entity::find().one(&db).await.unwrap().is_none());
        db.execute_unprepared("DROP TRIGGER rewrite_source_after_ack")
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        assert!(
            OutboxConsumer::reserve_effect_in_transaction(
                &txn,
                "consumer.source",
                event.id,
                &event.event_type
            )
            .await
            .unwrap()
        );
        txn.commit().await.unwrap();
    }

    #[tokio::test]
    async fn registration_rejects_empty_or_invalid_contracts() {
        let db = test_db().await;
        let consumer = OutboxConsumer::new(db);
        assert!(
            consumer
                .register_required_event_types("", &["tenant.updated".to_string()])
                .await
                .is_err()
        );
        assert!(
            consumer
                .register_required_event_types("valid.consumer", &[])
                .await
                .is_err()
        );
        assert!(
            consumer
                .register_required_event_types("valid.consumer", &[" tenant.updated".to_string()],)
                .await
                .is_err()
        );
    }
}
