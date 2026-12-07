use super::*;
use sea_orm::{ExprTrait, QueryOrder};
use sha2::{Digest, Sha256};

mod completion {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "outbox_consumer_completed_events")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub cursor_key: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub outbox_event_id: Uuid,
        pub route: String,
        pub topic: String,
        pub partition: i64,
        pub broker_offset: i64,
        pub envelope_digest: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

mod position {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, Eq, DeriveEntityModel)]
    #[sea_orm(table_name = "outbox_consumer_positions")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub cursor_key: String,
        #[sea_orm(primary_key, auto_increment = false)]
        pub outbox_event_id: Uuid,
        pub handler_key: String,
        pub route: String,
        pub topic: String,
        pub partition: i64,
        pub broker_offset: i64,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}

    impl ActiveModelBehavior for ActiveModel {}
}

/// One registered delivery group on a broker route that binds the stream and
/// topic incarnations. Partition numbers are one-based.
pub struct ConsumerPositionScope {
    handler_key: String,
    cursor_key: String,
    route: String,
    topic: String,
}

impl ConsumerPositionScope {
    pub fn new(handler_key: &str, cursor_key: &str, route: &str, topic: &str) -> Result<Self> {
        for key in [handler_key, cursor_key, route, topic] {
            validate_consumer_key(key)?;
        }
        if handler_key == cursor_key {
            return Err(Error::Validation(
                "outbox position requires distinct obligations".into(),
            ));
        }
        Ok(Self {
            handler_key: handler_key.to_owned(),
            cursor_key: cursor_key.to_owned(),
            route: route.to_owned(),
            topic: topic.to_owned(),
        })
    }

    fn position(
        &self,
        source: &sys_event::Model,
        partition: u32,
        offset: u64,
    ) -> Result<position::Model> {
        if partition == 0 {
            return Err(Error::Validation(
                "invalid outbox consumer partition".into(),
            ));
        }
        let broker_offset = i64::try_from(offset).map_err(|_| {
            Error::Validation("outbox consumer offset exceeds durable range".into())
        })?;
        Ok(position::Model {
            cursor_key: self.cursor_key.clone(),
            outbox_event_id: source.id,
            handler_key: self.handler_key.clone(),
            route: self.route.clone(),
            topic: self.topic.clone(),
            partition: i64::from(partition),
            broker_offset,
        })
    }

    fn candidates(&self) -> sea_orm::Select<position::Entity> {
        position::Entity::find()
            .filter(position::Column::CursorKey.eq(&self.cursor_key))
            .filter(position::Column::Topic.eq(&self.topic))
    }
}

impl OutboxConsumer {
    /// Checks that legacy broker completion evidence can be read by the caller.
    pub async fn verify_completion_schema(db: &impl ConnectionTrait) -> Result<()> {
        completion::Entity::find().limit(0).all(db).await?;
        Ok(())
    }

    /// Persists the completion and exact broker position before attempting the
    /// broker commit. Returns false on a duplicate with a settled cursor.
    pub async fn prepare_position(
        &self,
        scope: &ConsumerPositionScope,
        source: &sys_event::Model,
        partition: u32,
        offset: u64,
        envelope: &ContractEventEnvelope,
    ) -> Result<bool> {
        if envelope.id() != source.id {
            return Err(Error::Validation(
                "Iggy completion event ID mismatch".into(),
            ));
        }
        let expected = scope.position(source, partition, offset)?;
        let txn = self.db.begin().await?;
        let pending =
            Self::acknowledge_source_on(&txn, &scope.cursor_key, source, ReceiptAction::Inspect)
                .await?;
        if !pending {
            txn.commit().await?;
            return Ok(false);
        }
        Self::ensure_bound_route_on(&txn, source.id, &scope.route).await?;
        reserve_position_writes(&txn).await?;
        Self::acknowledge_source_on(&txn, &scope.handler_key, source, ReceiptAction::Record)
            .await?;
        let find = || position::Entity::find_by_id((scope.cursor_key.clone(), source.id));
        if find().one(&txn).await?.is_none() {
            position::Entity::insert(position::ActiveModel::from(expected.clone()))
                .exec_without_returning(&txn)
                .await?;
        }
        if find().one(&txn).await?.as_ref() != Some(&expected) {
            return Err(Error::Validation(
                "outbox consumer position conflicts with stored delivery".into(),
            ));
        }
        Self::record_completed_event(&txn, expected, envelope_digest(envelope)?).await?;
        txn.commit().await?;
        Ok(true)
    }

    // The source lock serializes first completion with retries and retention.
    async fn record_completed_event(
        txn: &DatabaseTransaction,
        position: position::Model,
        digest: String,
    ) -> Result<()> {
        if txn.get_database_backend() == DatabaseBackend::Postgres {
            txn.execute_unprepared(
                "LOCK TABLE outbox_consumer_completed_events IN ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        let expected = completion::Model {
            cursor_key: position.cursor_key,
            outbox_event_id: position.outbox_event_id,
            route: position.route,
            topic: position.topic,
            partition: position.partition,
            broker_offset: position.broker_offset,
            envelope_digest: digest,
        };
        let find = || {
            completion::Entity::find_by_id((expected.cursor_key.clone(), expected.outbox_event_id))
        };
        if find().one(txn).await?.is_none() {
            completion::Entity::insert(completion::ActiveModel::from(expected.clone()))
                .exec_without_returning(txn)
                .await?;
        }
        if find().one(txn).await?.as_ref() != Some(&expected) {
            return Err(Error::Validation(
                "Iggy completion evidence readback mismatch".into(),
            ));
        }
        Ok(())
    }

    /// Checks a redelivery whose source was removed by retention. A matching
    /// digest can only authorize acknowledgement on the original route and
    /// partition, at the original position or a later duplicate position.
    pub async fn verify_completed_event(
        &self,
        scope: &ConsumerPositionScope,
        envelope: &ContractEventEnvelope,
        partition: u32,
        offset: u64,
    ) -> Result<()> {
        let completed = completion::Entity::find_by_id((scope.cursor_key.clone(), envelope.id()))
            .one(&self.db)
            .await?;
        let offset = i64::try_from(offset)
            .map_err(|_| Error::Validation("Iggy replay offset exceeds durable range".into()))?;
        let Some(completed) = completed else {
            return Err(Error::External(format!(
                "Iggy event {} has no Outbox source or completion evidence",
                envelope.id()
            )));
        };
        if completed.route != scope.route
            || completed.topic != scope.topic
            || completed.partition != i64::from(partition)
            || completed.broker_offset > offset
            || completed.envelope_digest != envelope_digest(envelope)?
        {
            return Err(Error::Validation(format!(
                "Iggy event {} does not match completed delivery evidence",
                envelope.id()
            )));
        }
        Ok(())
    }

    /// Releases exactly the position prepared before the broker commit.
    pub async fn settle_position(
        &self,
        scope: &ConsumerPositionScope,
        source: &sys_event::Model,
        partition: u32,
        offset: u64,
    ) -> Result<()> {
        self.release_position(&scope.position(source, partition, offset)?, source)
            .await?;
        Ok(())
    }

    pub async fn has_pending_positions(&self, scope: &ConsumerPositionScope) -> Result<bool> {
        if scope
            .candidates()
            .filter(
                position::Column::Route
                    .ne(&scope.route)
                    .or(position::Column::HandlerKey.ne(&scope.handler_key)),
            )
            .one(&self.db)
            .await?
            .is_some()
        {
            return Err(Error::Validation(
                "outbox consumer positions belong to another broker route or handler".into(),
            ));
        }
        Ok(scope.candidates().one(&self.db).await?.is_some())
    }

    /// Releases a bounded batch using actual stored group offsets from the
    /// same admitted route. Missing partitions never qualify.
    pub async fn reconcile_positions(
        &self,
        scope: &ConsumerPositionScope,
        committed: &BTreeMap<u32, u64>,
        limit: u64,
    ) -> Result<u64> {
        if !(1..=crate::MAX_RETENTION_BATCH_SIZE).contains(&limit) {
            return Err(Error::Validation(
                "invalid outbox position reconciliation limit".into(),
            ));
        }
        let mut examined = 0;
        let mut released = 0;
        for (&partition, &offset) in committed {
            let rows = scope
                .candidates()
                .filter(position::Column::Route.eq(&scope.route))
                .filter(position::Column::HandlerKey.eq(&scope.handler_key))
                .filter(position::Column::Partition.eq(i64::from(partition)))
                .filter(
                    position::Column::BrokerOffset.lte(i64::try_from(offset).unwrap_or(i64::MAX)),
                )
                .order_by_asc(position::Column::BrokerOffset)
                .limit(limit - examined)
                .all(&self.db)
                .await?;
            examined += rows.len() as u64;
            for row in rows {
                // A concurrent settlement may already have released and pruned it.
                if let Some(source) = sys_event::Entity::find_by_id(row.outbox_event_id)
                    .one(&self.db)
                    .await?
                {
                    released += u64::from(self.release_position(&row, &source).await?);
                }
            }
            if examined == limit {
                break;
            }
        }
        Ok(released)
    }

    async fn release_position(
        &self,
        expected: &position::Model,
        source: &sys_event::Model,
    ) -> Result<bool> {
        let txn = self.db.begin().await?;
        let find = || {
            position::Entity::find_by_id((expected.cursor_key.clone(), expected.outbox_event_id))
        };
        let pending = match Self::acknowledge_source_on(
            &txn,
            &expected.cursor_key,
            source,
            ReceiptAction::Inspect,
        )
        .await
        {
            Ok(pending) => pending,
            Err(sea_orm::DbErr::RecordNotFound(_)) => false,
            Err(error) => return Err(error.into()),
        };
        reserve_position_writes(&txn).await?;
        match (pending, find().one(&txn).await?) {
            (true, Some(current)) if current == *expected => {}
            (false, None) => {
                txn.commit().await?;
                return Ok(false);
            }
            _ => {
                return Err(Error::Validation(
                    "outbox consumer position changed before settlement".into(),
                ));
            }
        }
        Self::ensure_bound_route_on(&txn, source.id, &expected.route).await?;
        if Self::acknowledge_source_on(&txn, &expected.handler_key, source, ReceiptAction::Inspect)
            .await?
        {
            return Err(Error::Validation(
                "outbox consumer position has no handler receipt".into(),
            ));
        }
        Self::acknowledge_source_on(&txn, &expected.cursor_key, source, ReceiptAction::Record)
            .await?;
        if find().one(&txn).await?.as_ref() != Some(expected) {
            return Err(Error::Validation(
                "outbox consumer position was rewritten during settlement".into(),
            ));
        }
        let deleted = position::Entity::delete_by_id((expected.cursor_key.clone(), source.id))
            .exec(&txn)
            .await?;
        if deleted.rows_affected != 1 || find().one(&txn).await?.is_some() {
            return Err(Error::Validation(
                "outbox consumer position settlement mismatch".into(),
            ));
        }
        txn.commit().await?;
        Ok(true)
    }
}

fn envelope_digest(envelope: &ContractEventEnvelope) -> Result<String> {
    let mut canonical = serde_json::to_value(envelope)?;
    canonical.sort_all_objects();
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&canonical)?)))
}

async fn reserve_position_writes(txn: &DatabaseTransaction) -> Result<()> {
    if txn.get_database_backend() == DatabaseBackend::Postgres {
        txn.execute_unprepared("LOCK TABLE outbox_consumer_positions IN ROW EXCLUSIVE MODE NOWAIT")
            .await?;
    }
    Ok(())
}
