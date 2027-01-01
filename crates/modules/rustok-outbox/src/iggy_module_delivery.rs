use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use rustok_core::events::{AcknowledgedModuleDelivery, EventBus, EventTransport};
use rustok_core::{Error, Result};
use rustok_events::ContractEventEnvelope;
use rustok_iggy::producer::event_topic;
use rustok_iggy::{
    EventSerializer, IggyTransport, JsonSerializer, MessagePackSerializer,
    PersistentContractConsumerGroup, PersistentContractDelivery, SerializationFormat,
};
use rustok_outbox_storage::consumers::ConsumerPositionScope;
use rustok_telemetry::metrics::{OutboxIggyStage, measure_outbox_iggy_stage, record_event_error};
use sea_orm::{DatabaseConnection, EntityTrait};
use tokio::sync::watch;

use crate::relay::RelayEnvelope;
use crate::{IggyBrokerDelivery, OutboxConsumer, OutboxRelay, SysEvent, SysEvents};

const POSITION_BATCH_SIZE: u64 = 128;

/// Independently consumes a registered event set from one persistent Iggy
/// group and invokes the host's acknowledged module listeners.
pub struct IggyModuleDelivery {
    group: PersistentContractConsumerGroup,
    broker: Arc<IggyTransport>,
    group_name: String,
    topic: String,
    delivery: Arc<dyn EventTransport>,
    receipts: DeliveryReceipts,
    format: SerializationFormat,
}

impl IggyModuleDelivery {
    /// Register both obligations before admitting publication to this route.
    /// `group_name` is stable for one deployment and is shared across its topics.
    pub async fn open(
        db: DatabaseConnection,
        target: &IggyBrokerDelivery,
        topic: &str,
        group_name: &str,
        event_types: &[String],
        listeners: EventBus,
    ) -> Result<Self> {
        Self::open_with_delivery(
            db,
            target,
            topic,
            group_name,
            event_types,
            listeners,
            |delivery| delivery,
        )
        .await
    }

    /// Makes host effects part of the acknowledged delivery result. Decorate the
    /// supplied local target to complete those effects before returning success.
    pub async fn open_with_delivery(
        db: DatabaseConnection,
        target: &IggyBrokerDelivery,
        topic: &str,
        group_name: &str,
        event_types: &[String],
        listeners: EventBus,
        decorate: impl FnOnce(Arc<dyn EventTransport>) -> Arc<dyn EventTransport>,
    ) -> Result<Self> {
        let local = Arc::new(AcknowledgedModuleDelivery::new(listeners)?);
        for event_type in event_types {
            if rustok_events::event_schema(event_type).is_none() || event_topic(event_type) != topic
            {
                return Err(Error::Validation(format!(
                    "event type {event_type} is not registered for Iggy topic {topic}"
                )));
            }
        }
        let broker = target.shared_broker();
        broker.verify_admitted_route().await?;
        let receipts =
            DeliveryReceipts::register(db, group_name, target.delivery_route(), topic, event_types)
                .await?;
        let group = broker
            .open_persistent_contract_consumer_group(group_name, topic)
            .await?;
        let delivery = Self {
            group,
            format: broker.config().serialization.clone(),
            broker,
            group_name: group_name.to_owned(),
            topic: topic.to_owned(),
            delivery: decorate(local),
            receipts,
        };
        if let Err(error) = delivery.reconcile().await {
            if let Err(shutdown_error) = delivery.shutdown().await {
                tracing::error!(%shutdown_error, "failed to leave Iggy group after reconciliation error");
                return Err(Error::External(format!(
                    "{error}; cursor cleanup failed: {shutdown_error}"
                )));
            }
            return Err(error);
        }
        Ok(delivery)
    }

    /// Processes at most one message. Any failure leaves the caller responsible
    /// for stopping and reopening the cursor. `false` denotes an empty poll.
    pub async fn process_next(&mut self) -> Result<bool> {
        let delivery = self.group.receive_delivery().await?;
        self.process_delivery(delivery).await
    }

    /// Bounds the idle receive while letting a delivery already received
    /// finish its effects and cursor commit.
    pub async fn poll_next(&mut self, receive_timeout: Duration) -> Result<bool> {
        let Ok(delivery) =
            tokio::time::timeout(receive_timeout, self.group.receive_delivery()).await
        else {
            return Ok(false);
        };
        self.process_delivery(delivery?).await
    }

    /// Stop admission while idle, including a delivery arriving concurrently
    /// with shutdown. Once admitted, effects and cursor commit run to completion.
    /// A received but unadmitted message remains unacknowledged for redelivery.
    pub async fn poll_next_until_stop(
        &mut self,
        receive_timeout: Duration,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<bool> {
        let delivery =
            receive_until_stop(receive_timeout, stop, self.group.receive_delivery()).await?;
        self.process_delivery(delivery).await
    }

    async fn process_delivery(
        &mut self,
        delivery: Option<PersistentContractDelivery>,
    ) -> Result<bool> {
        let Some(delivery) = delivery else {
            return Ok(false);
        };
        let consumed = match delivery {
            PersistentContractDelivery::Event(event) => event,
            PersistentContractDelivery::DecodeFailure(error) => {
                return Err(Error::Validation(format!(
                    "module delivery requires recovery for undecodable Iggy event [{}]",
                    error.stable_error_code()
                )));
            }
        };
        let offset = consumed
            .offset()
            .filter(|offset| i64::try_from(*offset).is_ok())
            .ok_or_else(|| {
                Error::Validation("Iggy delivery has no durable broker offset".into())
            })?;
        if consumed.partition == 0 {
            return Err(Error::Validation(
                "Iggy delivery has no durable partition number".into(),
            ));
        }
        let Some(source) = SysEvents::find_by_id(consumed.envelope.id())
            .one(&self.receipts.db)
            .await?
        else {
            self.receipts
                .consumer
                .verify_completed_event(
                    &self.receipts.scope,
                    &consumed.envelope,
                    consumed.partition,
                    offset,
                )
                .await?;
            self.group.acknowledge(&consumed).await?;
            return Ok(true);
        };
        verify_source(&self.format, &source, &consumed.envelope)?;

        let event = consumed.envelope.clone();
        let effects = async {
            let event_type = event.event_type().to_owned();
            let result = measure_outbox_iggy_stage(
                OutboxIggyStage::LocalDelivery,
                self.delivery.publish_contract(event),
            )
            .await;
            if result.is_err() {
                record_event_error(&event_type, "local_delivery");
            }
            result
        };
        self.receipts
            .settle(
                &source,
                &consumed.envelope,
                (consumed.partition, offset),
                effects,
                self.group.acknowledge(&consumed),
            )
            .await?;
        Ok(true)
    }

    /// Resolves a bounded batch of durable completion receipts against broker
    /// checkpoints. Call periodically while serving to recover failed peers.
    pub async fn reconcile(&self) -> Result<u64> {
        if !self
            .receipts
            .consumer
            .has_pending_positions(&self.receipts.scope)
            .await?
        {
            return Ok(0);
        }
        let offsets = self
            .broker
            .committed_group_offsets(&self.group_name, &self.topic)
            .await?;
        self.receipts
            .consumer
            .reconcile_positions(&self.receipts.scope, &offsets, POSITION_BATCH_SIZE)
            .await
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.group.shutdown().await
    }
}

struct DeliveryReceipts {
    db: DatabaseConnection,
    consumer: OutboxConsumer,
    handler_key: String,
    cursor_key: String,
    scope: ConsumerPositionScope,
}

impl DeliveryReceipts {
    async fn register(
        db: DatabaseConnection,
        name: &str,
        route: &str,
        topic: &str,
        event_types: &[String],
    ) -> Result<Self> {
        if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
            return Err(Error::Validation(
                "invalid Iggy module consumer group name".into(),
            ));
        }
        let consumer = OutboxConsumer::new(db.clone());
        let handler_key = format!("{name}.handlers");
        let cursor_key = format!("{name}.cursor");
        let scope = ConsumerPositionScope::new(&handler_key, &cursor_key, route, topic)?;
        consumer
            .register_route_obligations(&[&handler_key, &cursor_key], event_types, route)
            .await?;
        Ok(Self {
            db,
            consumer,
            handler_key,
            cursor_key,
            scope,
        })
    }

    async fn settle(
        &self,
        source: &SysEvent,
        envelope: &ContractEventEnvelope,
        (partition, offset): (u32, u64),
        process: impl Future<Output = Result<()>>,
        commit_offset: impl Future<Output = Result<()>>,
    ) -> Result<()> {
        let cursor_pending = self
            .consumer
            .delivery_needs_ack(&self.cursor_key, source)
            .await?;
        if self
            .consumer
            .delivery_needs_ack(&self.handler_key, source)
            .await?
        {
            if !cursor_pending {
                return Err(Error::Validation(
                    "Iggy cursor was acknowledged before module completion".into(),
                ));
            }
            process.await?;
        }

        let prepared = self
            .consumer
            .prepare_position(&self.scope, source, partition, offset, envelope)
            .await?;
        commit_offset.await?;
        if prepared {
            self.consumer
                .settle_position(&self.scope, source, partition, offset)
                .await?;
        }
        Ok(())
    }
}

fn verify_source(
    format: &SerializationFormat,
    source: &SysEvent,
    received: &ContractEventEnvelope,
) -> Result<()> {
    let json = JsonSerializer;
    let message_pack = MessagePackSerializer;
    let serializer: &dyn EventSerializer = match format {
        SerializationFormat::Json => &json,
        SerializationFormat::MessagePack => &message_pack,
    };
    // Normalize the stored envelope through the admitted wire codec. In
    // MessagePack the envelope timestamp encodes only UTC microseconds.
    let expected = match OutboxRelay::decode_envelope(source)? {
        RelayEnvelope::Root(root) => {
            let normalized = serializer.deserialize(&serializer.serialize(&root)?)?;
            ContractEventEnvelope::from_root_envelope(normalized)
                .map_err(|error| Error::Validation(error.to_string()))?
        }
        RelayEnvelope::Contract(contract) => {
            serializer.deserialize_contract(&serializer.serialize_contract(&contract)?)?
        }
    };
    if serde_json::to_value(expected)? != serde_json::to_value(received)? {
        return Err(Error::Validation(
            "Iggy delivery does not match the canonical Outbox event".into(),
        ));
    }
    Ok(())
}

/// Race only the idle receive, never a business effect or cursor commit.
async fn receive_until_stop<T>(
    timeout: Duration,
    stop: &mut watch::Receiver<bool>,
    receive: impl Future<Output = Result<Option<T>>>,
) -> Result<Option<T>> {
    if *stop.borrow() || stop.has_changed().is_err() {
        return Ok(None);
    }
    let received = tokio::select! {
        biased;
        _ = stop.wait_for(|stopped| *stopped) => return Ok(None),
        received = tokio::time::timeout(timeout, receive) => received,
    };
    let delivery = match received {
        Ok(result) => result?,
        Err(_) => return Ok(None),
    };
    // A receive can become ready in the same poll that stop is requested.
    if *stop.borrow() || stop.has_changed().is_err() {
        return Ok(None);
    }
    Ok(delivery)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::Duration;

    use rustok_core::events::{EventTransport, ReliabilityLevel};
    use rustok_events::{DomainEvent, EventEnvelope};
    use sea_orm::{ConnectionTrait, Database, DatabaseBackend, Statement};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
    use uuid::Uuid;

    use super::*;
    use crate::{OutboxRetention, OutboxRetentionConfig, OutboxTransport, SysEventsMigration};

    #[tokio::test]
    async fn stop_before_receive_does_not_poll_the_broker() {
        let (_signal, mut stop) = watch::channel(true);
        let received: Option<()> = receive_until_stop(Duration::from_secs(1), &mut stop, async {
            panic!("stopped worker must not poll the broker")
        })
        .await
        .unwrap();
        assert_eq!(received, None);
    }

    #[tokio::test]
    async fn stop_during_receive_leaves_message_unadmitted() {
        let (signal, mut stop) = watch::channel(false);
        let received = receive_until_stop(Duration::from_secs(1), &mut stop, async {
            signal.send(true).unwrap();
            Ok(Some(42))
        })
        .await
        .unwrap();
        assert_eq!(received, None);
    }

    #[tokio::test]
    async fn active_receive_admits_message_and_preserves_errors() {
        let (_signal, mut stop) = watch::channel(false);
        let received =
            receive_until_stop(Duration::from_secs(1), &mut stop, async { Ok(Some(42)) })
                .await
                .unwrap();
        assert_eq!(received, Some(42));
        let result: Result<Option<()>> =
            receive_until_stop(Duration::from_secs(1), &mut stop, async {
                Err(Error::External("broker receive failed".into()))
            })
            .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("broker receive failed")
        );
    }

    #[tokio::test]
    async fn closed_stop_channel_does_not_admit_delivery() {
        let (signal, mut stop) = watch::channel(false);
        drop(signal);
        let received: Option<()> = receive_until_stop(Duration::from_secs(1), &mut stop, async {
            panic!("closed stop channel must not poll the broker")
        })
        .await
        .unwrap();
        assert_eq!(received, None);
    }

    const GROUP: &str = "module-delivery-test";
    const ROUTE: &str = "test-route";
    const TOPIC: &str = "domain";
    const POSITION: (u32, u64) = (1, 42);

    struct BlockingEffect {
        inner: Arc<dyn EventTransport>,
        entered: Arc<tokio::sync::Notify>,
        resume: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl EventTransport for BlockingEffect {
        async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
            self.entered.notify_one();
            self.resume.notified().await;
            self.inner.publish(envelope).await
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            self.inner.reliability_level()
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    async fn test_receipts(db: DatabaseConnection, source: &SysEvent) -> DeliveryReceipts {
        DeliveryReceipts::register(
            db,
            GROUP,
            ROUTE,
            TOPIC,
            std::slice::from_ref(&source.event_type),
        )
        .await
        .unwrap()
    }

    async fn source() -> (DatabaseConnection, EventEnvelope, SysEvent) {
        let (db, event, source) = source_on("sqlite::memory:").await;
        dispatch_locally(&db, ROUTE).await;
        (db, event, source)
    }

    async fn dispatch_locally(db: &DatabaseConnection, route: &str) {
        let transport = rustok_core::events::MemoryTransport::new();
        let _receiver = transport.event_bus().subscribe();
        let relay = OutboxRelay::new(db.clone(), Arc::new(transport)).with_delivery_route(route);
        assert_eq!(relay.process_pending_once(None).await.unwrap(), 1);
    }

    async fn source_on(database_url: &str) -> (DatabaseConnection, EventEnvelope, SysEvent) {
        let db = Database::connect(database_url).await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let mut event = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::UserLoggedIn {
                user_id: Uuid::new_v4(),
            },
        );
        event.timestamp = chrono::DateTime::from_timestamp(1_700_000_000, 987_654_321).unwrap();
        OutboxTransport::new(db.clone())
            .publish(event.clone())
            .await
            .unwrap();
        let source = SysEvents::find_by_id(event.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        (db, event, source)
    }

    #[tokio::test]
    async fn route_scoped_receipts_hold_only_the_new_route_after_migration() {
        let database_url = std::env::var("RUSTOK_OUTBOX_ROUTE_SCOPE_TEST_DATABASE_URL")
            .unwrap_or_else(|_| "sqlite::memory:".into());
        let (db, old, source) = source_on(&database_url).await;
        dispatch_locally(&db, "old-route").await;
        let transport = OutboxTransport::new(db.clone());
        let mut unbound = old.clone();
        unbound.id = Uuid::new_v4();
        transport.publish(unbound.clone()).await.unwrap();
        transport.acknowledge(unbound.id).await.unwrap();

        let migration = crate::migration::OutboxConsumerRoutesMigration;
        let manager = SchemaManager::new(&db);
        let consumer = OutboxConsumer::new(db.clone());
        let event_types = std::slice::from_ref(&source.event_type);
        let legacy_key = "legacy-global";
        consumer
            .register_required_event_types(legacy_key, event_types)
            .await
            .unwrap();
        migration.down(&manager).await.unwrap();
        migration.up(&manager).await.unwrap();

        let receipts = test_receipts(db.clone(), &source).await;
        assert!(migration.down(&manager).await.is_err());
        assert!(
            consumer
                .register_route_obligations(&[legacy_key], event_types, ROUTE)
                .await
                .is_err()
        );
        assert!(
            consumer
                .register_route_obligations(&[&receipts.handler_key], event_types, "other-route")
                .await
                .is_err()
        );

        let mut new = old.clone();
        new.id = Uuid::new_v4();
        transport.publish(new.clone()).await.unwrap();
        dispatch_locally(&db, ROUTE).await;
        let backend = db.get_database_backend();
        let raw_receipt = if backend == DatabaseBackend::Postgres {
            "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at)
             VALUES ($1, $2, $3, clock_timestamp())"
        } else {
            "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at)
             VALUES (?, ?, ?, strftime('%Y-%m-%d %H:%M:%f', 'now'))"
        };
        for old_id in [old.id, unbound.id] {
            assert!(
                consumer
                    .acknowledge_existing(&receipts.handler_key, old_id)
                    .await
                    .is_err()
            );
            let error = db
                .execute_raw(Statement::from_sql_and_values(
                    backend,
                    raw_receipt,
                    [
                        old_id.into(),
                        receipts.handler_key.clone().into(),
                        source.event_type.clone().into(),
                    ],
                ))
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("no active subscription"),
                "{error}"
            );
        }

        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        });
        tokio::time::sleep(Duration::from_millis(5)).await;
        assert_eq!(retention.prune_once().await.unwrap().pruned, 0);
        for id in [old.id, unbound.id, new.id] {
            consumer.acknowledge_existing(legacy_key, id).await.unwrap();
        }
        assert_eq!(retention.prune_once().await.unwrap().pruned, 2);
        assert!(
            SysEvents::find_by_id(new.id)
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            consumer
                .retire_if_drained(&receipts.handler_key)
                .await
                .is_err()
        );
        let raw_delete = if backend == DatabaseBackend::Postgres {
            "DELETE FROM sys_events WHERE id = $1"
        } else {
            "DELETE FROM sys_events WHERE id = ?"
        };
        assert!(
            db.execute_raw(Statement::from_sql_and_values(
                backend,
                raw_delete,
                [new.id.into()],
            ))
            .await
            .is_err()
        );

        consumer
            .acknowledge_existing(&receipts.handler_key, new.id)
            .await
            .unwrap();
        assert_eq!(retention.prune_once().await.unwrap().pruned, 0);
        consumer
            .acknowledge_existing(&receipts.cursor_key, new.id)
            .await
            .unwrap();
        consumer
            .retire_if_drained(&receipts.handler_key)
            .await
            .unwrap();
        assert_eq!(retention.prune_once().await.unwrap().pruned, 1);
        consumer
            .retire_if_drained(&receipts.cursor_key)
            .await
            .unwrap();
        migration.down(&manager).await.unwrap();
    }

    #[tokio::test]
    async fn verifies_message_pack_root_at_wire_timestamp_precision() {
        let (_, event, source) = source().await;
        let serializer = MessagePackSerializer;
        let wire_event = serializer
            .deserialize(&serializer.serialize(&event).unwrap())
            .unwrap();
        let mut mismatched = wire_event.clone();
        mismatched.event = DomainEvent::UserLoggedIn {
            user_id: Uuid::new_v4(),
        };
        let valid = ContractEventEnvelope::from_root_envelope(wire_event).unwrap();
        let invalid = ContractEventEnvelope::from_root_envelope(mismatched).unwrap();
        verify_source(&SerializationFormat::MessagePack, &source, &valid).unwrap();
        assert!(verify_source(&SerializationFormat::MessagePack, &source, &invalid).is_err());
    }

    #[tokio::test]
    async fn failed_offset_commit_preserves_completion_and_retention_across_restart() {
        let (db, event, source) = source().await;
        let envelope = ContractEventEnvelope::from_root_envelope(event).unwrap();
        let receipts = test_receipts(db.clone(), &source).await;
        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        });
        let handled = Cell::new(0);
        let outcome = receipts
            .settle(
                &source,
                &envelope,
                POSITION,
                async {
                    handled.set(handled.get() + 1);
                    Ok(())
                },
                async { Err(Error::External("broker commit unavailable".into())) },
            )
            .await;
        assert!(outcome.is_err());
        assert!(
            !receipts
                .consumer
                .delivery_needs_ack(&receipts.handler_key, &source)
                .await
                .unwrap()
        );
        assert!(
            receipts
                .consumer
                .delivery_needs_ack(&receipts.cursor_key, &source)
                .await
                .unwrap()
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
        assert_eq!(retention.prune_once().await.unwrap().pruned, 0);
        drop(receipts);

        let restarted = test_receipts(db, &source).await;
        restarted
            .settle(
                &source,
                &envelope,
                POSITION,
                async {
                    handled.set(handled.get() + 1);
                    Ok(())
                },
                async { Ok(()) },
            )
            .await
            .unwrap();
        assert_eq!(handled.get(), 1);
        assert!(
            !restarted
                .consumer
                .delivery_needs_ack(&restarted.cursor_key, &source)
                .await
                .unwrap()
        );
        assert_eq!(retention.prune_once().await.unwrap().pruned, 1);
    }

    #[tokio::test]
    async fn handler_failure_leaves_both_obligations_pending() {
        let (db, event, source) = source().await;
        let envelope = ContractEventEnvelope::from_root_envelope(event).unwrap();
        let receipts = test_receipts(db, &source).await;
        assert!(
            receipts
                .settle(
                    &source,
                    &envelope,
                    POSITION,
                    async { Err(Error::External("module unavailable".into())) },
                    async { panic!("the cursor must not commit on handler failure") },
                )
                .await
                .is_err()
        );
        assert!(
            receipts
                .consumer
                .delivery_needs_ack(&receipts.handler_key, &source)
                .await
                .unwrap()
        );
        assert!(
            receipts
                .consumer
                .delivery_needs_ack(&receipts.cursor_key, &source)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn restart_releases_a_committed_position_without_redispatch() {
        let (db, event, source) = source().await;
        let envelope = ContractEventEnvelope::from_root_envelope(event).unwrap();
        let receipts = test_receipts(db.clone(), &source).await;
        db.execute_unprepared("CREATE TRIGGER reject_position_release BEFORE DELETE ON outbox_consumer_positions BEGIN SELECT RAISE(ABORT, 'injected after broker commit'); END")
            .await.unwrap();
        let committed = Cell::new(false);
        assert!(
            receipts
                .settle(&source, &envelope, POSITION, async { Ok(()) }, async {
                    committed.set(true);
                    Ok(())
                })
                .await
                .is_err()
        );
        assert!(committed.get());
        drop(receipts);
        db.execute_unprepared("DROP TRIGGER reject_position_release")
            .await
            .unwrap();

        let restarted = test_receipts(db.clone(), &source).await;
        let consumer = &restarted.consumer;
        let manager = SchemaManager::new(&db);
        let migration = crate::migration::OutboxConsumerPositionsMigration;
        assert!(migration.down(&manager).await.is_err());
        assert!(
            consumer
                .has_pending_positions(&restarted.scope)
                .await
                .unwrap()
        );
        let wrong_route = ConsumerPositionScope::new(
            &restarted.handler_key,
            &restarted.cursor_key,
            "recreated-topic-route",
            TOPIC,
        )
        .unwrap();
        assert!(consumer.has_pending_positions(&wrong_route).await.is_err());
        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        });
        tokio::time::sleep(Duration::from_millis(5)).await;
        for offsets in [Default::default(), [(2, 90)].into(), [(1, 41)].into()] {
            assert_eq!(
                consumer
                    .reconcile_positions(&restarted.scope, &offsets, 1)
                    .await
                    .unwrap(),
                0
            );
            assert_eq!(retention.prune_once().await.unwrap().pruned, 0);
        }
        let offsets = [POSITION].into();
        assert_eq!(
            consumer
                .reconcile_positions(&restarted.scope, &offsets, 1)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            consumer
                .reconcile_positions(&restarted.scope, &offsets, 1)
                .await
                .unwrap(),
            0
        );
        assert_eq!(retention.prune_once().await.unwrap().pruned, 1);
        consumer
            .verify_completed_event(&restarted.scope, &envelope, POSITION.0, POSITION.1 + 1)
            .await
            .unwrap();
        assert!(
            consumer
                .verify_completed_event(&restarted.scope, &envelope, POSITION.0 + 1, POSITION.1 + 1)
                .await
                .is_err()
        );
        assert!(
            consumer
                .verify_completed_event(&restarted.scope, &envelope, POSITION.0, POSITION.1 - 1)
                .await
                .is_err()
        );
        migration.down(&manager).await.unwrap();
        migration.up(&manager).await.unwrap();
        assert!(
            !consumer
                .has_pending_positions(&restarted.scope)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    #[ignore = "requires a dedicated Iggy broker or bundled executable"]
    async fn startup_recovers_a_real_iggy_commit() {
        use rustok_core::events::{EventDispatcher, HandlerBuilder};
        use rustok_iggy::config::{ExternalConfig, IggyConfig, IggyMode, TopologyConfig};
        use std::sync::atomic::{AtomicUsize, Ordering};

        let address = std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_ADDRESS").unwrap();
        let mut config = IggyConfig {
            mode: IggyMode::External,
            external: ExternalConfig {
                addresses: vec![address.clone()],
                username: std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_USERNAME")
                    .unwrap_or_else(|_| "iggy".into()),
                password: std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_PASSWORD")
                    .unwrap_or_else(|_| "iggy".into()),
                ..ExternalConfig::default()
            },
            topology: TopologyConfig {
                stream_name: format!("outbox-recovery-{}", Uuid::new_v4().simple()),
                domain_partitions: 1,
                ..TopologyConfig::default()
            },
            ..IggyConfig::default()
        };
        if let Ok(executable) = std::env::var("RUSTOK_IGGY_RECOVERY_TEST_BUNDLED_EXECUTABLE") {
            config.mode = IggyMode::Bundled;
            config.bundled.executable = executable;
            config.bundled.data_dir =
                std::env::var("RUSTOK_IGGY_RECOVERY_TEST_BUNDLED_DATA_DIR").unwrap();
            config.bundled.tcp_port = address.parse::<std::net::SocketAddr>().unwrap().port();
            config.bundled.http_port = 0;
            config.bundled.environment.extend([
                ("IGGY_QUIC_ENABLED".into(), "false".into()),
                ("IGGY_WEBSOCKET_ENABLED".into(), "false".into()),
            ]);
        }
        let broker = Arc::new(
            tokio::time::timeout(Duration::from_secs(20), IggyTransport::new(config))
                .await
                .unwrap()
                .unwrap(),
        );
        let database_url = std::env::var("RUSTOK_OUTBOX_RECOVERY_TEST_DATABASE_URL")
            .unwrap_or_else(|_| "sqlite::memory:".into());
        let (db, event, source) = source_on(&database_url).await;
        let manager = SchemaManager::new(&db);
        let completions = crate::migration::OutboxConsumerCompletionsMigration;
        completions.down(&manager).await.unwrap();
        completions.up(&manager).await.unwrap();
        let postgres = db.get_database_backend() == DatabaseBackend::Postgres;
        db.execute_unprepared("UPDATE outbox_execution_policy SET max_in_flight = 1")
            .await
            .unwrap();
        let target = Arc::new(crate::IggyBrokerDelivery::new(
            broker.clone(),
            "independent-iggy-test",
        ));
        assert!(target.publish(event.clone()).await.is_err());
        let mut second = event.clone();
        second.id = Uuid::new_v4();
        let route = target.delivery_route().to_owned();
        let relay = OutboxRelay::new_broker_only(db.clone(), target.clone())
            .with_config(crate::RelayConfig {
                max_concurrency: 1,
                ..Default::default()
            })
            .with_delivery_route(route);
        let retention = OutboxRetention::new(db.clone()).with_config(OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        });
        let bus = EventBus::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut dispatcher = EventDispatcher::new(bus.clone());
        let count = calls.clone();
        dispatcher.register(HandlerBuilder::new(
            "login test",
            |event: &DomainEvent| matches!(event, DomainEvent::UserLoggedIn { .. }),
            move |_| {
                count.fetch_add(1, Ordering::Relaxed);
                async { Ok(()) }
            },
        ));
        let dispatcher = dispatcher.start_with_contract_delivery().unwrap();
        let wrong_topic = IggyModuleDelivery::open(
            db.clone(),
            target.as_ref(),
            "system",
            GROUP,
            std::slice::from_ref(&source.event_type),
            bus.clone(),
        )
        .await;
        assert!(
            matches!(wrong_topic, Err(Error::Validation(message)) if message.contains("Iggy topic system"))
        );
        let entered = Arc::new(tokio::sync::Notify::new());
        let resume = Arc::new(tokio::sync::Notify::new());
        let open = || {
            IggyModuleDelivery::open_with_delivery(
                db.clone(),
                target.as_ref(),
                TOPIC,
                GROUP,
                std::slice::from_ref(&source.event_type),
                bus.clone(),
                |inner| {
                    Arc::new(BlockingEffect {
                        inner,
                        entered: entered.clone(),
                        resume: resume.clone(),
                    })
                },
            )
        };
        let mut delivery = open().await.unwrap();
        assert!(
            broker
                .committed_group_offsets(GROUP, TOPIC)
                .await
                .unwrap()
                .is_empty()
        );
        db.execute_unprepared(if postgres {
            "CREATE FUNCTION reject_position_release() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'injected after broker commit'; END $$;
             CREATE TRIGGER reject_position_release BEFORE DELETE ON outbox_consumer_positions
             FOR EACH ROW EXECUTE FUNCTION reject_position_release()"
        } else {
            "CREATE TRIGGER reject_position_release BEFORE DELETE ON outbox_consumer_positions
             BEGIN SELECT RAISE(ABORT, 'injected after broker commit'); END"
        })
        .await
        .unwrap();
        let broker_and_retention = async {
            assert_eq!(relay.process_pending_once(None).await.unwrap(), 1);
            entered.notified().await;
            let dispatched = SysEvents::find_by_id(source.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(dispatched.status, crate::entity::SysEventStatus::Dispatched);
            OutboxTransport::new(db.clone())
                .publish(second.clone())
                .await
                .unwrap();
            assert_eq!(relay.process_pending_once(None).await.unwrap(), 1);
            let dispatched = SysEvents::find_by_id(second.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(dispatched.status, crate::entity::SysEventStatus::Dispatched);
            assert_eq!(calls.load(Ordering::Relaxed), 0);
            assert!(
                broker
                    .committed_group_offsets(GROUP, TOPIC)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(retention.prune_once().await.unwrap().pruned, 0);
            resume.notify_one();
        };
        let ((), result) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::join!(broker_and_retention, delivery.process_next())
        })
        .await
        .unwrap();
        let error = result.unwrap_err();
        assert!(
            error.to_string().contains("injected after broker commit"),
            "{error}"
        );
        let committed = broker.committed_group_offsets(GROUP, TOPIC).await.unwrap();
        assert_eq!(committed.get(&1), Some(&0));
        assert_eq!(retention.prune_once().await.unwrap().pruned, 0);
        delivery.shutdown().await.unwrap();
        drop(delivery);
        db.execute_unprepared(if postgres {
            "DROP TRIGGER reject_position_release ON outbox_consumer_positions;
             DROP FUNCTION reject_position_release()"
        } else {
            "DROP TRIGGER reject_position_release"
        })
        .await
        .unwrap();

        let mut restarted = open().await.unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(
            !restarted
                .receipts
                .consumer
                .delivery_needs_ack(&restarted.receipts.cursor_key, &source)
                .await
                .unwrap()
        );
        assert_eq!(restarted.reconcile().await.unwrap(), 0);
        assert_eq!(retention.prune_once().await.unwrap().pruned, 1);
        resume.notify_one();
        assert!(
            tokio::time::timeout(Duration::from_secs(15), restarted.process_next())
                .await
                .unwrap()
                .unwrap()
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            broker
                .committed_group_offsets(GROUP, TOPIC)
                .await
                .unwrap()
                .get(&1),
            Some(&1)
        );
        assert_eq!(retention.prune_once().await.unwrap().pruned, 1);
        broker.publish(event.clone()).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(15), restarted.process_next())
                .await
                .unwrap()
                .unwrap()
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            broker
                .committed_group_offsets(GROUP, TOPIC)
                .await
                .unwrap()
                .get(&1),
            Some(&2)
        );
        assert!(
            db.execute_unprepared(
                "UPDATE outbox_consumer_completed_events SET envelope_digest = envelope_digest",
            )
            .await
            .is_err()
        );
        assert!(
            db.execute_unprepared(
                "INSERT INTO outbox_consumer_completed_events
                 (cursor_key, outbox_event_id, route, topic, partition, broker_offset, envelope_digest)
                 SELECT 'unregistered-group.cursor', outbox_event_id, route, topic, partition,
                        broker_offset, envelope_digest
                 FROM outbox_consumer_completed_events LIMIT 1",
            )
            .await
            .is_err()
        );
        assert!(completions.down(&manager).await.is_err());
        let mut mismatched = event;
        mismatched.event = DomainEvent::UserLoggedIn {
            user_id: Uuid::new_v4(),
        };
        broker.publish(mismatched).await.unwrap();
        let error = tokio::time::timeout(Duration::from_secs(15), restarted.process_next())
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not match completed delivery evidence")
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            broker
                .committed_group_offsets(GROUP, TOPIC)
                .await
                .unwrap()
                .get(&1),
            Some(&2)
        );
        restarted.shutdown().await.unwrap();
        dispatcher.stop().await.unwrap();
        broker.shutdown().await.unwrap();
    }
}
