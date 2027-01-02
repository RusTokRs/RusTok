//! Compose all three actual settlement adapters under one journal lifecycle.
//! The remote build worker is deterministic; Social Graph enters through its
//! typed projection contract, while Forum uses the real category owner command.

#![cfg(test)]

use super::super::require_manifest_inventory;
use super::*;
use crate::services::{
    forum_search_owner_revision::{
        ForumSearchOfflineRouteSettlement, ServerForumProjectionOwnerRevisionSourcePort,
    },
    forum_taxonomy::ServerForumTaxonomyPort,
};
use rustok_api::{
    PortError, SharedStaticModuleSettingsReader, StaticModuleSettingsReader,
    StaticModuleSettingsSnapshot,
};
use rustok_core::{
    MigrationSource, ModuleRuntimeExtensions, SecurityContext, UserRole,
    events::{EventTransport, ReliabilityLevel, TransactionalEventBus},
};
use rustok_events::SocialGraphRelationEvent;
use rustok_events_module::{ContractDelivery, IggyConsumerRuntime};
use rustok_forum::{
    CategoryService, CreateCategoryInput, ForumModule, ForumSearchProjectionSourceFactory,
};
use rustok_search::projection_source::SearchProjectionSourceFactory;
use rustok_search::{
    FORUM_SEARCH_CONTRACT_CONSUMER_GROUP, FORUM_SEARCH_CONTRACT_TOPIC, ForumProjectionReconciler,
    ForumSearchContractIngress, ForumSearchContractIngressOutcome, SearchModule,
};
use rustok_social_graph::{
    SocialGraphModule,
    index_consumer::{
        SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC, SocialGraphIndexConsumer,
        SocialGraphIndexProcessOutcome,
    },
    index_dlq_receipt::SocialGraphIndexDlqReceiptStore,
};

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

async fn install_all_owners(db: &DatabaseConnection) -> TestResult<()> {
    install_fixture(db).await?;
    db.execute_unprepared(
        "CREATE TABLE tenants (id uuid PRIMARY KEY);
         CREATE TABLE users (id uuid PRIMARY KEY, tenant_id uuid NOT NULL REFERENCES tenants(id),
                             UNIQUE (tenant_id, id))",
    )
    .await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_outbox::OutboxModule
        .migrations()
        .into_iter()
        .chain(rustok_taxonomy::TaxonomyModule.migrations())
        .chain(rustok_index::IndexModule.migrations())
        .chain(SocialGraphModule.migrations())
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

fn inventory(social_group: &str) -> BTreeMap<String, Vec<String>> {
    assert_eq!(SOCIAL_GRAPH_INDEX_TOPIC, FORUM_SEARCH_CONTRACT_TOPIC);
    BTreeMap::from([
        (
            SOCIAL_GRAPH_INDEX_TOPIC.to_owned(),
            vec![
                social_group.to_owned(),
                FORUM_SEARCH_CONTRACT_CONSUMER_GROUP.to_owned(),
            ],
        ),
        (
            MODULE_BUILD_TOPIC.to_owned(),
            vec![MODULE_BUILD_CONSUMER_GROUP.to_owned()],
        ),
    ])
}

async fn create_group(broker: &IggyTransport, group: &str, topic: &str) -> TestResult<()> {
    broker
        .open_persistent_contract_consumer_group(group, topic)
        .await?
        .shutdown()
        .await?;
    Ok(())
}

async fn reconcile_forum(
    db: &DatabaseConnection,
    reconciler: &ForumProjectionReconciler,
    tenant: Uuid,
    revision: i64,
    root: Uuid,
) -> TestResult<()> {
    let report = reconciler.sweep_due(8, 8).await?;
    assert_eq!(report.completed_events, 1);
    assert_eq!(report.owner_revisions_checkpointed, 1);
    assert_eq!(report.owner_tenants_failed, 0);
    let txn = db.begin().await?;
    assert_eq!(
        ForumSearchContractIngress::lock_offline_owner_settlement_on(&txn).await?,
        1
    );
    ForumSearchContractIngress::verify_offline_owner_head_on(&txn, tenant, revision, root).await?;
    txn.rollback().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a fresh disposable journal_three_owners PostgreSQL database with logical WAL and Iggy"]
async fn three_owners_rebind_release_retire_to_outbox() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let database: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database() AS name",
        ))
        .await?
        .ok_or("missing database name")?
        .try_get("", "name")?;
    assert_eq!(database, "journal_three_owners");
    install_all_owners(&db).await?;

    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let target = Uuid::new_v4();
    let relation = Uuid::new_v4();
    let observation = Uuid::new_v4();
    let operator = actor.to_string();
    db.execute_unprepared(&format!(
        "INSERT INTO tenants(id) VALUES ('{tenant}');
         INSERT INTO users(id, tenant_id) VALUES ('{actor}', '{tenant}'), ('{target}', '{tenant}')"
    ))
    .await?;

    let slot = format!("owners_journal_{}", Uuid::new_v4().simple());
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
            create_group(broker, JOURNAL_MODULE_GROUP, topic).await?;
        }
        create_group(broker, MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC).await?;
        create_group(
            broker,
            FORUM_SEARCH_CONTRACT_CONSUMER_GROUP,
            FORUM_SEARCH_CONTRACT_TOPIC,
        )
        .await?;
    }
    create_group(
        &old,
        SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
        SOCIAL_GRAPH_INDEX_TOPIC,
    )
    .await?;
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
    let store = SocialGraphIndexDlqReceiptStore::new(
        db.clone(),
        std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
    );

    let listeners = EventBus::new();
    let mut dispatcher = EventDispatcher::new(listeners.clone());
    dispatcher.register(HostListener(Arc::new(AtomicUsize::new(0))));
    let dispatcher = dispatcher.start_with_contract_delivery()?;
    let worker_calls = Arc::new(AtomicUsize::new(0));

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
    let forum_owner = CategoryService::new(db.clone())
        .with_taxonomy_port(taxonomy)
        .with_event_bus(TransactionalEventBus::new(transport.clone()));
    let forum = ForumSearchOfflineRouteSettlement;
    let build = ModuleBuildOfflineRouteSettlement { max_rows: 8 };

    // Leave the Forum inbox unresolved after broker drain in both generations.
    // This makes it possible to prove that all other completed owners cannot
    // authorize the transition or retirement on its behalf.
    let deliver = |broker: Arc<IggyTransport>,
                   revision: i64,
                   physical_group: String,
                   physical_generation: i64| {
        let db = db.clone();
        let slot = slot.clone();
        let replication = replication.clone();
        let listeners = listeners.clone();
        let calls = worker_calls.clone();
        let transport = transport.clone();
        let forum_owner = &forum_owner;
        async move {
            let publisher = transport
                .open_publisher(replication, broker.clone())
                .await?;
            let (reliability, events) = database_publisher(&db).await?;
            assert_eq!(reliability, ReliabilityLevel::Streaming);
            let service = SeaOrmModuleBuildService::with_infrastructure(
                db.clone(),
                ControlPlaneInfrastructure::default()
                    .with_transactional_event_writer(Arc::new(events)),
            );
            let source =
                IggyModuleBuildDeliverySource::open_for_database(db.clone(), broker.clone())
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
            let social = prepared.into_consumer();
            assert_eq!(social.physical_group(), physical_group);
            assert_eq!(generation, physical_generation);
            let (stop, stopped) = watch::channel(false);
            let host = journal_module_delivery(&db, broker.clone(), listeners, |target| target)
                .start(stopped.clone())
                .await?;
            let runtime = IggyConsumerRuntime::new_journal(broker.clone(), db.clone());
            let social_cursor = runtime
                .open_contract_consumer(&physical_group, SOCIAL_GRAPH_INDEX_TOPIC, &stopped)
                .await
                .map_err(|error| error.to_string())?
                .ok_or("Social Graph cursor refused")?;
            let forum_cursor = runtime
                .open_contract_consumer(
                    FORUM_SEARCH_CONTRACT_CONSUMER_GROUP,
                    FORUM_SEARCH_CONTRACT_TOPIC,
                    &stopped,
                )
                .await
                .map_err(|error| error.to_string())?
                .ok_or("Forum cursor refused")?;
            let worker = TerminalWorker {
                db: db.clone(),
                broker: broker.clone(),
                calls,
            };
            let consumer = ModuleBuildDeliveryConsumer::new(&service, &worker);

            let delivered: TestResult<_> = async {
                let build_request = request(tenant, actor);
                assert!(service.submit(build_request.clone()).await?.created);
                let publisher = timeout(Duration::from_secs(20), publisher.forward_transaction()).await??;
                let delivery = timeout(Duration::from_secs(15), source.receive()).await??.ok_or("missing build delivery")?;
                assert_eq!(delivery.request_id, build_request.request_id);
                let ModuleBuildDeliveryResult::Persisted(record) = consumer.process_and_acknowledge(&source, delivery).await? else {
                    return Err("missing terminal build result".into());
                };
                assert_eq!(record.revision, 3);
                let publisher = timeout(Duration::from_secs(20), publisher.forward_transaction()).await??;

                let social_event = ContractEventEnvelope::new(
                    tenant, None, SocialGraphRelationEvent::RelationStateChanged {
                        relation_id: relation, source_user_id: actor, target_user_id: target,
                        relation_kind: "follow".to_owned(), active: revision == 1, revision,
                    },
                )?;
                transport.publish_contract(social_event.clone()).await?;
                let publisher = timeout(Duration::from_secs(20), publisher.forward_transaction()).await??;

                let category = forum_owner.create(
                    rustok_api::StorageScope::try_from(tenant).expect("fixture storage"), SecurityContext::new(UserRole::Admin, Some(actor)),
                    CreateCategoryInput {
                        locale: "en".to_owned(), name: format!("Shared category {revision}"),
                        slug: format!("shared-category-{revision}"), description: None,
                        icon: None, color: None, parent_id: None, position: Some(0), moderated: false,
                    },
                ).await?;
                let publisher = timeout(Duration::from_secs(20), publisher.forward_transaction()).await??;

                // Each physical domain cursor must account for all three
                // domain events: build completion, relation fact, Forum fact.
                let mut social_effects = 0;
                let mut social_ignored = 0;
                for _ in 0..3 {
                    let delivery = timeout(Duration::from_secs(15), social_cursor.receive_delivery()).await??.ok_or("missing social domain delivery")?;
                    let ContractDelivery::Event(delivery) = delivery else { return Err("unexpected Social Graph decode failure".into()); };
                    social.check_physical_source_admission(broker.admitted_route_fingerprint(), generation).await?;
                    match social.project_consumed(&delivery).await? {
                        SocialGraphIndexProcessOutcome::Projected(rustok_index::MutationApplyOutcome::Applied { source_version }) => {
                            assert_eq!(delivery.envelope().id(), social_event.id());
                            assert_eq!(source_version, u64::try_from(revision)?);
                            social_effects += 1;
                        }
                        SocialGraphIndexProcessOutcome::IgnoredUnrelated { .. } => social_ignored += 1,
                        other => return Err(format!("unexpected Social Graph outcome: {other:?}").into()),
                    }
                    social.acknowledge_consumed(&delivery, |delivery| {
                        let cursor = &social_cursor;
                        async move { cursor.acknowledge(&delivery).await }
                    }).await?;
                }
                assert_eq!((social_effects, social_ignored), (1, 2));
                let ingress = ForumSearchContractIngress::new(db.clone());
                let mut root = None;
                let mut ignored = 0;
                for _ in 0..3 {
                    let delivery = timeout(Duration::from_secs(15), forum_cursor.receive_delivery()).await??.ok_or("missing Forum domain delivery")?;
                    let ContractDelivery::Event(delivery) = delivery else { return Err("unexpected Forum decode failure".into()); };
                    match ingress.ingest(delivery.envelope()).await? {
                        ForumSearchContractIngressOutcome::DurablyAccepted { root_event_id, owner_revision } => {
                            assert_eq!(owner_revision, revision);
                            assert!(root.replace(root_event_id).is_none());
                        }
                        ForumSearchContractIngressOutcome::IgnoredUnrelated { .. } => ignored += 1,
                    }
                    forum_cursor.acknowledge(&delivery).await?;
                }
                assert_eq!(ignored, 2);
                let root = root.ok_or("missing Forum invalidation")?;
                timeout(Duration::from_secs(15), async {
                    loop {
                        let domain = broker.committed_group_offsets(JOURNAL_MODULE_GROUP, "domain").await?;
                        let system = broker.committed_group_offsets(JOURNAL_MODULE_GROUP, "system").await?;
                        let build_host = broker.committed_group_offsets(JOURNAL_MODULE_GROUP, MODULE_BUILD_TOPIC).await?;
                        let build_owner = broker.committed_group_offsets(MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC).await?;
                        let social = broker.committed_group_offsets(&physical_group, "domain").await?;
                        let forum = broker.committed_group_offsets(FORUM_SEARCH_CONTRACT_CONSUMER_GROUP, "domain").await?;
                        if domain.len() == 1 && domain.values().all(|offset| *offset == 2)
                            && domain == social && domain == forum
                            && system.len() == 1 && build_host.len() == 1 && build_host == build_owner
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
                let completed = service.load_completed(tenant, build_request.request_id).await?;
                assert_eq!(completed.result, cancelled_result(&build_request));
                Ok((root, category.id, completed))
            }.await;
            stop.send_replace(true);
            let (task, failed) = host.into_task();
            let joined = timeout(Duration::from_secs(15), task).await;
            let social_closed = social_cursor.shutdown().await;
            let forum_closed = forum_cursor.shutdown().await;
            let build_closed = source.shutdown().await;
            let delivered = delivered?;
            joined??;
            social_closed?;
            forum_closed?;
            build_closed?;
            assert!(!failed.load(Ordering::Acquire));
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(delivered)
        }
    };

    let result: TestResult<()> = async {
        let (first_root, first_category, first_build) = deliver(
            old.clone(), 1, SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.to_owned(), 0,
        ).await?;
        let paused = store.change_physical_route_admission(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &old_route, 0, false, &operator).await?;
        store.record_coordinated_drain_observation(&old_observer, &old_route, paused, &operator).await?;
        let social = store.select_physical_successor(&old_observer, &old_route, paused, &new_route, &operator).await?;
        create_group(&new, &social.successor_group, SOCIAL_GRAPH_INDEX_TOPIC).await?;
        assert_eq!(store.admit_successor_target(&old_observer, &new_observer, &old_route, paused, &operator).await?, social);
        let old_groups = inventory(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP);
        let new_groups = inventory(&social.successor_group);
        let social_settlement = social.settlement(std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction));
    let owners: [&dyn OfflineOwnerRouteSettlement; 3] = [&social_settlement, &forum, &build];
        require_manifest_inventory(&old_groups, &owners, false)?;
        require_manifest_inventory(&new_groups, &owners, true)?;

        let refusal = old_observer.commit_closed_journal_rebind(
            &db, &new_observer, &old_groups, &new_groups, &owners, observation, actor,
        ).await.expect_err("unsettled Forum owner must veto global rebind");
        assert!(refusal.to_string().contains("Forum Search inbox contains unresolved work"));
        assert_eq!(PostgresJournalTransport::consumer_generation(&db, &old_route).await?, 1);
        assert!(store.committed_successor_selection(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP).await?.is_none());
        reconcile_forum(&db, &reconciler, tenant, 1, first_root).await?;
        for omitted in 0..owners.len() {
            let incomplete: Vec<_> = owners.iter().copied().enumerate()
                .filter_map(|(index, owner)| (index != omitted).then_some(owner)).collect();
            assert!(old_observer.verify_journal_source_rebind_readiness(
                &db, &new_observer, &old_groups, &new_groups, &incomplete,
            ).await.is_err());
        }

        let closed = old_observer.commit_closed_journal_rebind(
            &db, &new_observer, &old_groups, &new_groups, &owners, observation, actor,
        ).await?;
        assert_eq!(closed["closed_rebind_committed"], true);
        assert_eq!(closed["successor_activation_admitted"], false);
        assert!(PostgresJournalTransport::consumer_generation(&db, &new_route).await.is_err());
        assert!(store.bind_selected_physical_route(&new_route).await.is_err());
        assert!(IggyModuleBuildDeliverySource::open_for_database(db.clone(), new.clone()).await.is_err());
        assert!(old_observer.release_closed_journal_successor(
            &db, &new_observer, &old_groups, &new_groups, &owners, Uuid::new_v4(), actor,
        ).await.is_err());
        let released = old_observer.release_closed_journal_successor(
            &db, &new_observer, &old_groups, &new_groups, &owners, observation, actor,
        ).await?;
        assert_eq!(released["successor_activation_admitted"], true);
        assert_eq!(store.bind_selected_physical_route(&new_route).await?, (social.successor_group.clone(), 2));
        assert!(PostgresJournalTransport::consumer_generation(&db, &old_route).await.is_err());

        let (second_root, second_category, second_build) = deliver(
            new.clone(), 2, social.successor_group.clone(), 2,
        ).await?;
        assert_ne!(first_root, second_root);
        assert_ne!(first_category, second_category);
        assert_eq!(worker_calls.load(Ordering::SeqCst), 2);
        let refusal = new_observer.retire_successor_to_outbox(
            &db, &new_groups, &owners, &old_route, observation, actor, rustok_outbox_ports::RelayAdmissionBinding::new(rustok_outbox_ports::RelayConfig::default(), Some(std::sync::Arc::new(rustok_outbox::OutboxRelayAdmission))),
        ).await.expect_err("unresolved Forum inbox must veto retirement");
        assert!(refusal.to_string().contains("Forum Search inbox contains unresolved work"));
        assert!(!PostgresEventJournal::is_retired(&db).await?);
        assert_eq!(database_publisher(&db).await?.0, ReliabilityLevel::Streaming);
        reconcile_forum(&db, &reconciler, tenant, 2, second_root).await?;

        let limited = ModuleBuildOfflineRouteSettlement { max_rows: 1 };
        assert!(new_observer.verify_successor_global_settlement(
            &db, &new_groups, &[&social, &forum, &limited],
        ).await.is_err());
        let settled = new_observer.verify_successor_global_settlement(&db, &new_groups, &owners).await?;
        assert_eq!(settled["owner_settlement_verified"], true);
        assert_eq!(settled["neutral_receipt_settlement_verified"], true);
        assert_eq!(settled["retirement_authorized"], false);
        assert_eq!(settled["owner_pairs"].as_array().ok_or("missing owner pairs")?.len(), 3);

        assert!(new_observer.retire_successor_to_outbox(
            &db, &new_groups, &owners, &old_route, Uuid::new_v4(), actor, rustok_outbox_ports::RelayAdmissionBinding::new(rustok_outbox_ports::RelayConfig::default(), Some(std::sync::Arc::new(rustok_outbox::OutboxRelayAdmission))),
        ).await.is_err());
        let retired = new_observer.retire_successor_to_outbox(
            &db, &new_groups, &owners, &old_route, observation, actor, rustok_outbox_ports::RelayAdmissionBinding::new(rustok_outbox_ports::RelayConfig::default(), Some(std::sync::Arc::new(rustok_outbox::OutboxRelayAdmission))),
        ).await?;
        assert_eq!(retired["outbox_profile_committed"], true);
        assert!(PostgresEventJournal::is_retired(&db).await?);
        assert!(PostgresJournalTransport::consumer_generation(&db, &new_route).await.is_err());
        assert!(store.bind_selected_physical_route(&new_route).await.is_err());
        assert_eq!(database_publisher(&db).await?.0, ReliabilityLevel::Outbox);
        // Re-resolve the independent subscription through Events after the
        // profile transition. Neither former broker may become a legacy
        // unfenced delivery source just because the journal is retired.
        for broker in [&old, &new] {
            let refused = IggyModuleBuildDeliverySource::open_for_database(db.clone(), broker.clone()).await
                .expect_err("retired journal cannot authorize a legacy subscription");
            assert!(refused.contains("no admitted independent Iggy consumer route"));
        }

        // Compaction is host-only: both generations' specialized owner
        // results, physical completions and publication IDs must survive.
        let mut compacted = 0;
        for _ in 0..6 {
            let count = rustok_events_module::compact_retired_journal_completions(&db, observation, 2).await?;
            compacted += count;
            if count == 0 { break; }
        }
        assert_eq!(compacted, 10);
        assert_eq!(rustok_events_module::compact_retired_journal_completions(&db, observation, 2).await?, 0);
        let service = SeaOrmModuleBuildService::new(db.clone());
        for completed in [&first_build, &second_build] {
            assert_eq!(service.load_completed(tenant, completed.request.request_id).await?, *completed);
        }
        let txn = db.begin().await?;
        ForumSearchContractIngress::verify_offline_owner_head_on(&txn, tenant, 2, second_root).await?;
        txn.rollback().await?;
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT (SELECT count(*) FROM iggy_event_publications) = 10
              AND (SELECT count(*) FROM iggy_host_completion_evidence) = 10
              AND NOT EXISTS (SELECT 1 FROM iggy_module_completions)
              AND (SELECT count(*) FROM social_graph_index_source_completions WHERE consumer_group = $1) = 1
              AND (SELECT count(*) FROM social_graph_index_source_completions WHERE consumer_group = $2) = 1
              AND (SELECT count(*) FROM search_documents WHERE tenant_id = $3 AND source_module = 'forum'
                   AND entity_type = 'forum_category' AND document_id IN ($4, $5)) = 2 AS exact",
            [SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.into(), social.successor_group.clone().into(), tenant.into(), first_category.into(), second_category.into()],
        )).await?.ok_or("missing retained owner evidence")?;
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
