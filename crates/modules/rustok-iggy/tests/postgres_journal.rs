#![cfg(feature = "iggy")]

use pgwire_replication::{config::ReplicationConfig, lsn::Lsn};
use rustok_core::events::{
    DomainEvent, EventBus, EventDispatcher, EventHandler, EventTransport, HandlerResult,
    TransactionalEventBus, TransactionalEventWriter,
};
use rustok_events::{
    ContractEventEnvelope, ContractEventPayload, EventEnvelope, InventorySourceEvent,
};
use rustok_iggy::{
    ExternalConfig, IggyConfig, IggyMode, IggyTransport, TopologyConfig,
    migrations::EventEvidenceMigration,
    module_consumer::IggyModuleConsumer,
    postgres_journal::{PostgresEventJournal, PostgresJournalTransport},
};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use std::{
    error::Error,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test]
async fn journal_writer_rejects_sqlite() -> TestResult<()> {
    let db = Database::connect("sqlite::memory:").await?;
    EventEvidenceMigration.up(&SchemaManager::new(&db)).await?;
    assert!(
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT 1 FROM sqlite_master WHERE name = 'iggy_event_publications'",
        ))
        .await?
        .is_none()
    );
    let txn = db.begin().await?;
    let result = PostgresEventJournal::new("fixture")?
        .append_root(&txn, product_updated(Uuid::new_v4()))
        .await;
    assert!(matches!(result, Err(rustok_core::Error::Validation(_))));
    txn.rollback().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL with logical WAL and an isolated Iggy broker"]
async fn committed_journal_messages_reach_iggy_without_outbox() -> TestResult<()> {
    check_journal_delivery(IggyConfig {
        mode: IggyMode::External,
        external: ExternalConfig {
            addresses: vec![std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BROKER")?],
            ..Default::default()
        },
        ..Default::default()
    })
    .await
}

#[cfg(not(target_os = "windows"))]
#[tokio::test]
#[ignore = "requires isolated PostgreSQL with logical WAL and the bundled Iggy executable"]
async fn committed_journal_messages_reach_bundled_iggy_without_outbox() -> TestResult<()> {
    use rustok_iggy::BundledConfig;

    let tcp_port = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_TCP_PORT")?.parse()?;
    check_journal_delivery(IggyConfig {
        mode: IggyMode::Bundled,
        bundled: BundledConfig {
            executable: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_EXECUTABLE")?,
            data_dir: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_DATA_DIR")?,
            tcp_port,
            http_port: 0,
            environment: [
                ("IGGY_QUIC_ENABLED".into(), "false".into()),
                ("IGGY_WEBSOCKET_ENABLED".into(), "false".into()),
            ]
            .into(),
            ..Default::default()
        },
        external: ExternalConfig {
            addresses: vec![format!("127.0.0.1:{tcp_port}")],
            password: format!("JournalFixture-{}", Uuid::new_v4().simple()),
            ..Default::default()
        },
        ..Default::default()
    })
    .await?;
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", tcp_port)).is_err(),
        "bundled connector must stop its broker"
    );
    Ok(())
}

async fn check_journal_delivery(mut config: IggyConfig) -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let fixture = Uuid::new_v4().simple();
    let slot = format!("journal_{fixture}");
    let publication = format!("journal_{fixture}");
    let orders = format!("journal_order_{fixture}");
    let database_name: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.current_database() AS database",
        ))
        .await?
        .ok_or("expected fixture database name")?
        .try_get("", "database")?;
    let mut replication = ReplicationConfig::new(
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_HOST")?,
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_USER")?,
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PASSWORD").unwrap_or_default(),
        database_name,
        &slot,
        publication.as_str(),
    );
    replication.port = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PORT")
        .unwrap_or_else(|_| "5432".to_owned())
        .parse()?;
    replication.status_interval = Duration::from_millis(100);
    let journal = PostgresEventJournal::new(&slot)?;
    config.topology = TopologyConfig {
        stream_name: format!("journal-{fixture}"),
        domain_partitions: 1,
        ..Default::default()
    };
    let mode = config.mode.clone();
    let broker = Arc::new(IggyTransport::new(config).await?);
    assert_eq!(broker.config().mode, mode);
    let result = async {
        EventEvidenceMigration.up(&SchemaManager::new(&db)).await?;
        let missing_slot = db.begin().await?;
        let no_retention = journal
            .append_root(&missing_slot, product_updated(Uuid::new_v4()))
            .await;
        assert!(matches!(no_retention, Err(rustok_core::Error::External(_))));
        missing_slot.rollback().await?;
        db.execute_unprepared(&format!("CREATE TABLE {orders} (id uuid PRIMARY KEY)"))
            .await?;
        db.execute_unprepared(&format!("CREATE PUBLICATION {publication}"))
            .await?;
        db.execute_unprepared(&format!(
            "SELECT pg_catalog.pg_create_logical_replication_slot('{slot}', 'pgoutput')"
        ))
        .await?;
        assert_outbox_absent(&db).await?;
        let initial = position(&db, &slot).await?;
        let publisher = journal
            .open_publisher(replication.clone(), broker.clone())
            .await?;
        let consumer = broker
            .open_persistent_contract_consumer_group("journal-fixture", "domain")
            .await?;

        let tenant = Uuid::new_v4();
        let transport = Arc::new(PostgresJournalTransport::new(db.clone(), journal.clone())?);
        let events = TransactionalEventBus::new(transport.clone());
        let rolled_back = db.begin().await?;
        events
            .write_event(&rolled_back, product_updated(tenant))
            .await?;
        rolled_back.rollback().await?;

        let root = product_updated(tenant);
        let typed = ContractEventEnvelope::new(
            tenant,
            None,
            InventorySourceEvent::Changed {
                baseline_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
                source_version: 1,
            },
        )?;
        let committed = db.begin().await?;
        committed
            .execute_unprepared(&format!("INSERT INTO {orders} VALUES ('{}')", root.id))
            .await?;
        events.write_event(&committed, root.clone()).await?;
        let first_write = events
            .publish_contract_once_in_tx(&committed, typed.clone())
            .await;
        assert_eq!(first_write, Ok(typed.id()));
        let replay = events
            .publish_contract_once_in_tx(&committed, typed.clone())
            .await;
        assert_eq!(replay, Ok(typed.id()));
        committed.commit().await?;
        transport.publish(root.clone()).await?;
        let mut conflicting_root = root.clone();
        conflicting_root.event = DomainEvent::ProductUpdated { product_id: Uuid::new_v4() };
        let conflict = transport.publish(conflicting_root).await;
        assert!(matches!(conflict, Err(rustok_core::Error::Validation(message))
            if message.contains("conflicts with an existing identity")));

        let publisher =
            tokio::time::timeout(Duration::from_secs(12), publisher.forward_transaction())
                .await??;
        for expected in [root.id, typed.id()] {
            let message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
                .await??
                .ok_or("expected event from PostgreSQL journal")?;
            assert_eq!(message.envelope.id(), expected);
            assert_eq!(message.envelope.tenant_id(), tenant);
            if expected == root.id {
                assert!(matches!(
                    message.envelope.payload()?,
                    ContractEventPayload::Root(DomainEvent::ProductUpdated { .. })
                ));
            } else {
                assert_eq!(message.envelope.payload()?, typed.payload()?);
            }
            consumer.acknowledge(&message).await?;
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if position(&db, &slot).await? > initial {
                    return Ok::<(), Box<dyn Error + Send + Sync>>(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
        assert_outbox_absent(&db).await?;
        publisher.shutdown().await?;
        check_module_consumer(&db, &broker, root.clone()).await?;
        let duplicate = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected replay fixture message")?;
        assert_eq!(duplicate.envelope.id(), root.id);
        consumer.acknowledge(&duplicate).await?;

        let before_failed_batch = position(&db, &slot).await?;
        let publisher = journal.open_publisher(replication, broker.clone()).await?;
        let partial = product_updated(tenant);
        let batch = db.begin().await?;
        journal.append_root(&batch, partial.clone()).await?;
        batch.execute_unprepared(
            "SELECT pg_catalog.pg_logical_emit_message(true, 'rustok.events', 'invalid fixture frame')",
        ).await?;
        batch.commit().await?;
        assert!(
            tokio::time::timeout(Duration::from_secs(8), publisher.forward_transaction())
                .await?
                .is_err()
        );
        let first = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected first event in partial transaction")?;
        assert_eq!(first.envelope.id(), partial.id);
        assert_eq!(position(&db, &slot).await?, before_failed_batch);
        consumer.acknowledge(&first).await?;
        consumer.shutdown().await?;
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    }
    .await;
    let cleanup = db
        .execute_unprepared(&format!(
            "SELECT pg_catalog.pg_drop_replication_slot(slot_name)
             FROM pg_catalog.pg_replication_slots WHERE slot_name = '{slot}';
             DROP PUBLICATION IF EXISTS {publication}; DROP TABLE IF EXISTS {orders}"
        ))
        .await;
    let shutdown = broker.shutdown().await;
    result?;
    cleanup?;
    shutdown?;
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
    assert!(matches!(
        first_attempt,
        Err(rustok_core::Error::External(_))
    ));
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
    for _ in 0..2 {
        assert!(tokio::time::timeout(Duration::from_secs(5), consumer.process_next()).await??);
    }
    assert_eq!(effects.completed.load(Ordering::SeqCst), 2);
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
    assert_eq!(effects.completed.load(Ordering::SeqCst), 2);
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
    assert_outbox_absent(db).await?;
    Ok(())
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
            return Err(rustok_core::Error::External(
                "test handler unavailable".into(),
            ));
        }
        self.completed.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn product_updated(tenant: Uuid) -> EventEnvelope {
    EventEnvelope::new(
        tenant,
        None,
        DomainEvent::ProductUpdated {
            product_id: Uuid::new_v4(),
        },
    )
}

async fn position(db: &DatabaseConnection, slot: &str) -> TestResult<Lsn> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT confirmed_flush_lsn::text AS position
             FROM pg_catalog.pg_replication_slots WHERE slot_name::text = $1",
            [slot.into()],
        ))
        .await?
        .ok_or("expected journal slot")?;
    let position: String = row.try_get("", "position")?;
    Ok(position.parse()?)
}

async fn assert_outbox_absent(db: &DatabaseConnection) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.to_regclass('sys_events') IS NULL AS absent",
        ))
        .await?
        .ok_or("expected Outbox presence check")?;
    assert!(row.try_get::<bool>("", "absent")?);
    Ok(())
}
