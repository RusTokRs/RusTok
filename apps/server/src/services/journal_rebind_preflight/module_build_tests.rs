//! Live Module Build owner handover. Only the isolated remote worker is
//! replaced with a deterministic terminal-result port.

#![cfg(test)]

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use rustok_core::events::{DomainEvent, EventBus, EventDispatcher, EventHandler, HandlerResult};
use rustok_events::{ContractEventEnvelope, ContractEventPayload, EventEnvelope};
use rustok_events_module::{
    OfflineContractDrainObserver, OfflineOwnerRouteSettlement, database_publisher,
    journal_module_delivery,
};
use rustok_iggy::{
    ExternalConfig, IggyConfig, IggyMode, IggyTransport, MODULE_BUILD_TOPIC, TopologyConfig,
    postgres_journal::{
        JOURNAL_MODULE_GROUP, PostgresEventJournal, PostgresJournalTransport, ReplicationConfig,
    },
    producer::event_topic,
};
use rustok_module_build_dispatcher::{
    IggyModuleBuildDeliverySource, ModuleBuildDeliveryConsumer, ModuleBuildDeliveryResult,
};
use rustok_modules::{
    ControlPlaneInfrastructure, MODULE_BUILD_COMPONENT_TARGET, MODULE_BUILD_CONSUMER_GROUP,
    MODULE_BUILD_PROTOCOL_VERSION, MODULE_BUILD_RUNTIME_ABI, MODULE_BUILD_SANDBOX_SCENARIO_PATH,
    MODULE_BUILD_WIT_VERSION, MODULE_BUILD_WIT_WORLD, ModuleBuildAuthoring,
    ModuleBuildDependencyPolicy, ModuleBuildEvidence, ModuleBuildExecutionFence, ModuleBuildLimits,
    ModuleBuildMetrics, ModuleBuildNetworkPolicy, ModuleBuildNextAction,
    ModuleBuildObligationState, ModuleBuildOutcome, ModuleBuildProtocolError, ModuleBuildRequest,
    ModuleBuildResult, ModuleBuildScenario, ModuleBuildSettlementError, ModuleBuildSource,
    ModuleBuildToolchain, ModuleBuildValidationProfile, ModuleBuildWitContract, ModuleBuildWorker,
    ModuleCommandContext, SeaOrmModuleBuildService,
};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use tokio::{sync::watch, time::timeout};
use uuid::Uuid;

use super::ModuleBuildOfflineRouteSettlement;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct HostListener(Arc<AtomicUsize>);

#[async_trait::async_trait]
impl EventHandler for HostListener {
    fn name(&self) -> &'static str {
        "module-build-journal-fixture"
    }
    fn handles(&self, _: &DomainEvent) -> bool {
        true
    }
    async fn handle(&self, _: &EventEnvelope) -> HandlerResult {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn handles_contract(&self, _: &ContractEventPayload) -> bool {
        false
    }
    async fn handle_contract(&self, _: &ContractEventEnvelope) -> HandlerResult {
        Ok(())
    }
}

fn digest(marker: char) -> String {
    format!("sha256:{}", marker.to_string().repeat(64))
}

fn request(tenant: Uuid, actor: Uuid) -> ModuleBuildRequest {
    ModuleBuildRequest {
        protocol_version: MODULE_BUILD_PROTOCOL_VERSION,
        request_id: Uuid::new_v4(),
        context: ModuleCommandContext {
            actor_id: actor,
            tenant_id: Some(tenant),
            trace_id: "journal-build-fixture".to_owned(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        project_id: "project:sample".to_owned(),
        source: ModuleBuildSource {
            digest: digest('a'),
            reference: format!("cas://{}", digest('a')),
        },
        scenario: ModuleBuildScenario {
            source_path: MODULE_BUILD_SANDBOX_SCENARIO_PATH.to_owned(),
            digest: digest('c'),
        },
        expected_module_slug: "sample_module".to_owned(),
        expected_version: "1.0.0".to_owned(),
        parent_release: None,
        runtime_abi: MODULE_BUILD_RUNTIME_ABI.to_owned(),
        wit: ModuleBuildWitContract {
            world: MODULE_BUILD_WIT_WORLD.to_owned(),
            version: MODULE_BUILD_WIT_VERSION.to_owned(),
        },
        toolchain: ModuleBuildToolchain {
            rust_toolchain: "1.100.1".to_owned(),
            component_target: MODULE_BUILD_COMPONENT_TARGET.to_owned(),
        },
        authoring: ModuleBuildAuthoring {
            sdk_version: "1.0.0".to_owned(),
            template_version: "1.0.0".to_owned(),
        },
        dependency_policy: ModuleBuildDependencyPolicy {
            lock_digest: digest('b'),
            allowed_registries: vec!["https://crates.io".to_owned()],
            allow_git_dependencies: false,
            allow_build_scripts: false,
            allow_native_links: false,
        },
        limits: ModuleBuildLimits {
            cpu_cores: 2,
            memory_bytes: 512 * 1024 * 1024,
            disk_bytes: 2 * 1024 * 1024 * 1024,
            process_limit: 32,
            output_bytes: 1024 * 1024,
            wall_clock_ms: 300_000,
        },
        network_policy: ModuleBuildNetworkPolicy::Denied,
        validation_profiles: vec![
            ModuleBuildValidationProfile::Check,
            ModuleBuildValidationProfile::Test,
        ],
        attempt: 1,
    }
}

fn cancelled_result(request: &ModuleBuildRequest) -> ModuleBuildResult {
    ModuleBuildResult {
        protocol_version: request.protocol_version,
        request_id: request.request_id,
        tenant_id: request.context.tenant_id.expect("validated tenant"),
        attempt: request.attempt,
        outcome: ModuleBuildOutcome::Cancelled,
        source_digest: request.source.digest.clone(),
        dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
        toolchain_digest: request.toolchain.protocol_digest(),
        wit_digest: request.wit.protocol_digest(),
        component_digest: None,
        sbom_digest: None,
        provenance_digest: None,
        component_interface: None,
        evidence: ModuleBuildEvidence {
            log_reference: request.source.reference.clone(),
            policy_report_reference: request.source.reference.clone(),
            validation_results: Vec::new(),
            scenario_comparison: None,
            diagnostics: Vec::new(),
        },
        publication: None,
        metrics: ModuleBuildMetrics {
            duration_ms: 1,
            peak_memory_bytes: 1,
            output_bytes: 1,
        },
        retryable: false,
        next_action: ModuleBuildNextAction::None,
    }
}

async fn assert_unsettled(
    db: &DatabaseConnection,
    request: &ModuleBuildRequest,
    state: ModuleBuildObligationState,
) -> TestResult<()> {
    let txn = db.begin().await?;
    let result = SeaOrmModuleBuildService::verify_global_settlement_in_tx(&txn, 8).await;
    txn.rollback().await?;
    assert!(matches!(result, Err(ModuleBuildSettlementError::Unsettled {
        tenant_id, request_id, state: actual,
    }) if Some(tenant_id) == request.context.tenant_id && request_id == request.request_id && actual == state));
    Ok(())
}

struct TerminalWorker {
    db: DatabaseConnection,
    broker: Arc<IggyTransport>,
    calls: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl ModuleBuildWorker for TerminalWorker {
    async fn execute_build(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        fence.validate_against(&request)?;
        self.calls.fetch_add(1, Ordering::SeqCst);
        // The dispatcher has committed the execution claim but must not
        // acknowledge the outstanding queue notification yet.
        assert_unsettled(&self.db, &request, ModuleBuildObligationState::LiveClaim)
            .await
            .map_err(|error| ModuleBuildProtocolError::Persistence(error.to_string()))?;
        let offsets = self
            .broker
            .committed_group_offsets(MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC)
            .await
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        assert!(
            offsets.is_empty(),
            "live worker must not have a committed queue offset"
        );
        Ok(cancelled_result(&request))
    }

    async fn recover_completed(
        &self,
        _: ModuleBuildRequest,
        _: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        Err(ModuleBuildProtocolError::ReconciliationRequired)
    }
}

async fn install_fixture(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared(
        "CREATE TABLE event_delivery_settings (
             id integer PRIMARY KEY, profile varchar(32) NOT NULL, updated_by uuid,
             created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now()
         );
         INSERT INTO event_delivery_settings (id, profile) VALUES (1, 'iggy')"
    ).await?;
    let manager = SchemaManager::new(db);
    for migration in rustok_iggy_connector::migrations::migrations()
        .into_iter()
        .chain(rustok_iggy::migrations::journal_migrations())
    {
        migration.up(&manager).await?;
    }
    // Install the actual queue migrations, not the whole module registry
    // with unrelated owners and infrastructure dependencies.
    let mut applied = Vec::new();
    for migration in rustok_modules::migrations::migrations() {
        let name = migration.name();
        if matches!(
            name,
            "m20260716_000012_module_build_requests"
                | "m20260822_000044_module_build_execution_claims"
                | "m20261224_000352_module_build_execution_fence"
                | "m20261225_000353_module_build_settlement"
        ) {
            migration.up(&manager).await?;
            applied.push(name.to_owned());
        }
    }
    assert_eq!(
        applied,
        [
            "m20260716_000012_module_build_requests",
            "m20260822_000044_module_build_execution_claims",
            "m20261224_000352_module_build_execution_fence",
            "m20261225_000353_module_build_settlement"
        ]
    );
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

#[tokio::test]
#[ignore = "requires a fresh disposable journal_build_owner PostgreSQL database with logical WAL and Iggy"]
async fn module_build_owner_rebind_preserves_terminal_results() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let database: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_database() AS name",
        ))
        .await?
        .ok_or("missing database name")?
        .try_get("", "name")?;
    assert_eq!(database, "journal_build_owner");
    install_fixture(&db).await?;

    let slot = format!("build_journal_{}", Uuid::new_v4().simple());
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
            broker
                .open_persistent_contract_consumer_group(JOURNAL_MODULE_GROUP, topic)
                .await?
                .shutdown()
                .await?;
        }
        broker
            .open_persistent_consumer_group(MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC)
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
    let host_effects = Arc::new(AtomicUsize::new(0));
    let worker_calls = Arc::new(AtomicUsize::new(0));
    let mut dispatcher = EventDispatcher::new(listeners.clone());
    dispatcher.register(HostListener(host_effects.clone()));
    let dispatcher = dispatcher.start_with_contract_delivery()?;
    let actor = Uuid::new_v4();
    let observation = Uuid::new_v4();
    let groups = BTreeMap::from([(
        MODULE_BUILD_TOPIC.to_owned(),
        vec![MODULE_BUILD_CONSUMER_GROUP.to_owned()],
    )]);
    let adapter = ModuleBuildOfflineRouteSettlement { max_rows: 8 };
    let owners: [&dyn OfflineOwnerRouteSettlement; 1] = [&adapter];

    let deliver_and_drain = |broker: Arc<IggyTransport>, request: ModuleBuildRequest| {
        let db = db.clone();
        let slot = slot.clone();
        let replication = replication.clone();
        let listeners = listeners.clone();
        let calls = worker_calls.clone();
        let transport = &transport;
        async move {
            let publisher = transport
                .open_publisher(replication, broker.clone())
                .await?;
            // Resolve the writer only after the journal route has been bound.
            // This is the same publisher composition as the standalone dispatcher.
            let (reliability, events) = database_publisher(&db).await?;
            assert_eq!(
                reliability,
                rustok_core::events::ReliabilityLevel::Streaming
            );
            let service = SeaOrmModuleBuildService::with_infrastructure(
                db.clone(),
                ControlPlaneInfrastructure::default()
                    .with_transactional_event_writer(Arc::new(events)),
            );
            let tenant = request.context.tenant_id.expect("tenant");
            let source =
                IggyModuleBuildDeliverySource::open_for_database(db.clone(), broker.clone())
                    .await?;
            let (stop, stopped) = watch::channel(false);
            let host = journal_module_delivery(&db, broker.clone(), listeners, |target| target)
                .start(stopped)
                .await?;
            let worker = TerminalWorker {
                db: db.clone(),
                broker: broker.clone(),
                calls,
            };
            let consumer = ModuleBuildDeliveryConsumer::new(&service, &worker);
            let delivered: TestResult<_> = async {
                assert!(service.submit(request.clone()).await?.created);
                assert!(!service.submit(request.clone()).await?.created);
                assert_unsettled(&db, &request, ModuleBuildObligationState::Queued).await?;
                let publisher = timeout(Duration::from_secs(20), publisher.forward_transaction()).await??;
                let delivery = timeout(Duration::from_secs(15), source.receive()).await??
                    .ok_or("missing queue delivery")?;
                assert_eq!(delivery.tenant_id, tenant);
                assert_eq!(delivery.request_id, request.request_id);
                let result = consumer.process_and_acknowledge(&source, delivery.clone()).await?;
                let ModuleBuildDeliveryResult::Persisted(record) = result else {
                    return Err("first delivery must persist a terminal result".into());
                };
                assert!(record.created);
                assert_eq!(record.revision, 3);
                assert_eq!(consumer.process(&delivery).await?, ModuleBuildDeliveryResult::AlreadySettled);
                let completed = service.load_completed(tenant, request.request_id).await?;
                assert_eq!(completed.request, request);
                assert_eq!(completed.result, cancelled_result(&request));
                assert_eq!(completed.revision, 3);

                // Completion itself publishes a second event. Forward it
                // before closing writer admission and draining the WAL.
                let publisher = timeout(Duration::from_secs(20), publisher.forward_transaction()).await??;
                timeout(Duration::from_secs(15), async {
                    loop {
                        let owner = broker.committed_group_offsets(MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_TOPIC).await?;
                        let queue = broker.committed_group_offsets(JOURNAL_MODULE_GROUP, MODULE_BUILD_TOPIC).await?;
                        let completion = broker.committed_group_offsets(JOURNAL_MODULE_GROUP, "domain").await?;
                        if owner.len() == 1 && owner == queue && completion.len() == 1 {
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
                Ok(completed)
            }.await;
            stop.send_replace(true);
            let (task, failed) = host.into_task();
            let joined = timeout(Duration::from_secs(15), task).await;
            let closed = source.shutdown().await;
            let completed = delivered?;
            joined??;
            closed?;
            assert!(!failed.load(Ordering::Acquire));
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(completed)
        }
    };

    let result: TestResult<()> = async {
        // Use distinct tenants so the global owner check cannot accidentally
        // accept just the currently executing tenant's queue.
        let first = deliver_and_drain(old.clone(), request(Uuid::new_v4(), actor)).await?;
        assert_eq!(worker_calls.load(Ordering::SeqCst), 1);
        assert!(old_observer.verify_journal_source_rebind_readiness(&db, &new_observer, &groups, &groups, &[]).await.is_err());
        let closed = old_observer.commit_closed_journal_rebind(
            &db, &new_observer, &groups, &groups, &owners, observation, actor,
        ).await?;
        assert_eq!(closed["closed_rebind_committed"], true);
        assert_eq!(closed["successor_activation_admitted"], false);
        assert!(IggyModuleBuildDeliverySource::open_for_database(db.clone(), new.clone()).await.is_err());
        assert!(old_observer.release_closed_journal_successor(
            &db, &new_observer, &groups, &groups, &owners, Uuid::new_v4(), actor,
        ).await.is_err());
        let released = old_observer.release_closed_journal_successor(
            &db, &new_observer, &groups, &groups, &owners, observation, actor,
        ).await?;
        assert_eq!(released["successor_activation_admitted"], true);
        assert!(IggyModuleBuildDeliverySource::open_for_database(db.clone(), old.clone()).await.is_err());

        let second = deliver_and_drain(new.clone(), request(Uuid::new_v4(), actor)).await?;
        assert_eq!(worker_calls.load(Ordering::SeqCst), 2);
        let limited = ModuleBuildOfflineRouteSettlement { max_rows: 1 };
        let error = new_observer.verify_successor_global_settlement(&db, &groups, &[&limited])
            .await.expect_err("partial owner inventory must not authorize settlement");
        assert!(error.to_string().contains("settlement exceeds its total row budget"));
        let settled = new_observer.verify_successor_global_settlement(&db, &groups, &owners).await?;
        assert_eq!(settled["owner_settlement_verified"], true);
        assert_eq!(settled["neutral_receipt_settlement_verified"], true);
        assert_eq!(settled["retirement_authorized"], false);

        let service = SeaOrmModuleBuildService::new(db.clone());
        let obligations = service.inspect_global_obligations(8).await?;
        assert_eq!(obligations.len(), 2);
        assert!(obligations.iter().all(|entry| entry.state == ModuleBuildObligationState::Completed && entry.revision == 3));
        for completed in [&first, &second] {
            assert_eq!(service.load_completed(completed.result.tenant_id, completed.request.request_id).await?, *completed);
        }
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT (SELECT count(*) FROM iggy_event_publications WHERE journal_generation = 1 AND journal_route = $1) = 2
                AND (SELECT count(*) FROM iggy_event_publications WHERE journal_generation = 2 AND journal_route = $2) = 2
                AND (SELECT count(*) FROM iggy_module_completions) = 4 AS exact",
            [old_route.clone().into(), new_route.clone().into()],
        )).await?.ok_or("missing build settlement evidence")?;
        assert!(row.try_get::<bool>("", "exact")?);
        assert_eq!(host_effects.load(Ordering::SeqCst), 4);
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

#[path = "three_owner_tests.rs"]
mod three_owner_tests;
