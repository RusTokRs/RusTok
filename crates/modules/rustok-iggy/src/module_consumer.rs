use std::sync::Arc;

use rustok_core::events::{AcknowledgedModuleDelivery, EventBus, EventTransport};
use rustok_core::{Error, Result};
use rustok_iggy_connector::TopicDurability;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait, Value};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::producer::event_topic;
use crate::{ConsumedContractEvent, IggyTransport, PersistentContractConsumerGroup};

/// Completes module delivery from the standalone Iggy profile. The broker
/// supplies the source event. PostgreSQL stores only completion evidence.
pub struct IggyModuleConsumer {
    group: PersistentContractConsumerGroup,
    db: DatabaseConnection,
    route: String,
    group_name: String,
    topic: String,
    effects: Arc<dyn EventTransport>,
}

impl IggyModuleConsumer {
    pub async fn open(
        db: DatabaseConnection,
        broker: &IggyTransport,
        group_name: &str,
        topic: &str,
        listeners: EventBus,
        decorate: impl FnOnce(Arc<dyn EventTransport>) -> Arc<dyn EventTransport>,
    ) -> Result<Self> {
        let local = Arc::new(AcknowledgedModuleDelivery::new(listeners)?);
        if db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::Validation(
                "standalone Iggy module delivery requires PostgreSQL".into(),
            ));
        }
        if group_name.is_empty()
            || group_name.len() > 255
            || group_name.trim() != group_name
            || group_name.chars().any(char::is_control)
        {
            return Err(Error::Validation(
                "invalid Iggy module consumer group".into(),
            ));
        }
        if !rustok_events::event_schemas().any(|schema| event_topic(schema.event_type) == topic) {
            return Err(Error::Validation(
                "invalid Iggy module consumer topic".into(),
            ));
        }
        if broker.config().topology.consumer_offset_durability != TopicDurability::Persisted {
            return Err(Error::Validation(
                "Iggy module delivery requires persisted consumer offsets".into(),
            ));
        }
        // Verify the migration before joining a group with delivery authority.
        db.execute_unprepared("SELECT 1 FROM iggy_module_completions LIMIT 0")
            .await?;
        broker.verify_admitted_route().await?;
        let group = broker
            .open_persistent_contract_consumer_group(group_name, topic)
            .await?;
        Ok(Self {
            group,
            db,
            route: broker.admitted_route_fingerprint().to_owned(),
            group_name: group_name.to_owned(),
            topic: topic.to_owned(),
            effects: decorate(local),
        })
    }

    /// Any failure leaves the cursor unacknowledged. Close and reopen the
    /// consumer after a failure so the exact outstanding message can be read.
    pub async fn process_next(&mut self) -> Result<bool> {
        let Some(event) = self.group.receive().await? else {
            return Ok(false);
        };
        self.deliver(&event).await?;
        Ok(true)
    }

    /// Listens for shutdown while receiving. After an effect is admitted,
    /// finish its durable completion and cursor acknowledgement before closing.
    /// A delivery received during shutdown is left for its next owner.
    pub async fn consume_until_stop(&mut self, stop: &mut watch::Receiver<bool>) -> Result<()> {
        loop {
            let event = tokio::select! {
                biased;
                _ = stop.wait_for(|stopped| *stopped) => break,
                event = self.group.receive() => event?,
            };
            if stop.has_changed().is_err() || *stop.borrow() {
                break;
            }
            let event =
                event.ok_or_else(|| Error::External("Iggy module delivery stream ended".into()))?;
            self.deliver(&event).await?;
        }
        Ok(())
    }

    pub async fn run(mut self, mut stop: watch::Receiver<bool>) -> Result<()> {
        let result = self.consume_until_stop(&mut stop).await;
        let closed = self.shutdown().await;
        if let (Err(_), Err(error)) = (&result, &closed) {
            tracing::error!(topic = self.topic, %error, "Could not close failed Iggy consumer");
        }
        result.and(closed)
    }

    async fn deliver(&self, event: &ConsumedContractEvent) -> Result<()> {
        self.complete(event).await?;
        self.group.acknowledge(event).await
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.group.shutdown().await
    }

    async fn complete(&self, event: &ConsumedContractEvent) -> Result<()> {
        if event.ack_token().is_none_or(str::is_empty) {
            return Err(Error::External(
                "Iggy module delivery has no acknowledgement token".into(),
            ));
        }
        if event.topic != self.topic || event_topic(event.envelope.event_type()) != self.topic {
            return Err(Error::Validation(
                "Iggy event is on the wrong module topic".into(),
            ));
        }
        let offset = event
            .offset()
            .and_then(|offset| i64::try_from(offset).ok())
            .filter(|_| event.partition > 0)
            .ok_or_else(|| Error::Validation("Iggy module event has no valid position".into()))?;
        let id = event.envelope.id();
        let partition = i64::from(event.partition);
        let hash = Sha256::digest(event.raw_payload()).to_vec();
        let scope = || {
            [
                self.route.as_str().into(),
                self.group_name.as_str().into(),
                self.topic.as_str().into(),
                id.into(),
            ]
        };

        let txn = self.db.begin().await?;
        // Fence concurrent attempts for this exact event. The owner effects
        // can use separate connections and must remain idempotent if they
        // commit before this transaction records their completion.
        let lock_identity = serde_json::to_string(&(
            "rustok.iggy.module_completion",
            &self.route,
            &self.group_name,
            &self.topic,
            id,
        ))?;
        let locked = txn
            .query_one_raw(statement(
                "SELECT pg_catalog.pg_try_advisory_xact_lock(
                    pg_catalog.hashtextextended($1, 0)) AS acquired",
                [lock_identity.into()],
            ))
            .await?
            .ok_or_else(|| Error::Internal("missing Iggy module lock result".into()))?
            .try_get::<bool>("", "acquired")?;
        if !locked {
            return Err(Error::External(
                "Iggy module event is already being processed".into(),
            ));
        }

        let completed = txn
            .query_one_raw(statement(
                "SELECT partition, first_offset, payload_hash FROM iggy_module_completions
                 WHERE route = $1 AND consumer_group = $2 AND topic = $3 AND event_id = $4",
                scope(),
            ))
            .await?;
        if let Some(completed) = completed {
            if completed.try_get::<i64>("", "partition")? != partition
                || completed.try_get::<i64>("", "first_offset")? > offset
                || completed.try_get::<Vec<u8>>("", "payload_hash")? != hash
            {
                return Err(Error::Validation(
                    "Iggy module replay conflicts with its completion".into(),
                ));
            }
        } else {
            self.effects
                .publish_contract(event.envelope.clone())
                .await?;
            let inserted = txn
                .query_one_raw(statement(
                    "INSERT INTO iggy_module_completions
                        (route, consumer_group, topic, event_id, partition, first_offset, payload_hash)
                     VALUES ($1, $2, $3, $4, $5, $6, $7)
                     RETURNING partition, first_offset, payload_hash",
                    scope().into_iter().chain([partition.into(), offset.into(), hash.clone().into()]),
                ))
                .await?;
            let inserted = inserted
                .ok_or_else(|| Error::External("Iggy module completion was not recorded".into()))?;
            if inserted.try_get::<i64>("", "partition")? != partition
                || inserted.try_get::<i64>("", "first_offset")? != offset
                || inserted.try_get::<Vec<u8>>("", "payload_hash")? != hash
            {
                return Err(Error::External(
                    "Iggy module completion write changed the evidence".into(),
                ));
            }
        }
        txn.commit().await?;
        Ok(())
    }
}

fn statement(sql: &str, values: impl IntoIterator<Item = Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}
