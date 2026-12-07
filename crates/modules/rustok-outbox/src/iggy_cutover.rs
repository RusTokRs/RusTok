use std::collections::BTreeSet;

use rustok_core::{Error, Result};
use rustok_events::event_schemas;
use rustok_iggy::{IggyCutoverBoundary, producer::event_topic};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction,
    EntityTrait, ExprTrait, IsolationLevel, QueryFilter, QuerySelect, Set, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use crate::retention::{
    no_open_dispatch_attempt_predicate, required_consumers_acknowledged_predicate,
};
use crate::{IggyBrokerDelivery, entity};

#[cfg(test)]
mod tests;

mod record {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "outbox_iggy_cutovers")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub target_route: String,
        pub source_route: String,
        pub group_name: String,
        pub boundaries: Json,
        pub initialized: bool,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// Prepares one independent Iggy route under coordinated publisher and
/// consumer quiescence. The stored record certifies initialization, not that
/// the host has activated or exclusively owns the deployment route.
pub struct IggyCutover<'a> {
    db: &'a DatabaseConnection,
    source_route: &'a str,
    target: &'a IggyBrokerDelivery,
    group_name: &'a str,
}

impl<'a> IggyCutover<'a> {
    /// Retains a previously admitted group's identity. A new broker route
    /// receives its own group so the former broker's offsets keep their scope.
    pub async fn module_group(
        db: &DatabaseConnection,
        target: &IggyBrokerDelivery,
    ) -> Result<String> {
        let existing = record::Entity::find_by_id(target.delivery_route().to_owned())
            .one(db)
            .await?;
        Ok(existing.map_or_else(
            || {
                format!(
                    "rustok-module-delivery-{}",
                    target.broker().admitted_route_fingerprint()
                )
            },
            |record| record.group_name,
        ))
    }

    pub fn new(
        db: &'a DatabaseConnection,
        source_route: &'a str,
        target: &'a IggyBrokerDelivery,
        group_name: &'a str,
    ) -> Result<Self> {
        for value in [source_route, target.delivery_route(), group_name] {
            if value.is_empty()
                || value.len() > 128
                || value.trim() != value
                || value.chars().any(char::is_control)
            {
                return Err(Error::Validation("invalid Iggy cutover identity".into()));
            }
        }
        if source_route == target.delivery_route() || group_name.len() + ".handlers".len() > 128 {
            return Err(Error::Validation(
                "Iggy cutover requires a distinct route and valid delivery group".into(),
            ));
        }
        Ok(Self {
            db,
            source_route,
            target,
            group_name,
        })
    }

    /// On first activation, the deployment must have drained and stopped the
    /// previous publishers. Subsequent starts verify the initialized group
    /// and use its current offsets while the route remains live.
    pub async fn ensure_initialized(&self) -> Result<()> {
        Self::verify_other_consumer_routes_drained(self.db, Some(self.target.delivery_route()))
            .await?;
        let records = record::Entity::find()
            .filter(
                record::Column::GroupName
                    .eq(self.group_name)
                    .or(record::Column::TargetRoute.eq(self.target.delivery_route())),
            )
            .all(self.db)
            .await?;
        if records.iter().any(|record| {
            record.target_route != self.target.delivery_route()
                || record.group_name != self.group_name
        }) {
            return Err(Error::Validation(
                "Iggy module group and route differ from existing cutover evidence; reconcile before changing delivery"
                    .into(),
            ));
        }
        if let Some(saved) = records.first() {
            if saved.initialized {
                for boundary in self.boundaries(saved)? {
                    self.target
                        .broker()
                        .verify_initialized_cutover(&boundary)
                        .await?;
                }
                return Ok(());
            }
            return self.initialize().await;
        }

        self.load_after_drain().await?;
        for topic in topics() {
            self.target
                .broker()
                .open_persistent_contract_consumer_group(self.group_name, topic)
                .await?
                .shutdown()
                .await?;
        }
        self.prepare().await?;
        self.initialize().await
    }

    /// Checks that switching away from the independent route leaves no
    /// broker deliveries whose required effects still depend on its group.
    pub async fn verify_local_resume(db: &impl ConnectionTrait) -> Result<()> {
        rustok_outbox_storage::OutboxConsumer::verify_completion_schema(db).await?;
        Self::verify_other_consumer_routes_drained(db, None).await
    }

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
        Self::verify_standalone_drain_in_tx(&txn).await?;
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
                txn.execute_unprepared(
                    "LOCK TABLE outbox_temporal_clock IN ACCESS SHARE MODE NOWAIT",
                )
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

        let now = rustok_outbox_storage::database_now(txn).await?;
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

    async fn verify_other_consumer_routes_drained(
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

    /// Saves the reviewed broker boundaries after verifying the Outbox drain.
    /// A retry reuses an existing record, even if the broker has since moved.
    pub async fn prepare(&self) -> Result<()> {
        if let Some(saved) = self.load_after_drain().await? {
            self.boundaries(&saved)?;
            return Ok(());
        }

        let mut boundaries = Vec::new();
        for topic in topics() {
            boundaries.push(
                self.target
                    .broker()
                    .capture_cutover_boundary(self.group_name, topic)
                    .await?,
            );
        }
        let expected = record::Model {
            target_route: self.target.delivery_route().to_owned(),
            source_route: self.source_route.to_owned(),
            group_name: self.group_name.to_owned(),
            boundaries: serde_json::to_value(&boundaries)?,
            initialized: false,
        };
        let txn = self.begin_drained().await?;
        if let Some(saved) = self.find(&txn).await? {
            self.boundaries(&saved)?;
            if saved.boundaries != expected.boundaries {
                return Err(Error::Validation(
                    "an Iggy cutover is already recorded with different boundaries".into(),
                ));
            }
        } else {
            let inserted = record::Entity::insert(record::ActiveModel::from(expected.clone()))
                .exec_without_returning(&txn)
                .await?;
            if inserted != 1 || self.find(&txn).await?.as_ref() != Some(&expected) {
                return Err(Error::Validation(
                    "Iggy cutover preparation readback mismatch".into(),
                ));
            }
            Self::verify_drained(&txn).await?;
        }
        txn.commit().await?;
        Ok(())
    }

    /// Applies the saved boundary on each topic. A failed attempt retains the
    /// same plan for resume. No SQL transaction spans the broker calls.
    pub async fn initialize(&self) -> Result<()> {
        let saved = self
            .load_after_drain()
            .await?
            .ok_or_else(|| Error::Validation("Iggy cutover requires a saved boundary".into()))?;
        let boundaries = self.boundaries(&saved)?;
        let broker = self.target.broker();
        for boundary in &boundaries {
            broker.initialize_cutover(boundary).await?;
        }
        for boundary in boundaries {
            let observed = broker
                .capture_cutover_boundary(self.group_name, boundary.topic())
                .await?;
            let offsets = broker
                .committed_group_offsets(self.group_name, boundary.topic())
                .await?;
            let expected = boundary
                .offsets()
                .iter()
                .filter_map(|(&partition, offset)| offset.map(|offset| (partition, offset)));
            if observed != boundary || !offsets.into_iter().eq(expected) {
                return Err(Error::Validation(
                    "Iggy cutover positions changed before recording initialization".into(),
                ));
            }
        }
        self.record_initialization(&saved).await
    }

    async fn record_initialization(&self, saved: &record::Model) -> Result<()> {
        let txn = self.begin_drained().await?;
        let mut expected = saved.clone();
        expected.initialized = true;
        let current = self.find(&txn).await?;
        if current.as_ref() != Some(&expected) {
            if current.as_ref() != Some(saved) {
                return Err(Error::Validation(
                    "Iggy cutover record changed during initialization".into(),
                ));
            }
            let changed = record::Entity::update_many()
                .filter(record::Column::TargetRoute.eq(&saved.target_route))
                .filter(record::Column::Initialized.eq(false))
                .set(record::ActiveModel {
                    initialized: Set(true),
                    ..Default::default()
                })
                .exec(&txn)
                .await?;
            if changed.rows_affected != 1 || self.find(&txn).await?.as_ref() != Some(&expected) {
                return Err(Error::Validation(
                    "Iggy cutover initialization readback mismatch".into(),
                ));
            }
            Self::verify_drained(&txn).await?;
        }
        txn.commit().await?;
        Ok(())
    }

    fn boundaries(&self, saved: &record::Model) -> Result<Vec<IggyCutoverBoundary>> {
        let boundaries: Vec<IggyCutoverBoundary> =
            serde_json::from_value(saved.boundaries.clone())?;
        let expected_topics = topics();
        if saved.source_route != self.source_route
            || saved.group_name != self.group_name
            || boundaries.len() != expected_topics.len()
            || boundaries
                .iter()
                .map(IggyCutoverBoundary::topic)
                .collect::<BTreeSet<_>>()
                != expected_topics
            || boundaries.iter().any(|boundary| {
                boundary.group_name() != self.group_name
                    || boundary.route_fingerprint()
                        != self.target.broker().admitted_route_fingerprint()
            })
        {
            return Err(Error::Validation(
                "Iggy cutover record does not match the expected route, group, and topics".into(),
            ));
        }
        Ok(boundaries)
    }

    async fn find(&self, txn: &DatabaseTransaction) -> Result<Option<record::Model>> {
        Ok(
            record::Entity::find_by_id(self.target.delivery_route().to_owned())
                .one(txn)
                .await?,
        )
    }

    async fn load_after_drain(&self) -> Result<Option<record::Model>> {
        let txn = self.begin_drained().await?;
        let saved = self.find(&txn).await?;
        txn.commit().await?;
        Ok(saved)
    }

    async fn begin_drained(&self) -> Result<DatabaseTransaction> {
        let txn = self.db.begin().await?;
        match txn.get_database_backend() {
            DatabaseBackend::Postgres => {
                txn.execute_unprepared(
                    "LOCK TABLE outbox_iggy_cutovers IN SHARE ROW EXCLUSIVE MODE NOWAIT",
                )
                .await?;
                txn.execute_unprepared("LOCK TABLE sys_events, outbox_delivery_checkpoints, outbox_dispatch_attempts IN SHARE MODE NOWAIT").await?;
            }
            DatabaseBackend::Sqlite => {
                txn.execute_unprepared(
                    "UPDATE outbox_iggy_cutovers SET initialized = initialized WHERE 1 = 0",
                )
                .await?;
            }
            _ => {
                return Err(Error::Validation(
                    "unsupported Iggy cutover database".into(),
                ));
            }
        }
        Self::verify_drained(&txn).await?;
        Self::verify_other_consumer_routes_drained(&txn, Some(self.target.delivery_route()))
            .await?;
        Ok(txn)
    }

    async fn verify_drained(txn: &DatabaseTransaction) -> Result<()> {
        let blocker = txn.query_one_raw(Statement::from_string(
            txn.get_database_backend(),
            "SELECT source.id, source.status
             FROM sys_events AS source
             WHERE source.status = 'failed'
                OR (source.status = 'pending' AND (
                    source.claimed_by IS NOT NULL OR source.claimed_at IS NOT NULL
                    OR source.retry_count > 0 OR source.next_attempt_at IS NOT NULL
                    OR EXISTS (SELECT 1 FROM outbox_delivery_checkpoints AS checkpoint WHERE checkpoint.event_id = source.id)
                    OR EXISTS (SELECT 1 FROM outbox_dispatch_attempts AS attempt WHERE attempt.event_id = source.id)
                ))
             LIMIT 1",
        )).await?;
        if let Some(blocker) = blocker {
            let id = blocker.try_get::<Uuid>("", "id")?;
            let status = blocker.try_get::<String>("", "status")?;
            return Err(Error::Validation(format!(
                "Outbox cutover blocked by event {id} in {status} status"
            )));
        }
        Ok(())
    }
}

fn topics() -> BTreeSet<&'static str> {
    event_schemas()
        .map(|schema| event_topic(schema.event_type))
        .collect()
}
