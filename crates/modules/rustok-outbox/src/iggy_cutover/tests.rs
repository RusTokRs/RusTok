use std::{any::Any, sync::Arc, time::Duration};

use rustok_core::events::{EventTransport, MemoryTransport, ReliabilityLevel};
use rustok_events::{ContractEventEnvelope, DomainEvent, EventEnvelope};
use rustok_iggy::{
    IggyConfig, IggyMode, IggyTransport,
    config::{ExternalConfig, TopologyConfig},
};
use rustok_outbox_storage::consumers::ConsumerPositionScope;
use sea_orm::Database;
use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};

use super::*;
use crate::{
    OutboxConsumer, OutboxRelay, OutboxTransport, RelayConfig, SysEventsMigration,
    entity::SysEventStatus,
};

async fn database(url: &str) -> DatabaseConnection {
    let db = Database::connect(url).await.unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    db
}

fn event() -> EventEnvelope {
    EventEnvelope::new(
        Uuid::new_v4(),
        None,
        DomainEvent::UserLoggedIn {
            user_id: Uuid::new_v4(),
        },
    )
}

struct FailingDelivery;

#[async_trait::async_trait]
impl EventTransport for FailingDelivery {
    async fn publish(&self, _: EventEnvelope) -> Result<()> {
        Err(Error::External("simulated delivery failure".into()))
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::InMemory
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[tokio::test]
async fn drain_allows_unbound_events_and_blocks_pinned_retry_and_dlq() {
    let db = database("sqlite::memory:").await;
    let event = event();
    OutboxTransport::new(db.clone())
        .publish(event.clone())
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    IggyCutover::verify_drained(&txn).await.unwrap();
    txn.commit().await.unwrap();

    let relay = OutboxRelay::new(db.clone(), Arc::new(FailingDelivery))
        .with_delivery_route("previous")
        .with_config(RelayConfig {
            max_attempts: 2,
            backoff_base: Duration::from_millis(1),
            backoff_max: Duration::from_millis(1),
            ..Default::default()
        });
    assert_eq!(relay.process_pending_once(None).await.unwrap(), 1);
    let txn = db.begin().await.unwrap();
    let error = IggyCutover::verify_drained(&txn)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains(&event.id.to_string()) && error.contains("pending status"));
    txn.rollback().await.unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert_eq!(relay.process_pending_once(None).await.unwrap(), 1);
    let row = crate::SysEvents::find_by_id(event.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.status, SysEventStatus::Failed);
    let txn = db.begin().await.unwrap();
    let error = IggyCutover::verify_drained(&txn)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains(&event.id.to_string()) && error.contains("failed status"));
    txn.rollback().await.unwrap();
    let standalone = rustok_outbox_storage::drain::verify_standalone_drain(&db)
        .await
        .unwrap_err()
        .to_string();
    assert!(standalone.contains(&event.id.to_string()) && standalone.contains("failed status"));
    assert!(record::Entity::find().one(&db).await.unwrap().is_none());
}

#[tokio::test]
async fn standalone_drain_checks_pending_events_and_consumer_settlement() -> Result<()> {
    let db = database("sqlite::memory:").await;
    check_standalone_drain(db).await
}

#[tokio::test]
#[ignore = "requires an empty PostgreSQL database at RUSTOK_OUTBOX_CUTOVER_TEST_DATABASE_URL"]
async fn standalone_drain_checks_pending_events_and_consumer_settlement_postgres() -> Result<()> {
    let url = std::env::var("RUSTOK_OUTBOX_CUTOVER_TEST_DATABASE_URL").unwrap();
    let db = database(&url).await;
    let writer = db.begin().await?;
    writer
        .execute_unprepared("LOCK TABLE sys_events IN ROW EXCLUSIVE MODE")
        .await?;
    let error = rustok_outbox_storage::drain::verify_standalone_drain(&db)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("could not obtain lock"), "{error}");
    writer.rollback().await?;

    let cutover = db
        .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
        .await?;
    rustok_outbox_storage::drain::verify_standalone_drain_in_tx(&cutover).await?;
    let writer = db.begin().await?;
    let error = writer
        .execute_unprepared("LOCK TABLE sys_events IN ROW EXCLUSIVE MODE NOWAIT")
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("could not obtain lock"),
        "{error}"
    );
    writer.rollback().await?;
    cutover.rollback().await?;

    check_standalone_drain(db).await
}

async fn check_standalone_drain(db: DatabaseConnection) -> Result<()> {
    const ROUTE: &str = "test-drain-route";
    const HANDLER: &str = "test-drain.handlers";
    const CURSOR: &str = "test-drain.cursor";

    let schema = SchemaManager::new(&db);
    crate::migration::drop_outbox_consumer_completions(&schema).await?;
    rustok_outbox_storage::drain::verify_standalone_drain(&db).await?;
    let error = OutboxConsumer::verify_local_resume(&db).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("outbox_consumer_completed_events"),
        "{error}"
    );
    // Commit-time local admission must refuse the same missing storage,
    // even when the standalone queue itself is already settled.
    let missing = db.begin().await?;
    let error = rustok_outbox_storage::drain::verify_local_resume_in_tx(&missing)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("outbox_consumer_completed_events"),
        "{error}"
    );
    missing.rollback().await?;
    crate::migration::create_outbox_consumer_completions(&schema).await?;
    OutboxConsumer::verify_local_resume(&db).await?;
    let settled = db.begin().await?;
    rustok_outbox_storage::drain::verify_local_resume_in_tx(&settled).await?;
    settled.commit().await?;

    rustok_outbox_storage::drain::verify_standalone_drain(&db).await?;
    let event = event();
    OutboxTransport::new(db.clone())
        .publish(event.clone())
        .await?;
    let pending = rustok_outbox_storage::drain::verify_standalone_drain(&db)
        .await
        .unwrap_err()
        .to_string();
    assert!(pending.contains(&event.id.to_string()) && pending.contains("pending status"));

    let consumer = OutboxConsumer::new(db.clone());
    consumer
        .register_route_obligations(
            &[HANDLER, CURSOR],
            std::slice::from_ref(&event.event_type),
            ROUTE,
        )
        .await?;
    consumer
        .register_route_obligations(
            &["other.cursor"],
            std::slice::from_ref(&event.event_type),
            "old-route",
        )
        .await?;
    consumer
        .register_required_event_types("other.unscoped", std::slice::from_ref(&event.event_type))
        .await?;
    let local = Arc::new(MemoryTransport::default());
    let mut received = local.event_bus().subscribe();
    let relay = OutboxRelay::new(db.clone(), local).with_delivery_route(ROUTE);
    assert_eq!(relay.process_pending_once(None).await?, 1);
    assert_eq!(received.try_recv().unwrap().id, event.id);
    let pending = rustok_outbox_storage::drain::verify_standalone_drain(&db)
        .await
        .unwrap_err()
        .to_string();
    assert!(
        pending.contains(&event.id.to_string())
            && pending.contains("missing required consumer acknowledgement")
    );

    let envelope = ContractEventEnvelope::from_root_envelope(event).unwrap();
    let source = crate::SysEvents::find_by_id(envelope.id())
        .one(&db)
        .await?
        .unwrap();
    let scope = ConsumerPositionScope::new(HANDLER, CURSOR, ROUTE, "domain")?;
    assert!(
        consumer
            .prepare_position(&scope, &source, 1, 0, &envelope)
            .await?
    );
    let pending = rustok_outbox_storage::drain::verify_standalone_drain(&db)
        .await
        .unwrap_err()
        .to_string();
    assert!(pending.contains(&source.id.to_string()) && pending.contains("unsettled Iggy cursor"));
    consumer.settle_position(&scope, &source, 1, 0).await?;
    assert!(
        rustok_outbox_storage::drain::verify_standalone_drain(&db)
            .await
            .is_err()
    );
    consumer
        .acknowledge_existing("other.unscoped", source.id)
        .await?;
    rustok_outbox_storage::drain::verify_standalone_drain(&db).await?;
    assert!(
        crate::SysEvents::find_by_id(source.id)
            .one(&db)
            .await?
            .is_some()
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires dedicated Iggy at RUSTOK_IGGY_EXTERNAL_TEST_ADDRESS"]
async fn prepared_cutover_resumes_after_broker_commit_and_sql_failure() -> Result<()> {
    const GROUP: &str = "cutover";
    const TOPIC: &str = "domain";
    let address = std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_ADDRESS").unwrap();
    let broker = Arc::new(
        IggyTransport::new(IggyConfig {
            mode: IggyMode::External,
            external: ExternalConfig {
                addresses: vec![address],
                username: std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_USERNAME")
                    .unwrap_or_else(|_| "iggy".into()),
                password: std::env::var("RUSTOK_IGGY_EXTERNAL_TEST_PASSWORD")
                    .unwrap_or_else(|_| "iggy".into()),
                ..Default::default()
            },
            topology: TopologyConfig {
                stream_name: format!("outbox-cutover-{}", Uuid::new_v4().simple()),
                domain_partitions: 1,
                ..Default::default()
            },
            ..Default::default()
        })
        .await?,
    );
    let url = std::env::var("RUSTOK_OUTBOX_CUTOVER_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "sqlite::memory:".into());
    let db = database(&url).await;
    let postgres = db.get_database_backend() == DatabaseBackend::Postgres;
    let manager = SchemaManager::new(&db);
    let migration = crate::migration::OutboxIggyCutoversMigration;
    migration.down(&manager).await?;
    migration.up(&manager).await?;
    let previous = event();
    let mut next = previous.clone();
    next.id = Uuid::new_v4();
    let outbox = OutboxTransport::new(db.clone());
    outbox.publish(previous.clone()).await?;
    broker.publish(previous.clone()).await?;
    outbox.acknowledge(previous.id).await?;
    outbox.publish(next.clone()).await?;
    for topic in topics() {
        broker
            .open_persistent_contract_consumer_group(GROUP, topic)
            .await?
            .shutdown()
            .await?;
    }

    let target = Arc::new(IggyBrokerDelivery::new(broker.clone(), "test-iggy"));
    {
        let cutover = IggyCutover::new(&db, "old-route", &target, GROUP)?;
        assert!(cutover.initialize().await.is_err());
        cutover.prepare().await?;
        db.execute_unprepared(if postgres {
            "CREATE FUNCTION reject_cutover_ready() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'injected after Iggy initialization'; END $$;
             CREATE TRIGGER reject_cutover_ready BEFORE UPDATE ON outbox_iggy_cutovers
             FOR EACH ROW EXECUTE FUNCTION reject_cutover_ready()"
        } else {
            "CREATE TRIGGER reject_cutover_ready BEFORE UPDATE ON outbox_iggy_cutovers
             BEGIN SELECT RAISE(ABORT, 'injected after Iggy initialization'); END"
        })
        .await?;
        let error = cutover.initialize().await.unwrap_err().to_string();
        assert!(
            error.contains("injected after Iggy initialization"),
            "{error}"
        );
        assert!(!cutover.load_after_drain().await?.unwrap().initialized);
    }
    let offset = [(1, 0)].into();
    assert_eq!(broker.committed_group_offsets(GROUP, TOPIC).await?, offset);
    db.execute_unprepared(if postgres {
        "DROP TRIGGER reject_cutover_ready ON outbox_iggy_cutovers;
         DROP FUNCTION reject_cutover_ready()"
    } else {
        "DROP TRIGGER reject_cutover_ready"
    })
    .await?;
    let resumed = IggyCutover::new(&db, "old-route", &target, GROUP)?;
    let saved = resumed.load_after_drain().await?.unwrap();
    assert!(
        IggyCutover::new(&db, "different-old-route", &target, GROUP)?
            .prepare()
            .await
            .is_err()
    );
    resumed.ensure_initialized().await?;
    let initialized = resumed.load_after_drain().await?.unwrap();
    assert_eq!(initialized.boundaries, saved.boundaries);
    assert!(initialized.initialized);
    assert!(migration.down(&manager).await.is_err());
    assert_eq!(broker.committed_group_offsets(GROUP, TOPIC).await?, offset);

    let route = target.delivery_route().to_owned();
    let consumer = OutboxConsumer::new(db.clone());
    consumer
        .register_route_obligations(
            &["cutover.handlers", "cutover.cursor"],
            &[next.event_type.clone()],
            &route,
        )
        .await?;
    let relay = OutboxRelay::new_broker_only(db.clone(), target.clone()).with_delivery_route(route);
    assert_eq!(relay.process_pending_once(None).await?, 1);
    assert!(OutboxConsumer::verify_local_resume(&db).await.is_err());

    let mut replacement_config = broker.config().clone();
    replacement_config.topology.stream_name = format!("replacement-{}", Uuid::new_v4().simple());
    if let Ok(executable) = std::env::var("RUSTOK_IGGY_CUTOVER_TEST_BUNDLED_EXECUTABLE") {
        replacement_config.mode = IggyMode::Bundled;
        replacement_config.bundled.executable = executable;
        replacement_config.bundled.data_dir =
            std::env::var("RUSTOK_IGGY_CUTOVER_TEST_BUNDLED_DATA_DIR").unwrap();
        replacement_config.bundled.tcp_port =
            std::env::var("RUSTOK_IGGY_CUTOVER_TEST_BUNDLED_PORT")
                .unwrap()
                .parse()
                .unwrap();
        replacement_config.bundled.http_port = 0;
        replacement_config.bundled.environment.extend([
            ("IGGY_QUIC_ENABLED".into(), "false".into()),
            ("IGGY_WEBSOCKET_ENABLED".into(), "false".into()),
        ]);
    }
    let replacement_broker = Arc::new(IggyTransport::new(replacement_config).await?);
    let replacement = IggyBrokerDelivery::new(replacement_broker.clone(), "test-iggy");
    let replacement_group = IggyCutover::module_group(&db, &replacement).await?;
    assert_ne!(replacement_group, GROUP);
    assert_eq!(IggyCutover::module_group(&db, &target).await?, GROUP);
    let switch = IggyCutover::new(
        &db,
        target.delivery_route(),
        &replacement,
        &replacement_group,
    )?;
    let error = switch.ensure_initialized().await.unwrap_err();
    assert!(error.to_string().contains(&next.id.to_string()), "{error}");

    let group = broker
        .open_persistent_contract_consumer_group(GROUP, TOPIC)
        .await?;
    let message = tokio::time::timeout(Duration::from_secs(15), group.receive())
        .await
        .map_err(|_| Error::External("Iggy cutover test receive timed out".into()))??
        .unwrap();
    assert_eq!(message.envelope.id(), next.id);
    assert_eq!(message.offset(), Some(1));
    consumer
        .acknowledge_existing("cutover.handlers", next.id)
        .await?;
    assert!(OutboxConsumer::verify_local_resume(&db).await.is_err());
    assert!(switch.ensure_initialized().await.is_err());
    group.acknowledge(&message).await?;
    consumer
        .acknowledge_existing("cutover.cursor", next.id)
        .await?;
    OutboxConsumer::verify_local_resume(&db).await?;
    resumed.ensure_initialized().await?;
    assert_eq!(
        broker.committed_group_offsets(GROUP, TOPIC).await?,
        [(1, 1)].into()
    );
    group.shutdown().await?;
    switch.ensure_initialized().await?;
    resumed.ensure_initialized().await?;
    assert!(
        replacement_broker
            .committed_group_offsets(&replacement_group, TOPIC)
            .await?
            .is_empty()
    );
    assert_eq!(
        IggyCutover::module_group(&db, &replacement).await?,
        replacement_group
    );
    assert_eq!(
        broker.committed_group_offsets(GROUP, TOPIC).await?,
        [(1, 1)].into()
    );
    replacement_broker.shutdown().await?;
    let fresh = IggyCutover::new(&db, "old-route", &target, "different-fresh-group")?;
    assert!(fresh.ensure_initialized().await.is_err());
    let first_db = database("sqlite::memory:").await;
    let first_target = IggyBrokerDelivery::new(broker.clone(), "test-first-start");
    IggyCutover::new(&first_db, "old-route", &first_target, "first-start")?
        .ensure_initialized()
        .await?;
    assert_eq!(
        broker.committed_group_offsets("first-start", TOPIC).await?,
        [(1, 1)].into()
    );
    broker.shutdown().await
}
