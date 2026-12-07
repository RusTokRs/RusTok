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
    migrations::{EventEvidenceMigration, JournalCheckpointMigration, JournalDrainMigration},
    module_consumer::IggyModuleConsumer,
    postgres_journal::{PostgresEventJournal, PostgresJournalTransport},
};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use std::{
    error::Error,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    process::Command,
    sync::{Notify, watch},
};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test]
async fn journal_writer_rejects_sqlite() -> TestResult<()> {
    let db = Database::connect("sqlite::memory:").await?;
    EventEvidenceMigration.up(&SchemaManager::new(&db)).await?;
    JournalCheckpointMigration
        .up(&SchemaManager::new(&db))
        .await?;
    JournalDrainMigration.up(&SchemaManager::new(&db)).await?;
    assert!(
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT 1 FROM sqlite_master
             WHERE name IN ('iggy_event_publications', 'iggy_journal_checkpoint', 'iggy_journal_admission')",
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
#[ignore = "requires a fresh PostgreSQL database with logical WAL"]
async fn initialized_journal_refuses_writes_before_first_broker_admission() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let manager = SchemaManager::new(&db);
    EventEvidenceMigration.up(&manager).await?;
    JournalCheckpointMigration.up(&manager).await?;
    JournalDrainMigration.up(&manager).await?;

    // Existing writer roles retain their publication grants. The trigger can
    // lock the admission row without granting them authority to change it.
    let restricted = db.begin().await?;
    let role = format!("journal_writer_{}", Uuid::new_v4().simple());
    restricted
        .execute_unprepared(&format!(
            "CREATE ROLE {role} NOLOGIN;
         GRANT USAGE ON SCHEMA public TO {role};
         GRANT INSERT ON iggy_event_publications TO {role};
         SET LOCAL ROLE {role};
         INSERT INTO iggy_event_publications VALUES ('{}', decode(repeat('01', 32), 'hex'));",
            Uuid::new_v4()
        ))
        .await?;
    restricted.rollback().await?;

    const SLOT: &str = "unbound_journal";
    db.execute_unprepared("CREATE PUBLICATION unbound_journal")
        .await?;
    db.execute_unprepared(
        "SELECT pg_catalog.pg_create_logical_replication_slot('unbound_journal', 'pgoutput')",
    )
    .await?;
    let writer = PostgresEventJournal::new(SLOT)?;
    assert!(
        writer
            .verify_initialized_checkpoint(&db, SLOT)
            .await
            .is_err()
    );
    let journal = Arc::new(PostgresJournalTransport::new(db.clone(), writer.clone())?);
    journal.initialize_checkpoint(SLOT).await?;
    assert!(journal.begin_drain(SLOT).await.is_err());
    writer.verify_initialized_checkpoint(&db, SLOT).await?;
    assert!(
        writer
            .verify_initialized_checkpoint(&db, "missing_publication")
            .await
            .is_err()
    );
    let before = position(&db, SLOT).await?;
    let nonce = Uuid::new_v4();
    db.execute_unprepared("CREATE TABLE journal_owner_fixture (id uuid PRIMARY KEY)")
        .await?;
    let txn = db.begin().await?;
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO journal_owner_fixture VALUES ($1)",
        [nonce.into()],
    ))
    .await?;
    let result = TransactionalEventBus::new(journal)
        .write_event(&txn, product_updated(nonce))
        .await;
    assert!(matches!(result, Err(rustok_core::Error::External(message))
        if message.contains("admitted broker route")));
    txn.rollback().await?;
    let evidence = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT NOT EXISTS (SELECT 1 FROM journal_owner_fixture)
            AND NOT EXISTS (SELECT 1 FROM iggy_event_publications)
            AND EXISTS (SELECT 1 FROM iggy_journal_checkpoint WHERE broker_route IS NULL)
            AS prevented",
        ))
        .await?
        .ok_or("expected journal admission evidence")?;
    assert!(evidence.try_get::<bool>("", "prevented")?);
    assert_eq!(position(&db, SLOT).await?, before);
    assert_outbox_absent(&db).await?;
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
    use std::io::ErrorKind;

    let tcp_port = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_TCP_PORT")?.parse()?;
    let address = ("127.0.0.1", tcp_port);
    // Prove this endpoint is free. Otherwise a connector could authenticate
    // against an unrelated process while its own child is still starting.
    drop(std::net::TcpListener::bind(address)?);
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
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match tokio::net::TcpStream::connect(address).await {
                Err(error) if error.kind() == ErrorKind::ConnectionRefused => return Ok(()),
                // The kernel can reset a connection queued while the listener closes.
                Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
                Err(error) => return Err(error),
                Ok(_) => {}
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| "bundled connector left its broker listening")??;
    Ok(())
}

async fn check_journal_delivery(mut config: IggyConfig) -> TestResult<()> {
    let database_url = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?;
    let db = Database::connect(&database_url).await?;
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
        JournalCheckpointMigration.up(&SchemaManager::new(&db)).await?;
        JournalDrainMigration.up(&SchemaManager::new(&db)).await?;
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
        let transport = Arc::new(PostgresJournalTransport::new(db.clone(), journal.clone())?);
        let uninitialized = transport
            .open_publisher(replication.clone(), broker.clone())
            .await;
        assert!(matches!(uninitialized, Err(rustok_core::Error::Validation(message))
            if message.contains("outside its initialized checkpoint")));
        let journal_command = |command: &str| {
            let mut process = Command::new(env!("CARGO_BIN_EXE_rustok-iggy-journal"));
            process
                .env("RUSTOK_IGGY_JOURNAL_DATABASE_URL", &database_url)
                .args([command, &slot, &publication]);
            process
        };
        let mut initialize = journal_command("initialize-checkpoint");
        let initialized = initialize.output().await?;
        assert!(
            initialized.status.success(),
            "{}",
            String::from_utf8_lossy(&initialized.stderr)
        );
        let repeated = initialize.output().await?;
        assert!(!repeated.status.success());
        assert!(String::from_utf8_lossy(&repeated.stderr).contains("fresh journal"));
        assert_eq!(position(&db, &slot).await?, initial);
        let rollback = db.begin().await?;
        let refused = JournalCheckpointMigration
            .down(&SchemaManager::new(&rollback))
            .await
            .expect_err("migration must preserve the active journal checkpoint");
        assert!(refused.to_string().contains("Retain the Iggy journal checkpoint"));
        rollback.rollback().await?;
        let mut wrong_database = replication.clone();
        wrong_database.database = "template1".into();
        let mismatch = transport
            .open_publisher(wrong_database, broker.clone())
            .await;
        assert!(matches!(mismatch, Err(rustok_core::Error::Validation(message))
            if message.contains("different database")));
        assert_eq!(position(&db, &slot).await?, initial);

        db.execute_unprepared(&format!("ALTER PUBLICATION {publication} ADD TABLE {orders}"))
            .await?;
        let table_publication = transport
            .open_publisher(replication.clone(), broker.clone())
            .await;
        assert!(matches!(table_publication, Err(rustok_core::Error::Validation(message))
            if message.contains("empty publication")));
        db.execute_unprepared(&format!("ALTER PUBLICATION {publication} DROP TABLE {orders}"))
            .await?;

        let publisher = transport
            .open_publisher(replication.clone(), broker.clone())
            .await?;
        let duplicate_reader = transport
            .open_publisher(replication.clone(), broker.clone())
            .await;
        assert!(matches!(duplicate_reader, Err(rustok_core::Error::External(message))
            if message.contains("already has a reader")));
        let consumer = broker
            .open_persistent_contract_consumer_group("journal-fixture", "domain")
            .await?;

        let tenant = Uuid::new_v4();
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
        let next = product_updated(tenant);
        transport.publish(next.clone()).await?;

        let publisher = tokio::time::timeout(
            Duration::from_secs(12),
            publisher.forward_batch(NonZeroUsize::new(2).unwrap(), Duration::from_secs(3)),
        )
        .await??;
        let first_checkpoint = checkpoint_position(&db).await?;
        assert!(first_checkpoint > initial);
        for expected in [root.id, typed.id(), next.id] {
            let message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
                .await??
                .ok_or("expected event from PostgreSQL journal")?;
            assert_eq!(message.envelope.id(), expected);
            assert_eq!(message.envelope.tenant_id(), tenant);
            if expected == root.id || expected == next.id {
                assert!(matches!(
                    message.envelope.payload()?,
                    ContractEventPayload::Root(DomainEvent::ProductUpdated { .. })
                ));
            } else {
                assert_eq!(message.envelope.payload()?, typed.payload()?);
            }
            consumer.acknowledge(&message).await?;
        }
        wait_for_position(&db, &slot, first_checkpoint).await?;
        db.execute_unprepared(&format!("INSERT INTO {orders} VALUES ('{}')", Uuid::new_v4()))
            .await?;
        let publisher = tokio::time::timeout(Duration::from_secs(18), publisher.forward_transaction())
            .await??;
        let idle_checkpoint = checkpoint_position(&db).await?;
        assert!(idle_checkpoint > first_checkpoint);
        wait_for_position(&db, &slot, idle_checkpoint).await?;
        assert_outbox_absent(&db).await?;
        publisher.shutdown().await?;
        assert_slot_idle(&db, &slot).await?;
        let mut replacement_config = broker.config().clone();
        replacement_config.mode = IggyMode::External;
        replacement_config.topology.stream_name = format!("other-journal-{fixture}");
        let replacement = Arc::new(IggyTransport::new(replacement_config).await?);
        let wrong_route = transport.open_publisher(replication.clone(), replacement.clone()).await;
        replacement.shutdown().await?;
        assert!(matches!(wrong_route, Err(rustok_core::Error::Validation(message))
            if message.contains("broker route differs from the saved journal checkpoint")));
        assert_eq!(position(&db, &slot).await?, idle_checkpoint);
        check_module_consumer(&db, &broker, root.clone()).await?;
        check_module_consumer_shutdown(&db, &broker).await?;
        let duplicate = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected replay fixture message")?;
        assert_eq!(duplicate.envelope.id(), root.id);
        consumer.acknowledge(&duplicate).await?;

        let last = product_updated(tenant);
        // The previously admitted route still accepts owner writes while the
        // publisher's slot is idle. Restart must deliver the parked event.
        transport.publish(last.clone()).await?;
        let publisher = transport.open_publisher(replication.clone(), broker.clone()).await?;
        let publisher = tokio::time::timeout(
            Duration::from_secs(5),
            publisher.forward_batch(NonZeroUsize::new(2).unwrap(), Duration::from_millis(40)),
        )
        .await??;
        let last_message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected the transaction flushed by the batch deadline")?;
        assert_eq!(last_message.envelope.id(), last.id);
        consumer.acknowledge(&last_message).await?;
        let before_shutdown = checkpoint_position(&db).await?;
        assert!(before_shutdown > idle_checkpoint);
        wait_for_position(&db, &slot, before_shutdown).await?;

        // One accepted transaction leaves the next batch below its size limit.
        // Host shutdown must checkpoint it immediately and release the slot.
        let accepted = product_updated(tenant);
        transport.publish(accepted.clone()).await?;
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(publisher.run(NonZeroUsize::new(8).unwrap(), Duration::from_secs(60), stopped));
        let message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected publication before graceful shutdown")?;
        assert_eq!(message.envelope.id(), accepted.id);
        stop.send_replace(true);
        tokio::time::timeout(Duration::from_secs(5), task).await???;
        assert_slot_idle(&db, &slot).await?;
        consumer.acknowledge(&message).await?;
        let admitted = checkpoint_position(&db).await?;
        assert!(admitted > before_shutdown);
        let confirmed_after_shutdown = position(&db, &slot).await?;
        assert!(confirmed_after_shutdown <= admitted);
        let mut publisher = transport.open_publisher(replication.clone(), broker.clone()).await?;
        if confirmed_after_shutdown < admitted {
            // The replication client may close before its periodic feedback.
            // Reopen from the slot and handle that permitted replay explicitly.
            publisher = tokio::time::timeout(Duration::from_secs(5), publisher.forward_transaction()).await??;
            let replay = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
                .await??
                .ok_or("expected replay after stopping before WAL feedback")?;
            assert_eq!(replay.envelope.id(), accepted.id);
            consumer.acknowledge(&replay).await?;
        }
        wait_for_position(&db, &slot, admitted).await?;

        // Closing admission must fence writers that have selected Iggy and
        // already reserved an event in an open owner transaction.
        let before_drain = product_updated(tenant);
        let in_flight = db.begin().await?;
        journal.append_root(&in_flight, before_drain.clone()).await?;
        let busy = transport.begin_drain(&publication).await.expect_err("in-flight reservation");
        assert!(busy.to_string().contains("could not obtain lock"), "{busy}");
        assert!(transport.drain_status(&publication).await?.is_none());
        in_flight.commit().await?;

        let first_drain = transport.begin_drain(&publication).await?;
        assert_eq!(transport.begin_drain(&publication).await?, first_drain);
        let repeated = journal_command("begin-drain").output().await?;
        assert!(repeated.status.success(), "{}", String::from_utf8_lossy(&repeated.stderr));
        assert!(String::from_utf8_lossy(&repeated.stdout).contains(&first_drain.to_string()));
        let rejected = transport.publish(product_updated(tenant)).await.expect_err("closed journal");
        assert!(rejected.to_string().contains("write admission is closed"));
        let rollback = db.begin().await?;
        assert!(JournalDrainMigration.down(&SchemaManager::new(&rollback)).await.is_err());
        rollback.rollback().await?;
        let canceled = journal_command("cancel-drain").arg(first_drain.to_string()).output().await?;
        assert!(canceled.status.success(), "{}", String::from_utf8_lossy(&canceled.stderr));
        assert!(transport.drain_status(&publication).await?.is_none());

        let drain = transport.begin_drain(&publication).await?;
        assert!(drain > first_drain);
        assert!(transport.cancel_drain(&publication, first_drain).await.is_err());
        let pending = transport.drain_status(&publication).await?.ok_or("pending drain")?;
        assert_eq!(pending.through, drain);
        assert!(!pending.wal_confirmed());
        let unconfirmed = transport.verify_drained_group(&publication, drain, &broker, "journal-fixture", "domain").await.expect_err("WAL still pending");
        assert!(unconfirmed.to_string().contains("WAL is still pending"));
        publisher.shutdown().await?;
        assert_slot_idle(&db, &slot).await?;
        let publisher = transport.open_publisher(replication.clone(), broker.clone()).await?;
        assert_eq!(transport.begin_drain(&publication).await?, drain);
        let publisher = tokio::time::timeout(
            Duration::from_secs(6),
            publisher.forward_batch(NonZeroUsize::new(3).unwrap(), Duration::from_secs(3)),
        ).await??;
        let admitted = checkpoint_position(&db).await?;
        wait_for_position(&db, &slot, admitted).await?;
        let drained = transport.drain_status(&publication).await?.ok_or("confirmed drain")?;
        assert_eq!(drained.through, drain);
        assert!(drained.wal_confirmed());
        let status = journal_command("drain-status").output().await?;
        assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
        assert!(String::from_utf8_lossy(&status.stdout).contains("WAL drain confirmed true"));
        consumer.shutdown().await?;
        let unacknowledged = transport.verify_drained_group(&publication, drain, &broker, "journal-fixture", "domain").await.expect_err("broker acknowledgement still pending");
        assert!(unacknowledged.to_string().contains("outside the initialized delivery boundary"), "{unacknowledged}");
        let consumer = broker.open_persistent_contract_consumer_group("journal-fixture", "domain").await?;
        let message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??.ok_or("expected the event committed before the drain")?;
        assert_eq!(message.envelope.id(), before_drain.id);
        consumer.acknowledge(&message).await?;
        consumer.shutdown().await?;
        let boundary = transport.verify_drained_group(&publication, drain, &broker, "journal-fixture", "domain").await?;
        assert_eq!(boundary.offsets().get(&message.partition), Some(&message.offset()));

        broker.open_persistent_contract_consumer_group("drain-domain-pending", "domain")
            .await?.shutdown().await?;
        let pending_group = transport.verify_topic_drain(&publication, drain, &broker, "domain", &["journal-fixture"])
            .await.expect_err("an additional registered group is still pending");
        assert!(pending_group.to_string().contains("outside the initialized delivery boundary"), "{pending_group}");
        for group in ["drain-system-required", "drain-system-other"] {
            broker.open_persistent_contract_consumer_group(group, "system").await?.shutdown().await?;
        }
        let boundaries = transport.verify_topic_drain(&publication, drain, &broker, "system", &["drain-system-required"]).await?;
        assert_eq!(boundaries.iter().map(|boundary| boundary.group_name()).collect::<Vec<_>>(),
            ["drain-system-other", "drain-system-required"]);
        let missing_group = transport.verify_topic_drain(&publication, drain, &broker, "system", &["drain-system-missing"])
            .await.expect_err("deployment group is missing");
        assert!(missing_group.to_string().contains("lacks a required consumer group"));

        transport.cancel_drain(&publication, drain).await?;
        let consumer = broker.open_persistent_contract_consumer_group("journal-fixture", "domain").await?;

        let partial = product_updated(tenant);
        let batch = db.begin().await?;
        journal.append_root(&batch, partial.clone()).await?;
        batch.execute_unprepared(
            "SELECT pg_catalog.pg_logical_emit_message(true, 'rustok.events', 'invalid fixture frame')",
        ).await?;
        batch.commit().await?;
        let (_stop, stopped) = watch::channel(false);
        assert!(
            tokio::time::timeout(
                Duration::from_secs(8),
                publisher.run(NonZeroUsize::new(1).unwrap(), Duration::from_millis(40), stopped),
            )
            .await?
            .is_err(),
        );
        assert_slot_idle(&db, &slot).await?;
        let first = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected first event in partial transaction")?;
        assert_eq!(first.envelope.id(), partial.id);
        assert_eq!(position(&db, &slot).await?, admitted);
        assert_eq!(checkpoint_position(&db).await?, admitted);
        consumer.acknowledge(&first).await?;
        consumer.shutdown().await?;

        // The next incarnation starts beyond the unconfirmed transaction, even
        // though it has exactly the same slot name and publication.
        db.execute_unprepared(&format!(
            "SELECT pg_catalog.pg_drop_replication_slot('{slot}');
             SELECT pg_catalog.pg_create_logical_replication_slot('{slot}', 'pgoutput')"
        ))
        .await?;
        assert!(position(&db, &slot).await? > admitted);
        let replaced_slot = transport.open_publisher(replication, broker.clone()).await;
        assert!(matches!(replaced_slot, Err(rustok_core::Error::Validation(message))
            if message.contains("outside its initialized checkpoint")));
        assert!(transport.initialize_checkpoint(&publication).await.is_err());
        assert!(matches!(transport.publish(product_updated(tenant)).await,
            Err(rustok_core::Error::External(message)) if message.contains("checkpoint for WAL slot")));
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

async fn assert_slot_idle(db: &DatabaseConnection, slot: &str) -> TestResult<()> {
    let active = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT active FROM pg_catalog.pg_replication_slots WHERE slot_name::text = $1",
            [slot.into()],
        ))
        .await?
        .ok_or("expected replication slot")?;
    assert!(!active.try_get::<bool>("", "active")?);
    Ok(())
}

async fn wait_for_position(db: &DatabaseConnection, slot: &str, expected: Lsn) -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if position(db, slot).await? == expected {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?
}

async fn checkpoint_position(db: &DatabaseConnection) -> TestResult<Lsn> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT admitted_lsn::text AS position FROM iggy_journal_checkpoint",
        ))
        .await?
        .ok_or("journal checkpoint is missing")?;
    Ok(row.try_get::<String>("", "position")?.parse()?)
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
    for _ in 0..3 {
        assert!(tokio::time::timeout(Duration::from_secs(5), consumer.process_next()).await??);
    }
    assert_eq!(effects.completed.load(Ordering::SeqCst), 3);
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
    assert_eq!(effects.completed.load(Ordering::SeqCst), 3);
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
