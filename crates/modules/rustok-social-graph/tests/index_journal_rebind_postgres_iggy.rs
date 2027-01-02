#![cfg(feature = "index-consumer")]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use rustok_core::{
    MigrationSource,
    events::{DomainEvent, EventBus, EventDispatcher, EventHandler, EventTransport, HandlerResult},
};
use rustok_events::{
    ContractEventEnvelope, ContractEventPayload, EventEnvelope, SocialGraphRelationEvent,
};
use rustok_events_module::{
    ContractDelivery, IggyConsumerRuntime, OfflineContractDrainObserver, journal_module_delivery,
};
use rustok_iggy::{
    ExternalConfig, IggyConfig, IggyMode, IggyTransport, TopologyConfig,
    postgres_journal::{
        JOURNAL_MODULE_GROUP, PostgresEventJournal, PostgresJournalTransport, ReplicationConfig,
    },
    producer::event_topic,
};
use rustok_social_graph::{
    SocialGraphModule,
    index_consumer::{
        SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC, SocialGraphIndexConsumer,
        SocialGraphIndexProcessOutcome,
    },
    index_dlq_receipt::SocialGraphIndexDlqReceiptStore,
};
use sea_orm::{ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::SchemaManager;
use tokio::{sync::watch, time::timeout};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

// The host delivery worker must execute a real acknowledged listener
// before its durable host receipt is written. Owner projection is separate.
struct HostReceiptHandler(Arc<AtomicUsize>);

#[async_trait::async_trait]
impl EventHandler for HostReceiptHandler {
    fn name(&self) -> &'static str {
        "social-graph-journal-fixture"
    }
    fn handles(&self, _: &DomainEvent) -> bool {
        false
    }
    async fn handle(&self, _: &EventEnvelope) -> HandlerResult {
        Ok(())
    }
    fn handles_contract(&self, _: &ContractEventPayload) -> bool {
        true
    }
    async fn handle_contract(&self, _: &ContractEventEnvelope) -> HandlerResult {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

async fn install_fixture(db: &DatabaseConnection) -> TestResult<()> {
    // Minimal platform dependency tables, matching the existing Index owner
    // PostgreSQL fixture. All owner and journal relations use real migrations.
    db.execute_unprepared(
        "CREATE TABLE tenants (id uuid PRIMARY KEY);
         CREATE TABLE users (id uuid PRIMARY KEY, tenant_id uuid NOT NULL REFERENCES tenants(id),
                             UNIQUE (tenant_id, id));
         CREATE TABLE event_delivery_settings (
             id integer PRIMARY KEY, profile varchar(32) NOT NULL, updated_by uuid,
             created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
         );
         INSERT INTO event_delivery_settings (id, profile) VALUES (1, 'iggy')"
    ).await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_iggy_connector::migrations::migrations()
        .into_iter()
        .chain(rustok_iggy::migrations::journal_migrations())
        .chain(rustok_index::IndexModule.migrations())
        .chain(SocialGraphModule.migrations())
    {
        migration.up(&manager).await?;
    }
    Ok(())
}

fn config(address: &str, stream: String) -> IggyConfig {
    IggyConfig {
        mode: IggyMode::External,
        external: ExternalConfig {
            addresses: vec![address.to_owned()],
            ..Default::default()
        },
        topology: TopologyConfig {
            stream_name: stream,
            domain_partitions: 1,
            ..Default::default()
        },
        ..Default::default()
    }
}

async fn create_group(broker: &IggyTransport, group: &str, topic: &str) -> TestResult<()> {
    broker
        .open_persistent_contract_consumer_group(group, topic)
        .await?
        .shutdown()
        .await?;
    Ok(())
}

/// A real owner migration, not an artificial insertion of release evidence.
/// Runs against two dedicated streams and a single real logical WAL slot.
#[tokio::test]
#[ignore = "requires a fresh isolated PostgreSQL database with logical WAL and Iggy"]
async fn social_graph_owner_rebind_preserves_projection_and_physical_admission() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let database: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database() AS name",
        ))
        .await?
        .ok_or("missing database name")?
        .try_get("", "name")?;
    assert_eq!(database, "journal_social_owner");
    install_fixture(&db).await?;

    let slot = format!("sg_journal_{}", Uuid::new_v4().simple());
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
    let transport = PostgresJournalTransport::new(db.clone(), PostgresEventJournal::new(&slot)?)?;
    transport.initialize_checkpoint(&slot).await?;

    let address = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BROKER")?;
    let old_config = config(&address, format!("{slot}-old"));
    let new_config = config(&address, format!("{slot}-new"));
    let old = Arc::new(IggyTransport::new(old_config.clone()).await?);
    let new = Arc::new(IggyTransport::new(new_config.clone()).await?);
    let old_route = old.admitted_route_fingerprint().to_owned();
    let new_route = new.admitted_route_fingerprint().to_owned();
    assert_ne!(old_route, new_route);
    let topics: BTreeSet<_> = rustok_events::event_schemas()
        .map(|schema| event_topic(schema.event_type))
        .collect();
    for broker in [&old, &new] {
        for topic in &topics {
            create_group(broker, JOURNAL_MODULE_GROUP, topic).await?;
        }
    }
    create_group(
        &old,
        SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
        SOCIAL_GRAPH_INDEX_TOPIC,
    )
    .await?;

    let store = SocialGraphIndexDlqReceiptStore::new(
        db.clone(),
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    );
    let actor = Uuid::new_v4();
    let preparation =
        rustok_iggy::IggyDrainObserver::connect(old_config.clone(), &old_route).await?;
    let initial_groups = BTreeMap::from([(
        SOCIAL_GRAPH_INDEX_TOPIC.to_owned(),
        vec![SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.to_owned()],
    )]);
    let prepared = transport
        .prepare_initial_subscription_inventory(&slot, &preparation, &initial_groups, actor)
        .await;
    let closed = preparation.shutdown().await;
    prepared?;
    closed?;
    let operator = actor.to_string();
    let observation = Uuid::new_v4();
    let tenant = Uuid::new_v4();
    let relation = Uuid::new_v4();
    let source = Uuid::new_v4();
    let target = Uuid::new_v4();
    db.execute_unprepared(&format!(
        "INSERT INTO tenants(id) VALUES ('{tenant}');
         INSERT INTO users(id, tenant_id) VALUES ('{source}', '{tenant}'), ('{target}', '{tenant}')"
    ))
    .await?;
    let event = |revision: i64, active| {
        ContractEventEnvelope::new(
            tenant,
            None,
            SocialGraphRelationEvent::RelationStateChanged {
                relation_id: relation,
                source_user_id: source,
                target_user_id: target,
                relation_kind: "follow".to_owned(),
                active,
                revision,
            },
        )
    };
    let old_observer = OfflineContractDrainObserver::connect(
        &db,
        old_config,
        &old_route,
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .await?;
    let new_observer = OfflineContractDrainObserver::connect(
        &db,
        new_config,
        &new_route,
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    )
    .await?;
    let listeners = EventBus::new();
    let host_effects = Arc::new(AtomicUsize::new(0));
    let mut dispatcher = EventDispatcher::new(listeners.clone());
    dispatcher.register(HostReceiptHandler(host_effects.clone()));
    let dispatcher = dispatcher.start_with_contract_delivery()?;

    let deliver_and_drain = |broker: Arc<IggyTransport>,
                             envelope: ContractEventEnvelope,
                             expected_group: String,
                             expected_generation: i64,
                             revision: i64| {
        let db = db.clone();
        let listeners = listeners.clone();
        let replication = replication.clone();
        let slot = slot.clone();
        let transport = &transport;
        async move {
            let publisher = transport
                .open_publisher(replication, broker.clone())
                .await?;
            let (prepared, generation) = SocialGraphIndexConsumer::prepare_admitted_standalone(
                db.clone(),
                broker.admitted_route_fingerprint(),
                rustok_index_ports::IndexMutationProjectionFactory(
                    rustok_index::in_process_index_mutation_projection,
                ),
                std::sync::Arc::new(
                    rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction,
                ),
                std::sync::Arc::new(
                    rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction,
                ),
            )
            .await?;
            let owner = prepared.into_consumer();
            assert_eq!(owner.physical_group(), expected_group);
            assert_eq!(generation, expected_generation);
            let (stop, stopped) = watch::channel(false);
            let host = journal_module_delivery(&db, broker.clone(), listeners, |target| target)
                .start(stopped.clone())
                .await?;
            let runtime = IggyConsumerRuntime::new_journal(broker.clone(), db.clone());
            let cursor = runtime
                .open_contract_consumer(owner.physical_group(), SOCIAL_GRAPH_INDEX_TOPIC, &stopped)
                .await
                .map_err(|error| error.to_string())?
                .ok_or("owner cursor refused")?;
            let delivered: TestResult<_> = async {
                transport.publish_contract(envelope.clone()).await?;
                let publisher = timeout(Duration::from_secs(15), publisher.forward_transaction()).await??;
                let delivery = timeout(Duration::from_secs(10), cursor.receive_delivery()).await??
                    .ok_or("missing owner delivery")?;
                let ContractDelivery::Event(delivery) = delivery else { return Err("unexpected decode failure".into()); };
                assert_eq!(delivery.envelope().id(), envelope.id());
                owner.check_physical_source_admission(broker.admitted_route_fingerprint(), generation).await?;
                assert_eq!(
                    owner.project_consumed(&delivery).await?,
                    SocialGraphIndexProcessOutcome::Projected(rustok_index::MutationApplyOutcome::Applied { source_version: u64::try_from(revision)? }),
                );
                owner.acknowledge_consumed(&delivery, |delivery| {
                    let cursor = &cursor;
                    async move { cursor.acknowledge(&delivery).await }
                }).await?;
                let expected = delivery.offset().ok_or("missing event offset")?;
                timeout(Duration::from_secs(10), async {
                    loop {
                        let offsets = broker.committed_group_offsets(JOURNAL_MODULE_GROUP, SOCIAL_GRAPH_INDEX_TOPIC).await?;
                        if offsets.get(&delivery.partition()).copied() == Some(expected) {
                            return Ok::<(), rustok_core::Error>(());
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }).await??;
                transport.begin_drain(&slot).await?;
                let publisher = timeout(Duration::from_secs(15), publisher.forward_transaction()).await??;
                timeout(Duration::from_secs(10), async {
                    loop {
                        let row = db.query_one_raw(Statement::from_sql_and_values(
                            DbBackend::Postgres,
                            "SELECT c.admitted_lsn = s.confirmed_flush_lsn AND a.drain_lsn <= s.confirmed_flush_lsn AS settled
                             FROM iggy_journal_checkpoint c CROSS JOIN iggy_journal_admission a
                             JOIN pg_catalog.pg_replication_slots s ON s.slot_name::text = $1
                             WHERE c.singleton AND a.singleton",
                            [slot.clone().into()],
                        )).await?.ok_or("missing drain checkpoint")?;
                        if row.try_get::<bool>("", "settled")? {
                            return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }).await??;
                publisher.shutdown().await?;
                Ok(())
            }.await;
            stop.send_replace(true);
            let (task, failed) = host.into_task();
            let joined = timeout(Duration::from_secs(15), task).await;
            let closed = cursor.shutdown().await;
            delivered?;
            joined??;
            closed?;
            assert!(!failed.load(Ordering::Acquire));
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        }
    };

    let result: TestResult<()> = async {
        deliver_and_drain(old.clone(), event(1, true)?, SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.to_owned(), 0, 1).await?;
        let paused = store.change_physical_route_admission(
            SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &old_route, 0, false, &operator,
        ).await?;
        assert_eq!(paused, 1);
        store.record_coordinated_drain_observation(&old_observer, &old_route, paused, &operator).await?;
        let selection = store.select_physical_successor(&old_observer, &old_route, paused, &new_route, &operator).await?;
        assert_ne!(selection.successor_group, SOCIAL_GRAPH_INDEX_CONSUMER_GROUP);
        create_group(&new, &selection.successor_group, SOCIAL_GRAPH_INDEX_TOPIC).await?;
        assert_eq!(store.admit_successor_target(&old_observer, &new_observer, &old_route, paused, &operator).await?, selection);
        let old_groups = BTreeMap::from([(SOCIAL_GRAPH_INDEX_TOPIC.to_owned(), vec![SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.to_owned()])]);
        let new_groups = BTreeMap::from([(SOCIAL_GRAPH_INDEX_TOPIC.to_owned(), vec![selection.successor_group.clone()])]);
        // Missing an observed specialized owner must fail closed, even
        // though the host completion and WAL positions are already settled.
        assert!(old_observer.verify_journal_source_rebind_readiness(
            &db, &new_observer, &old_groups, &new_groups, &[],
        ).await.is_err());
        let selected = selection.settlement(std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction));
        let owners: [&dyn rustok_events_module::OfflineOwnerRouteSettlement; 1] = [&selected];
        let closed = old_observer.commit_closed_journal_rebind(
            &db, &new_observer, &old_groups, &new_groups, &owners, observation, actor,
        ).await?;
        assert_eq!(closed["closed_rebind_committed"], true);
        assert_eq!(closed["successor_activation_admitted"], false);
        assert_eq!(store.selected_physical_group().await?, selection.successor_group);
        assert!(store.bind_selected_physical_route(&new_route).await.is_err());
        assert!(store.bind_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &old_route).await.is_err());

        // Wrong observation must not reopen either namespace.
        assert!(old_observer.release_closed_journal_successor(
            &db, &new_observer, &old_groups, &new_groups, &owners, Uuid::new_v4(), actor,
        ).await.is_err());
        assert!(store.bind_selected_physical_route(&new_route).await.is_err());
        let released = old_observer.release_closed_journal_successor(
            &db, &new_observer, &old_groups, &new_groups, &owners, observation, actor,
        ).await?;
        assert_eq!(released["successor_activation_admitted"], true);
        assert_eq!(store.bind_selected_physical_route(&new_route).await?, (selection.successor_group.clone(), 2));
        assert!(store.bind_selected_physical_route(&old_route).await.is_err());
        assert_eq!(store.committed_successor_selection(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP).await?, Some(selection.clone()));
        println!("Social Graph namespace closed and released atomically");

        deliver_and_drain(new.clone(), event(2, false)?, selection.successor_group.clone(), 2, 2).await?;
        let settled = new_observer.verify_successor_global_settlement(&db, &new_groups, &owners).await?;
        assert_eq!(settled["owner_settlement_verified"], true);
        assert_eq!(settled["neutral_receipt_settlement_verified"], true);
        assert_eq!(settled["retirement_authorized"], false);
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT (SELECT count(*) FROM social_graph_index_source_completions WHERE consumer_group = $1) = 1
              AND (SELECT count(*) FROM social_graph_index_source_completions WHERE consumer_group = $2) = 1
              AND (SELECT count(*) FROM iggy_module_completions) = 2 AS exact",
            [SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.into(), selection.successor_group.clone().into()],
        )).await?.ok_or("missing owner completion evidence")?;
        assert!(row.try_get::<bool>("", "exact")?);
        assert_eq!(host_effects.load(Ordering::SeqCst), 2);
        println!("both physical namespaces retained exact owner completions");
        Ok(())
    }.await;

    dispatcher.request_stop();
    let dispatcher_result = dispatcher.into_join_handle().await;
    let old_observer_closed = old_observer.shutdown().await;
    let new_observer_closed = new_observer.shutdown().await;
    let old_closed = old.shutdown().await;
    let new_closed = new.shutdown().await;
    result?;
    dispatcher_result?;
    old_observer_closed?;
    new_observer_closed?;
    old_closed?;
    new_closed?;
    db.execute_unprepared(&format!(
        "SELECT pg_catalog.pg_drop_replication_slot('{slot}'); DROP PUBLICATION {slot}"
    ))
    .await?;
    Ok(())
}
