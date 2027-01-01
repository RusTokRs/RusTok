use std::sync::Arc;

use rustok_core::events::{AcknowledgedModuleDelivery, EventBus, EventTransport};
use rustok_core::{Error, Result};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait, Value};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use rustok_iggy::postgres_journal::PostgresJournalTransport;
use rustok_iggy::producer::event_topic;
use rustok_iggy::{ConsumedContractEvent, IggyTransport, PersistentContractConsumerGroup};

/// Completes module delivery from the standalone Iggy profile. The broker
/// supplies the source event. PostgreSQL stores only completion evidence.
pub struct IggyModuleConsumer {
    group: PersistentContractConsumerGroup,
    db: DatabaseConnection,
    route: String,
    generation: i64,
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
        if !broker.has_persisted_consumer_offsets() {
            return Err(Error::Validation(
                "Iggy module delivery requires persisted consumer offsets".into(),
            ));
        }
        // Verify the migration before joining a group with delivery authority.
        db.execute_unprepared("SELECT 1 FROM iggy_module_completions LIMIT 0")
            .await?;
        let route = broker.admitted_route_fingerprint().to_owned();
        let generation =
            PostgresJournalTransport::verify_consumer_group_route(&db, broker, group_name, topic)
                .await?;
        // Refuse missing publication-scope migration before joining.
        db.execute_unprepared(
            "SELECT publication_hash, journal_generation, journal_route, journal_topic FROM iggy_event_publications LIMIT 0",
        ).await?;
        let group = broker
            .open_persistent_contract_consumer_group(group_name, topic)
            .await?;
        let checked =
            PostgresJournalTransport::verify_consumer_group_route(&db, broker, group_name, topic)
                .await
                .and_then(|actual| {
                    if actual == generation {
                        Ok(())
                    } else {
                        Err(Error::Validation(
                            "Iggy host consumer generation changed while joining".into(),
                        ))
                    }
                });
        if let Err(error) = checked {
            if let Err(cleanup) = group.shutdown().await {
                return Err(Error::External(format!(
                    "{error}; failed to close refused Iggy host cursor: {cleanup}"
                )));
            }
            return Err(error);
        }
        Ok(Self {
            group,
            db,
            route,
            generation,
            group_name: group_name.to_owned(),
            topic: topic.to_owned(),
            effects: decorate(local),
        })
    }

    /// Any failure leaves the cursor unacknowledged. Close and reopen the
    /// consumer after a failure so the exact outstanding message can be read.
    #[cfg(test)]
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

    #[cfg(test)]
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
        // Completion must be durable before ACK. Reacquire the maintenance
        // fence in a new transaction so retirement cannot slip into the
        // gap between completion commit and the actual broker side effect.
        let txn = self.db.begin().await?;
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await?;
        PostgresJournalTransport::fence_consumer_operation_on(&txn, &self.route, self.generation)
            .await?;
        self.group.acknowledge(event).await?;
        txn.commit().await?;
        Ok(())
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
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await?;
        PostgresJournalTransport::verify_consumer_publication_on(
            &txn,
            &self.route,
            self.generation,
            &event.envelope,
        )
        .await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::events::{DomainEvent, EventDispatcher, EventHandler, HandlerResult};
    use rustok_events::{ContractEventEnvelope, ContractEventPayload, EventEnvelope};
    use rustok_iggy::migrations::{
        EventEvidenceMigration, JournalCheckpointMigration, JournalDrainMigration,
        JournalFirstSubscriptionInventoryMigration, JournalPublicationGenerationMigration,
        JournalRetirementMigration, JournalSubscriptionAdmissionKindMigration,
    };
    use rustok_iggy::postgres_journal::publication_hash;
    use rustok_iggy::{ExternalConfig, IggyConfig, IggyMode, TopologyConfig};
    use sea_orm::{Database, TransactionTrait};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::sync::Notify;
    use uuid::Uuid;

    type TestResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL database and an isolated Iggy broker"]
    async fn module_consumer_delivery_and_graceful_shutdown() -> TestResult<()> {
        let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
        let broker = Arc::new(
            IggyTransport::new(IggyConfig {
                mode: IggyMode::External,
                external: ExternalConfig {
                    addresses: vec![std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BROKER")?],
                    ..Default::default()
                },
                topology: TopologyConfig {
                    stream_name: format!("module-consumer-{}", Uuid::new_v4().simple()),
                    domain_partitions: 1,
                    ..Default::default()
                },
                ..Default::default()
            })
            .await?,
        );
        let result = async {
            let manager = SchemaManager::new(&db);
            EventEvidenceMigration.up(&manager).await?;
            JournalCheckpointMigration.up(&manager).await?;
            JournalDrainMigration.up(&manager).await?;
            JournalRetirementMigration.up(&manager).await?;
            JournalPublicationGenerationMigration.up(&manager).await?;
            JournalFirstSubscriptionInventoryMigration.up(&manager).await?;
            JournalSubscriptionAdmissionKindMigration.up(&manager).await?;
            db.execute_raw(statement(
                "INSERT INTO iggy_journal_checkpoint
                    (slot_name, system_id, database_oid, publication_oid, broker_route, initial_lsn, admitted_lsn)
                 VALUES ('fixture', 'fixture', 1, 1, $1, '0/10', '0/10')",
                [broker.admitted_route_fingerprint().into()],
            )).await?;
            let root = EventEnvelope::new(
                Uuid::new_v4(),
                None,
                DomainEvent::ProductUpdated {
                    product_id: Uuid::new_v4(),
                },
            );
            // This fixture tests the consumer without a WAL replication
            // session. Seed the same immutable identity the writer records.
            let envelope = ContractEventEnvelope::from_root_envelope(root.clone())?;
            db.execute_raw(statement(
                "INSERT INTO iggy_event_publications
                    (event_id, publication_hash, journal_generation, journal_route, journal_topic)
                 VALUES ($1, $2, 1, $3, 'domain')",
                [envelope.id().into(), publication_hash(&envelope)?.into(), broker.admitted_route_fingerprint().into()],
            )).await?;
            broker.publish(root.clone()).await?;
            check_module_consumer(&db, &broker, root).await?;
            check_module_consumer_shutdown(&db, &broker).await?;
            check_retired_contract_cursor(&db, &broker).await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        }
        .await;
        let shutdown = broker.shutdown().await;
        result?;
        shutdown?;
        Ok(())
    }

    /// Live host-only lifecycle. Every publication, completion, WAL boundary,
    /// broker offset and transition is produced by its real owner API.
    /// No specialized owner groups are installed in this deployment.
    #[cfg(feature = "profile-control")]
    #[tokio::test]
    #[ignore = "requires a fresh isolated PostgreSQL database with logical WAL and Iggy"]
    async fn live_host_journal_rebind_release_retire_to_outbox() -> TestResult<()> {
        use crate::{EventDeliveryProfile, OfflineContractDrainObserver};
        use rustok_core::events::{EventTransport, ReliabilityLevel};
        use rustok_iggy::postgres_journal::{
            JOURNAL_MODULE_GROUP, PostgresEventJournal, ReplicationConfig,
        };
        use std::collections::{BTreeMap, BTreeSet};

        let url = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?;
        let db = Database::connect(&url).await?;
        let database: String = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_database() AS name",
            ))
            .await?
            .ok_or("database unavailable")?
            .try_get("", "name")?;
        // The workflow provisions this dedicated database. Refuse shared
        // databases instead of installing fixtures into a real deployment.
        assert_eq!(database, "journal_lifecycle");
        let manager = SchemaManager::new(&db);
        rustok_outbox_storage::SysEventsMigration
            .up(&manager)
            .await?;
        for migration in rustok_iggy_connector::migrations::migrations() {
            migration.up(&manager).await?;
        }
        for migration in rustok_iggy::migrations::journal_migrations() {
            migration.up(&manager).await?;
        }
        // The profile table is host-owned; this minimal fixture has exactly
        // the canonical profile entity columns and no other host modules.
        db.execute_unprepared(
            "CREATE TABLE event_delivery_settings (
                 id integer PRIMARY KEY, profile varchar(32) NOT NULL, updated_by uuid,
                 created_at timestamptz NOT NULL DEFAULT now(),
                 updated_at timestamptz NOT NULL DEFAULT now()
             );
             INSERT INTO event_delivery_settings (id, profile) VALUES (1, 'iggy')",
        )
        .await?;
        let slot = format!("lifecycle_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE PUBLICATION {slot}"))
            .await?;
        db.execute_unprepared(&format!(
            "SELECT pg_catalog.pg_create_logical_replication_slot('{slot}', 'pgoutput')"
        ))
        .await?;
        let mut replication = ReplicationConfig::new(
            std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_HOST")?,
            std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_USER")?,
            std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PASSWORD")?,
            database,
            &slot,
            slot.as_str(),
        );
        replication.port = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PORT")?.parse()?;
        replication.status_interval = Duration::from_millis(100);
        let transport =
            PostgresJournalTransport::new(db.clone(), PostgresEventJournal::new(&slot)?)?;
        transport.initialize_checkpoint(&slot).await?;

        let broker_address = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BROKER")?;
        let config = |suffix: &str| IggyConfig {
            mode: IggyMode::External,
            external: ExternalConfig {
                addresses: vec![broker_address.clone()],
                ..Default::default()
            },
            topology: TopologyConfig {
                stream_name: format!("{slot}-{suffix}"),
                domain_partitions: 1,
                ..Default::default()
            },
            ..Default::default()
        };
        let old_config = config("old");
        let new_config = config("new");
        let old = Arc::new(IggyTransport::new(old_config.clone()).await?);
        let new = Arc::new(IggyTransport::new(new_config.clone()).await?);
        let old_route = old.admitted_route_fingerprint().to_owned();
        let new_route = new.admitted_route_fingerprint().to_owned();
        assert_ne!(old_route, new_route);
        let groups = BTreeMap::new();
        let topics: BTreeSet<_> = rustok_events::event_schemas()
            .map(|schema| event_topic(schema.event_type))
            .collect();
        for broker in [&old, &new] {
            for topic in &topics {
                broker
                    .open_persistent_contract_consumer_group(JOURNAL_MODULE_GROUP, topic)
                    .await?
                    .shutdown()
                    .await?;
            }
        }

        let preparation =
            rustok_iggy::IggyDrainObserver::connect(old_config.clone(), &old_route).await?;
        let prepared = transport
            .prepare_initial_subscription_inventory(&slot, &preparation, &groups, Uuid::new_v4())
            .await;
        let closed = preparation.shutdown().await;
        prepared?;
        closed?;

        let effects = Arc::new(RecordingEffects {
            unavailable: AtomicBool::new(false),
            completed: AtomicUsize::new(0),
        });
        let listeners = EventBus::new();
        let mut dispatcher = EventDispatcher::new(listeners.clone());
        dispatcher.register_boxed(effects.clone());
        let dispatcher = dispatcher.start_with_contract_delivery()?;
        let make_event = || {
            EventEnvelope::new(
                Uuid::new_v4(),
                None,
                DomainEvent::ProductUpdated {
                    product_id: Uuid::new_v4(),
                },
            )
        };
        let first = make_event();
        let second = make_event();
        let observation = Uuid::new_v4();
        let actor = Uuid::new_v4();

        let result: TestResult<()> = async {
            let old_observer = OfflineContractDrainObserver::connect(&db, old_config, &old_route, std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction)).await?;
            let new_observer = OfflineContractDrainObserver::connect(&db, new_config, &new_route, std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction)).await?;

            // Run one generation, then stop the reader at its exact durable
            // WAL feedback boundary before invoking any offline operator.
            for (index, (broker, event)) in [(&old, &first), (&new, &second)].into_iter().enumerate() {
                let publisher = transport.open_publisher(replication.clone(), Arc::clone(broker)).await?;
                let mut consumer = IggyModuleConsumer::open(
                    db.clone(), broker, JOURNAL_MODULE_GROUP, "domain", listeners.clone(), |target| target,
                ).await?;
                transport.publish(event.clone()).await?;
                let publisher = tokio::time::timeout(Duration::from_secs(15), publisher.forward_transaction()).await??;
                assert!(tokio::time::timeout(Duration::from_secs(5), consumer.process_next()).await??);
                assert_eq!(effects.completed.load(Ordering::SeqCst), index + 1);
                consumer.shutdown().await?;
                transport.begin_drain(&slot).await?;
                let publisher = tokio::time::timeout(Duration::from_secs(15), publisher.forward_transaction()).await??;
                tokio::time::timeout(Duration::from_secs(10), async {
                    loop {
                        let row = db.query_one_raw(statement(
                            "SELECT c.admitted_lsn = s.confirmed_flush_lsn AND a.drain_lsn <= s.confirmed_flush_lsn AS settled
                             FROM iggy_journal_checkpoint c CROSS JOIN iggy_journal_admission a
                             JOIN pg_catalog.pg_replication_slots s ON s.slot_name::text = $1
                             WHERE c.singleton AND a.singleton",
                            [slot.clone().into()],
                        )).await?.ok_or("missing drain checkpoint")?;
                        if row.try_get::<bool>("", "settled")? { return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(()); }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }).await??;
                publisher.shutdown().await?;

                if index == 0 {
                    println!("generation 1 delivered and drained");
                    let committed = old_observer.commit_closed_journal_rebind(
                        &db, &new_observer, &groups, &groups, &[], observation, actor,
                    ).await?;
                    assert_eq!(committed["closed_rebind_committed"], true);
                    assert_eq!(committed["successor_activation_admitted"], false);
                    assert!(transport.publish(make_event()).await.is_err());
                    assert!(PostgresJournalTransport::consumer_generation(&db, &new_route).await.is_err());
                    assert!(transport.open_publisher(replication.clone(), new.clone()).await.is_err());
                    let released = old_observer.release_closed_journal_successor(
                        &db, &new_observer, &groups, &groups, &[], observation, actor,
                    ).await?;
                    assert_eq!(released["successor_activation_admitted"], true);
                    assert_eq!(PostgresJournalTransport::consumer_generation(&db, &new_route).await?, 2);
                    assert!(PostgresJournalTransport::consumer_generation(&db, &old_route).await.is_err());
                    println!("generation 2 released");
                }
            }
            println!("generation 2 delivered and drained");
            let settled = new_observer.verify_successor_global_settlement(&db, &groups, &[]).await?;
            assert_eq!(settled["neutral_receipt_settlement_verified"], true);
            assert_eq!(settled["retirement_authorized"], false);
            let retired = new_observer.retire_successor_to_outbox(
                &db, &groups, &[], &old_route, observation, actor, rustok_outbox_ports::RelayAdmissionBinding::new(rustok_outbox_ports::RelayConfig::default(), Some(std::sync::Arc::new(rustok_outbox::OutboxRelayAdmission))),
            ).await?;
            assert_eq!(retired["outbox_profile_committed"], true);
            assert_eq!(crate::desired_profile(&db, EventDeliveryProfile::Iggy).await.map_err(|error| error.to_string())?, EventDeliveryProfile::Outbox);
            assert!(PostgresEventJournal::is_retired(&db).await?);
            old_observer.shutdown().await?;
            new_observer.shutdown().await?;

            let fresh = make_event();
            assert!(transport.publish(fresh.clone()).await.is_err());
            assert!(transport.open_publisher(replication.clone(), new.clone()).await.is_err());
            assert!(PostgresJournalTransport::consumer_generation(&db, &new_route).await.is_err());
            let outbox = crate::database_transport(&db).await?;
            assert_eq!(outbox.reliability_level(), ReliabilityLevel::Outbox);
            assert!(outbox.publish(first.clone()).await.is_err());
            assert!(outbox.publish(second.clone()).await.is_err());
            outbox.publish(fresh.clone()).await?;
            let local = Arc::new(rustok_core::events::AcknowledgedModuleDelivery::new(listeners.clone())?);
            let policy = rustok_outbox_ports::RelayConfig::default();
            let relay = rustok_outbox_ports::OutboxRuntimeFactory::local_relay(
                &rustok_outbox::NativeOutboxRuntimeFactory, &db, local, &policy,
            )?.into_selected(&policy)?;
            let projection = relay.process_pending_once(
                crate::runtime_preparation::relay_admission_context(),
                rustok_outbox_ports::OutboxRelayRunOnceRequest { max_batch_hint: None },
            ).await?;
            assert_eq!(projection.claimed_count, 1);
            assert_eq!(effects.completed.load(Ordering::SeqCst), 3);
            println!("outbox resumed and delivered new event");

            // Drop and resolve the publisher again between compaction batches.
            assert_eq!(crate::compact_retired_journal_completions(&db, observation, 1).await?, 1);
            drop(outbox);
            assert_eq!(crate::compact_retired_journal_completions(&db, observation, 1).await?, 1);
            assert_eq!(crate::compact_retired_journal_completions(&db, observation, 1).await?, 0);
            let restarted = crate::database_transport(&db).await?;
            assert_eq!(restarted.reliability_level(), ReliabilityLevel::Outbox);
            assert!(restarted.publish(first.clone()).await.is_err());
            let row = db.query_one_raw(Statement::from_string(DbBackend::Postgres,
                "SELECT (SELECT count(*) FROM iggy_host_completion_evidence) = 2
                    AND NOT EXISTS (SELECT 1 FROM iggy_module_completions)
                    AND (SELECT count(*) FROM iggy_event_publications) = 2 AS exact"
            )).await?.ok_or("missing compaction evidence")?;
            assert!(row.try_get::<bool>("", "exact")?);
            println!("compaction and restart verified");
            Ok(())
        }.await;

        dispatcher.request_stop();
        let dispatcher_result = dispatcher.into_join_handle().await;
        let old_closed = old.shutdown().await;
        let new_closed = new.shutdown().await;
        result?;
        dispatcher_result?;
        old_closed?;
        new_closed?;
        db.execute_unprepared(&format!(
            "SELECT pg_catalog.pg_drop_replication_slot('{slot}'); DROP PUBLICATION {slot}"
        ))
        .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires PostgreSQL schema creation privileges"]
    async fn journal_consumer_rejects_unknown_conflicting_and_wrong_generation_publications()
    -> TestResult<()> {
        let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
        let tx = db.begin().await?;
        let schema = format!("journal_consumer_scope_{}", Uuid::new_v4().simple());
        tx.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
        ))
        .await?;
        tx.execute_unprepared("SET LOCAL synchronous_commit = on")
            .await?;
        let manager = SchemaManager::new(&tx);
        EventEvidenceMigration.up(&manager).await?;
        JournalCheckpointMigration.up(&manager).await?;
        JournalDrainMigration.up(&manager).await?;
        JournalRetirementMigration.up(&manager).await?;
        JournalPublicationGenerationMigration.up(&manager).await?;
        JournalFirstSubscriptionInventoryMigration
            .up(&manager)
            .await?;
        JournalSubscriptionAdmissionKindMigration
            .up(&manager)
            .await?;
        let route = "a".repeat(64);
        tx.execute_raw(statement(
            "INSERT INTO iggy_journal_checkpoint
                (slot_name, system_id, database_oid, publication_oid, broker_route, initial_lsn, admitted_lsn)
             VALUES ('fixture', 'fixture', 1, 1, $1, '0/10', '0/10')",
            [route.clone().into()],
        )).await?;
        let root = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::ProductUpdated {
                product_id: Uuid::new_v4(),
            },
        );
        let envelope = ContractEventEnvelope::from_root_envelope(root.clone())?;
        assert!(
            PostgresJournalTransport::verify_consumer_publication_on(&tx, &route, 1, &envelope)
                .await
                .is_err()
        );
        tx.execute_raw(statement(
            "INSERT INTO iggy_event_publications
                (event_id, publication_hash, journal_generation, journal_route, journal_topic)
             VALUES ($1, $2, 1, $3, 'domain')",
            [
                envelope.id().into(),
                publication_hash(&envelope)?.into(),
                route.clone().into(),
            ],
        ))
        .await?;
        PostgresJournalTransport::verify_consumer_publication_on(&tx, &route, 1, &envelope).await?;
        assert!(
            PostgresJournalTransport::verify_consumer_publication_on(&tx, &route, 2, &envelope)
                .await
                .is_err()
        );
        assert!(
            PostgresJournalTransport::verify_consumer_publication_on(
                &tx,
                &"b".repeat(64),
                1,
                &envelope
            )
            .await
            .is_err()
        );
        let mut conflicting = root;
        conflicting.event = DomainEvent::ProductUpdated {
            product_id: Uuid::new_v4(),
        };
        let conflicting = ContractEventEnvelope::from_root_envelope(conflicting)?;
        assert!(
            PostgresJournalTransport::verify_consumer_publication_on(&tx, &route, 1, &conflicting)
                .await
                .is_err()
        );
        tx.rollback().await?;
        Ok(())
    }

    async fn check_module_consumer(
        db: &DatabaseConnection,
        broker: &IggyTransport,
        root: EventEnvelope,
    ) -> TestResult<()> {
        const GROUP: &str = "journal-module-effects";
        const TOPIC: &str = "domain";
        let effects = Arc::new(RecordingEffects {
            unavailable: AtomicBool::new(true),
            completed: AtomicUsize::new(0),
        });
        let listeners = EventBus::new();
        let mut dispatcher = EventDispatcher::new(listeners.clone());
        dispatcher.register_boxed(effects.clone());
        let dispatcher = dispatcher.start_with_contract_delivery()?;
        let mut consumer = IggyModuleConsumer::open(
            db.clone(),
            broker,
            GROUP,
            TOPIC,
            listeners.clone(),
            |target| target,
        )
        .await?;
        let first_attempt =
            tokio::time::timeout(Duration::from_secs(5), consumer.process_next()).await?;
        assert!(matches!(first_attempt, Err(Error::External(_))));
        assert!(
            broker
                .committed_group_offsets(GROUP, TOPIC)
                .await?
                .is_empty()
        );
        consumer.shutdown().await?;

        effects.unavailable.store(false, Ordering::SeqCst);
        let mut consumer = IggyModuleConsumer::open(
            db.clone(),
            broker,
            GROUP,
            TOPIC,
            listeners.clone(),
            |target| target,
        )
        .await?;
        assert!(tokio::time::timeout(Duration::from_secs(5), consumer.process_next()).await??);
        assert_eq!(effects.completed.load(Ordering::SeqCst), 1);
        consumer.shutdown().await?;

        // A separate publication at a later position with the same identity and
        // wire frame must be acknowledged without repeating the module effects.
        broker.publish(root).await?;
        let mut reopened = IggyModuleConsumer::open(
            db.clone(),
            broker,
            GROUP,
            TOPIC,
            listeners.clone(),
            |target| target,
        )
        .await?;
        assert!(tokio::time::timeout(Duration::from_secs(5), reopened.process_next()).await??);
        assert_eq!(effects.completed.load(Ordering::SeqCst), 1);
        reopened.shutdown().await?;
        dispatcher.request_stop();
        dispatcher.into_join_handle().await?;
        let rollback = db.begin().await?;
        let refused = EventEvidenceMigration
            .down(&SchemaManager::new(&rollback))
            .await
            .expect_err("migration must preserve populated evidence");
        assert!(refused.to_string().contains("Retain Iggy event evidence"));
        rollback.rollback().await?;
        Ok(())
    }

    async fn check_module_consumer_shutdown(
        db: &DatabaseConnection,
        broker: &IggyTransport,
    ) -> TestResult<()> {
        const GROUP: &str = "journal-graceful-shutdown";
        const TOPIC: &str = "domain";
        let effects = Arc::new(BlockingEffects::default());
        let listeners = EventBus::new();
        let mut dispatcher = EventDispatcher::new(listeners.clone());
        dispatcher.register_boxed(effects.clone());
        let dispatcher = dispatcher.start_with_contract_delivery()?;
        let open = || {
            IggyModuleConsumer::open(
                db.clone(),
                broker,
                GROUP,
                TOPIC,
                listeners.clone(),
                |target| target,
            )
        };

        // A stopped worker must leave the already available first event untouched.
        let (_stopping, stopped) = watch::channel(true);
        tokio::time::timeout(Duration::from_secs(5), open().await?.run(stopped)).await??;
        assert_eq!(effects.started.load(Ordering::SeqCst), 0);
        assert!(
            broker
                .committed_group_offsets(GROUP, TOPIC)
                .await?
                .is_empty()
        );

        // It must also let an admitted effect finish, while leaving later messages
        // for the next reader of the same broker cursor.
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(open().await?.run(stopped));
        tokio::time::timeout(Duration::from_secs(5), effects.entered.notified()).await?;
        stop.send_replace(true);
        effects.release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), task).await???;
        assert_eq!(effects.started.load(Ordering::SeqCst), 1);
        assert_eq!(
            broker.committed_group_offsets(GROUP, TOPIC).await?,
            [(1, 0)].into()
        );
        dispatcher.request_stop();
        dispatcher.into_join_handle().await?;
        Ok(())
    }

    async fn check_retired_contract_cursor(
        db: &DatabaseConnection,
        broker: &Arc<IggyTransport>,
    ) -> TestResult<()> {
        use crate::{ContractDelivery, IggyConsumerRuntime};

        const GROUP: &str = "journal-stale-contract-cursor";
        const TOPIC: &str = "domain";
        let runtime = IggyConsumerRuntime::new_journal(Arc::clone(broker), db.clone());
        let (_stop, stopped) = watch::channel(false);
        let cursor = runtime
            .open_contract_consumer(GROUP, TOPIC, &stopped)
            .await
            .map_err(|_| "could not admit fixture contract cursor")?
            .ok_or("fixture contract cursor did not open")?;
        let result: TestResult<()> = async {
            let delivery = tokio::time::timeout(Duration::from_secs(5), cursor.receive_delivery()).await??
                .ok_or("fixture contract event missing")?;
            let ContractDelivery::Event(event) = delivery else {
                return Err("expected decoded fixture event".into());
            };
            assert!(broker.committed_group_offsets(GROUP, TOPIC).await?.is_empty());
            // Deliberately model a stale cursor after a committed retirement.
            // This storage fixture bypasses the production global broker drain
            // proof: a real retirement would require this consumer to stop.
            let retire = db.begin().await?;
            retire.execute_unprepared(
                "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN EXCLUSIVE MODE NOWAIT;
                 UPDATE iggy_journal_admission SET drain_lsn = '0/10' WHERE singleton"
            ).await?;
            retire.execute_raw(statement(
                "INSERT INTO iggy_journal_retirement (drain_lsn, route, actor, consumer_boundaries)
                 VALUES ('0/10', $1, $2, '[]'::jsonb)",
                [broker.admitted_route_fingerprint().into(), Uuid::new_v4().into()],
            )).await?;
            retire.commit().await?;

            assert!(cursor.receive_delivery().await.is_err());
            assert!(cursor.acknowledge(&event).await.is_err());
            let poison = event.semantic_poison("fixture.invalid", 1)?;
            assert!(cursor.publish_poison(&poison).await.is_err());
            assert!(broker.committed_group_offsets(GROUP, TOPIC).await?.is_empty());
            Ok(())
        }.await;
        let close = cursor.shutdown().await;
        result?;
        close?;
        Ok(())
    }

    #[derive(Default)]
    struct BlockingEffects {
        started: AtomicUsize,
        entered: Notify,
        release: Notify,
    }

    #[async_trait::async_trait]
    impl EventHandler for BlockingEffects {
        fn name(&self) -> &'static str {
            "journal-graceful-shutdown"
        }

        fn handles(&self, event: &DomainEvent) -> bool {
            matches!(event, DomainEvent::ProductUpdated { .. })
        }

        async fn handle(&self, _event: &EventEnvelope) -> HandlerResult {
            self.started.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            self.release.notified().await;
            Ok(())
        }
    }

    struct RecordingEffects {
        unavailable: AtomicBool,
        completed: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl EventHandler for RecordingEffects {
        fn name(&self) -> &'static str {
            "journal-test-handler"
        }

        fn handles(&self, event: &DomainEvent) -> bool {
            matches!(event, DomainEvent::ProductUpdated { .. })
        }

        async fn handle(&self, _event: &EventEnvelope) -> HandlerResult {
            self.record()
        }

        fn handles_contract(&self, event: &ContractEventPayload) -> bool {
            matches!(event, ContractEventPayload::InventorySource(_))
        }

        async fn handle_contract(&self, _envelope: &ContractEventEnvelope) -> HandlerResult {
            self.record()
        }
    }

    impl RecordingEffects {
        fn record(&self) -> HandlerResult {
            if self.unavailable.load(Ordering::SeqCst) {
                return Err(Error::External("test handler unavailable".into()));
            }
            self.completed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }
}
