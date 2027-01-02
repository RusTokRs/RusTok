//! Disposable PostgreSQL WAL and Iggy evidence using the actual host adapters.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use rustok_api::{
    PortError, SharedStaticModuleSettingsReader, StaticModuleSettingsReader,
    StaticModuleSettingsSnapshot,
};
use rustok_core::{
    MigrationSource, ModuleRuntimeExtensions, SecurityContext, UserRole,
    events::{
        DomainEvent, EventBus, EventDispatcher, EventHandler, HandlerResult, TransactionalEventBus,
    },
};
use rustok_events::{ContractEventEnvelope, ContractEventPayload, EventEnvelope};
use rustok_events_module::{
    ContractDelivery, IggyConsumerRuntime, OfflineContractDrainObserver,
    OfflineOwnerRouteSettlement, journal_module_delivery,
};
use rustok_forum::{
    CategoryService, CreateCategoryInput, ForumModule, ForumSearchProjectionSourceFactory,
};
use rustok_iggy::{
    ExternalConfig, IggyConfig, IggyMode, IggyTransport, TopologyConfig,
    postgres_journal::{
        JOURNAL_MODULE_GROUP, PostgresEventJournal, PostgresJournalTransport, ReplicationConfig,
    },
    producer::event_topic,
};
use rustok_search::projection_source::SearchProjectionSourceFactory;
use rustok_search::{
    FORUM_SEARCH_CONTRACT_CONSUMER_GROUP, FORUM_SEARCH_CONTRACT_TOPIC, ForumProjectionReconciler,
    ForumSearchContractIngress, ForumSearchContractIngressOutcome, SearchModule,
};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use tokio::{sync::watch, time::timeout};
use uuid::Uuid;

use super::{ForumSearchOfflineRouteSettlement, ServerForumProjectionOwnerRevisionSourcePort};
use crate::services::forum_taxonomy::ServerForumTaxonomyPort;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct PublicForumSettings;

#[async_trait::async_trait]
impl StaticModuleSettingsReader for PublicForumSettings {
    async fn settings(
        &self,
        _: Uuid,
        slug: &str,
    ) -> Result<Option<StaticModuleSettingsSnapshot>, PortError> {
        assert_eq!(slug, "forum");
        Ok(Some(StaticModuleSettingsSnapshot {
            enabled: Some(true),
            settings: serde_json::json!({}),
        }))
    }
}

struct HostListener;

#[async_trait::async_trait]
impl EventHandler for HostListener {
    fn name(&self) -> &'static str {
        "forum-journal-fixture"
    }
    fn handles(&self, _: &DomainEvent) -> bool {
        true
    }
    async fn handle(&self, _: &EventEnvelope) -> HandlerResult {
        Ok(())
    }
    fn handles_contract(&self, _: &ContractEventPayload) -> bool {
        true
    }
    async fn handle_contract(&self, _: &ContractEventEnvelope) -> HandlerResult {
        Ok(())
    }
}

async fn install_fixture(db: &DatabaseConnection) -> TestResult<()> {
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
        .chain(rustok_outbox::OutboxModule.migrations())
        .chain(rustok_taxonomy::TaxonomyModule.migrations())
    {
        migration.up(&manager).await?;
    }
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    for migration in ForumModule
        .migrations()
        .into_iter()
        .chain(SearchModule.migrations())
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

async fn verify_checkpoint(
    db: &DatabaseConnection,
    tenant: Uuid,
    revision: i64,
    root: Uuid,
) -> TestResult<()> {
    let txn = db.begin().await?;
    assert_eq!(
        ForumSearchContractIngress::lock_offline_owner_settlement_on(&txn).await?,
        1
    );
    ForumSearchContractIngress::verify_offline_owner_head_on(&txn, tenant, revision, root).await?;
    let wrong = ForumSearchContractIngress::verify_offline_owner_head_on(
        &txn,
        tenant,
        revision,
        Uuid::new_v4(),
    )
    .await
    .expect_err("wrong root identity must not settle");
    assert!(wrong.to_string().contains("checkpoint does not match"));
    txn.rollback().await?;
    Ok(())
}

/// Each category is created by Forum through the actual Taxonomy port and
/// transactional journal bus. Search uses its real durable inbox and sweeper.
#[tokio::test]
#[ignore = "requires a fresh disposable journal_forum_owner database with logical WAL and Iggy"]
async fn forum_search_owner_rebind_requires_exact_settled_checkpoint() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let database: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database() AS name",
        ))
        .await?
        .ok_or("missing database name")?
        .try_get("", "name")?;
    assert_eq!(database, "journal_forum_owner");
    install_fixture(&db).await?;

    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    db.execute_unprepared(&format!(
        "INSERT INTO tenants(id) VALUES ('{tenant}');
         INSERT INTO users(id, tenant_id) VALUES ('{actor}', '{tenant}')"
    ))
    .await?;

    let slot = format!("forum_journal_{}", Uuid::new_v4().simple());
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
    let transport = Arc::new(PostgresJournalTransport::new(
        db.clone(),
        PostgresEventJournal::new(&slot)?,
    )?);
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
            broker
                .open_persistent_contract_consumer_group(JOURNAL_MODULE_GROUP, topic)
                .await?
                .shutdown()
                .await?;
        }
        broker
            .open_persistent_contract_consumer_group(
                FORUM_SEARCH_CONTRACT_CONSUMER_GROUP,
                FORUM_SEARCH_CONTRACT_TOPIC,
            )
            .await?
            .shutdown()
            .await?;
    }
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
    let mut dispatcher = EventDispatcher::new(listeners.clone());
    dispatcher.register(HostListener);
    let dispatcher = dispatcher.start_with_contract_delivery()?;

    let taxonomy = ServerForumTaxonomyPort::shared(db.clone());
    let mut extensions = ModuleRuntimeExtensions::default();
    extensions.insert(taxonomy.clone());
    extensions.insert(SharedStaticModuleSettingsReader(Arc::new(
        PublicForumSettings,
    )));
    let projection =
        ForumSearchProjectionSourceFactory.build_with_extensions(db.clone(), &extensions);
    let reconciler = ForumProjectionReconciler::with_owner_revision_source(
        db.clone(),
        projection,
        ServerForumProjectionOwnerRevisionSourcePort::shared(db.clone()),
    );
    let owner = CategoryService::new(db.clone())
        .with_taxonomy_port(taxonomy)
        .with_event_bus(TransactionalEventBus::new(transport.clone()));

    let deliver_and_drain = |broker: Arc<IggyTransport>, revision: i64| {
        let db = db.clone();
        let slot = slot.clone();
        let listeners = listeners.clone();
        let replication = replication.clone();
        let owner = &owner;
        let transport = transport.clone();
        async move {
            let publisher = transport
                .open_publisher(replication, broker.clone())
                .await?;
            let (stop, stopped) = watch::channel(false);
            let host = journal_module_delivery(&db, broker.clone(), listeners, |target| target)
                .start(stopped.clone())
                .await?;
            let runtime = IggyConsumerRuntime::new_journal(broker.clone(), db.clone());
            let cursor = runtime
                .open_contract_consumer(
                    FORUM_SEARCH_CONTRACT_CONSUMER_GROUP,
                    FORUM_SEARCH_CONTRACT_TOPIC,
                    &stopped,
                )
                .await
                .map_err(|error| error.to_string())?
                .ok_or("Forum cursor refused")?;
            let delivered: TestResult<_> = async {
                let category = owner.create(
                    rustok_api::StorageScope::try_from(tenant).expect("fixture storage"), SecurityContext::new(UserRole::Admin, Some(actor)),
                    CreateCategoryInput {
                        locale: "en".to_owned(),
                        name: format!("Journal category {revision}"),
                        slug: format!("journal-category-{revision}"),
                        description: Some("Forum journal owner fixture".to_owned()),
                        icon: None, color: None, parent_id: None,
                        position: Some(0), moderated: false,
                    },
                ).await?;
                let publisher = timeout(Duration::from_secs(20), publisher.forward_transaction()).await??;
                let delivery = timeout(Duration::from_secs(15), cursor.receive_delivery()).await??
                    .ok_or("missing Forum invalidation")?;
                let ContractDelivery::Event(delivery) = delivery else {
                    return Err("unexpected Forum decode failure".into());
                };
                let root = delivery.envelope().causation_id().ok_or("missing Forum root identity")?;
                let ingress = ForumSearchContractIngress::new(db.clone());
                assert_eq!(ingress.ingest(delivery.envelope()).await?,
                    ForumSearchContractIngressOutcome::DurablyAccepted { root_event_id: root, owner_revision: revision });
                cursor.acknowledge(&delivery).await?;
                let offset = delivery.offset().ok_or("missing Forum broker offset")?;
                // Host must acknowledge both the system root and typed domain fact.
                timeout(Duration::from_secs(15), async {
                    loop {
                        let domain = broker.committed_group_offsets(JOURNAL_MODULE_GROUP, FORUM_SEARCH_CONTRACT_TOPIC).await?;
                        let system = broker.committed_group_offsets(JOURNAL_MODULE_GROUP, "system").await?;
                        if domain.get(&delivery.partition()).copied() == Some(offset)
                            && system.values().any(|offset| *offset == 0)
                        {
                            return Ok::<(), rustok_core::Error>(());
                        }
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }).await??;
                transport.begin_drain(&slot).await?;
                let publisher = timeout(Duration::from_secs(20), publisher.forward_transaction()).await??;
                timeout(Duration::from_secs(15), async {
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
                Ok((root, category.id))
            }.await;
            stop.send_replace(true);
            let (task, failed) = host.into_task();
            let joined = timeout(Duration::from_secs(15), task).await;
            let closed = cursor.shutdown().await;
            let identities = delivered?;
            joined??;
            closed?;
            assert!(!failed.load(std::sync::atomic::Ordering::Acquire));
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(identities)
        }
    };

    let groups = BTreeMap::from([(
        FORUM_SEARCH_CONTRACT_TOPIC.to_owned(),
        vec![FORUM_SEARCH_CONTRACT_CONSUMER_GROUP.to_owned()],
    )]);
    let adapter = ForumSearchOfflineRouteSettlement;
    let owners: [&dyn OfflineOwnerRouteSettlement; 1] = [&adapter];
    let observation = Uuid::new_v4();
    let result: TestResult<()> = async {
        let (first_root, first_category) = deliver_and_drain(old.clone(), 1).await?;
        let refusal = old_observer.verify_journal_source_rebind_readiness(
            &db, &new_observer, &groups, &groups, &owners,
        ).await.expect_err("broker ACK without projection must not settle");
        assert!(refusal.to_string().contains("Forum Search inbox contains unresolved work"));
        let report = reconciler.sweep_due(8, 8).await?;
        assert_eq!(report.completed_events, 1);
        assert_eq!(report.owner_revisions_checkpointed, 1);
        assert_eq!(report.owner_tenants_failed, 0);
        assert_eq!(report.owner_rebuilds, 0);
        verify_checkpoint(&db, tenant, 1, first_root).await?;

        let closed = old_observer.commit_closed_journal_rebind(
            &db, &new_observer, &groups, &groups, &owners, observation, actor,
        ).await?;
        assert_eq!(closed["closed_rebind_committed"], true);
        assert_eq!(closed["successor_activation_admitted"], false);
        let (_stop, stopped) = watch::channel(false);
        let runtime = IggyConsumerRuntime::new_journal(new.clone(), db.clone());
        assert!(runtime.open_contract_consumer(
            FORUM_SEARCH_CONTRACT_CONSUMER_GROUP, FORUM_SEARCH_CONTRACT_TOPIC, &stopped,
        ).await.is_err());
        assert!(old_observer.release_closed_journal_successor(
            &db, &new_observer, &groups, &groups, &owners, Uuid::new_v4(), actor,
        ).await.is_err());
        let released = old_observer.release_closed_journal_successor(
            &db, &new_observer, &groups, &groups, &owners, observation, actor,
        ).await?;
        assert_eq!(released["successor_activation_admitted"], true);

        let (second_root, second_category) = deliver_and_drain(new.clone(), 2).await?;
        assert_ne!(first_root, second_root);
        assert_ne!(first_category, second_category);
        assert!(new_observer.verify_successor_global_settlement(&db, &groups, &owners).await.is_err());
        let report = reconciler.sweep_due(8, 8).await?;
        assert_eq!(report.completed_events, 1);
        assert_eq!(report.owner_revisions_checkpointed, 1);
        assert_eq!(report.owner_tenants_failed, 0);
        assert_eq!(report.owner_rebuilds, 0);
        verify_checkpoint(&db, tenant, 2, second_root).await?;
        let settled = new_observer.verify_successor_global_settlement(&db, &groups, &owners).await?;
        assert_eq!(settled["owner_settlement_verified"], true);
        assert_eq!(settled["neutral_receipt_settlement_verified"], true);
        assert_eq!(settled["retirement_authorized"], false);

        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT
                (SELECT count(*) FROM search_projection_inbox WHERE tenant_id = $1 AND source_module = 'forum'
                    AND status = 'completed' AND event_id IN ($2, $3)) = 2
                AND (SELECT count(*) FROM search_documents WHERE tenant_id = $1 AND source_module = 'forum'
                    AND entity_type = 'forum_category' AND document_id IN ($4, $5)) = 2
                AND (SELECT count(*) FROM iggy_module_completions) = 4 AS exact",
            [tenant.into(), first_root.into(), second_root.into(), first_category.into(), second_category.into()],
        )).await?.ok_or("missing Forum settlement evidence")?;
        assert!(row.try_get::<bool>("", "exact")?);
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
