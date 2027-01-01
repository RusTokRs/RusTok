//! Prepare one complete Events delivery graph before the host opens its
//! publication fence. Backend selection, connector setup and worker
//! configuration are private to the Events owner.

use std::{any::Any, collections::BTreeMap, future::Future, sync::Arc, time::Duration};

use rustok_core::events::{EventTransport, MemoryTransport};
use rustok_outbox_ports::RelayAdmissionBinding;
#[cfg(test)]
use rustok_outbox_ports::RelayConfig;
use rustok_runtime::may_admit_next_worker_operation;
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};
use tokio::sync::watch;

use crate::{
    EventDeliveryProfile, EventModuleSelection, EventRuntime, IggyConnectorSettingsContext,
    IggyConnectorSettingsService, IggyConsumerRuntime, IggyJournalSettings, IggyTransportHandle,
    IggyTransportOpenError, LocalEventDeliveryTransport, OutboxRetentionSettings,
    iggy_module_delivery_worker::IggyJournalPublisherConfig,
    outbox_relay_worker::RelayRuntimeConfig,
};

/// Host effects wrap acknowledged local delivery, never transactional appends
/// or standalone remote publication. These flags describe delivery semantics,
/// rather than selecting a transport implementation in the host.
pub struct DeliveryEffectContext {
    pub transactional_writer: Option<Arc<dyn EventTransport>>,
    pub historical_local_drain: bool,
    pub independent_consumer_intake: bool,
}

pub type DeliveryEffects =
    Arc<dyn Fn(Arc<dyn EventTransport>) -> Arc<dyn EventTransport> + Send + Sync>;

/// Type-erased, owner-built worker configurations. The host registers each
/// value by its actual TypeId, under the same publication fence as the graph.
/// Backends can supply additional typed configurations without a host branch.
pub type RuntimeResource = Arc<dyn Any + Send + Sync>;

pub struct PreparedEventGraph {
    pub runtime: EventRuntime,
    pub resources: Vec<RuntimeResource>,
}

impl PreparedEventGraph {
    /// The graph was never published; no worker owns the connection yet.
    pub async fn abort(&self) -> rustok_core::Result<()> {
        self.runtime.shutdown_transport().await
    }
}

/// Bound broadcast allocation before any durable route or connector admission.
pub const MAX_EVENT_CHANNEL_CAPACITY: usize = 65_536;

pub struct RuntimePreparation<'a> {
    pub db: &'a DatabaseConnection,
    pub profile: EventDeliveryProfile,
    pub selection: &'a EventModuleSelection,
    pub channel_capacity: usize,
    pub background_workers: bool,
    pub relay_interval: Duration,
    pub relay_admission: RelayAdmissionBinding<DatabaseTransaction>,
    pub outbox_factory: Option<
        rustok_outbox_ports::SharedOutboxRuntimeFactory<DatabaseConnection, dyn EventTransport>,
    >,
    pub historical_factory: Option<
        rustok_outbox_ports::SharedOutboxHistoricalFactory<
            DatabaseConnection,
            IggyTransportHandle,
            rustok_core::events::EventBus,
            dyn EventTransport,
            watch::Receiver<bool>,
        >,
    >,
    pub retention: &'a OutboxRetentionSettings,
    pub connector: IggyConnectorSettingsContext<'a>,
    pub journal: Option<&'a IggyJournalSettings>,
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimePreparationError {
    #[error("server shutdown started during event runtime initialization")]
    Stopped,
    #[error("{0}")]
    Configuration(String),
    #[error(transparent)]
    Core(#[from] rustok_core::Error),
    #[error("{primary}; unpublished delivery graph cleanup incomplete: {cleanup}")]
    Cleanup {
        primary: Box<Self>,
        cleanup: IggyTransportOpenError,
    },
    #[error(transparent)]
    Connector(#[from] IggyTransportOpenError),
}

impl RuntimePreparationError {
    /// Independent cleanup evidence must reach host shutdown supervision.
    pub fn cleanup_failure(&self) -> Option<&'static str> {
        let error = match self {
            Self::Cleanup { cleanup, .. } | Self::Connector(cleanup) => cleanup,
            _ => return None,
        };
        match error {
            IggyTransportOpenError::Open(_) => None,
            IggyTransportOpenError::CleanupFailed(_)
            | IggyTransportOpenError::InitializationCleanupFailed { .. } => {
                Some("event_startup_cleanup_failed")
            }
            IggyTransportOpenError::CleanupTimedOut
            | IggyTransportOpenError::InitializationCleanupTimedOut { .. } => {
                Some("event_startup_cleanup_timeout")
            }
        }
    }
}

type Result<T> = std::result::Result<T, RuntimePreparationError>;

fn configuration(error: impl std::fmt::Display) -> RuntimePreparationError {
    RuntimePreparationError::Configuration(error.to_string())
}

async fn cancellable<F: Future>(stop: &watch::Receiver<bool>, operation: F) -> Result<F::Output> {
    let mut stopping = stop.clone();
    if !may_admit_next_worker_operation(&stopping) {
        return Err(RuntimePreparationError::Stopped);
    }
    tokio::select! {
        biased;
        _ = stopping.changed() => Err(RuntimePreparationError::Stopped),
        result = operation => {
            if may_admit_next_worker_operation(&stopping) {
                Ok(result)
            } else {
                Err(RuntimePreparationError::Stopped)
            }
        }
    }
}

fn check_stop(stop: &watch::Receiver<bool>) -> Result<()> {
    if may_admit_next_worker_operation(stop) {
        Ok(())
    } else {
        Err(RuntimePreparationError::Stopped)
    }
}

async fn compensate(
    primary: RuntimePreparationError,
    close: impl Future<Output = rustok_core::Result<()>>,
) -> RuntimePreparationError {
    let cleanup = match tokio::time::timeout(Duration::from_secs(5), close).await {
        Ok(Ok(())) => return primary,
        Ok(Err(error)) => IggyTransportOpenError::CleanupFailed(error),
        Err(_) => IggyTransportOpenError::CleanupTimedOut,
    };
    RuntimePreparationError::Cleanup {
        primary: Box::new(primary),
        cleanup,
    }
}

async fn open_connector(
    request: &RuntimePreparation<'_>,
    stop: &watch::Receiver<bool>,
) -> Result<Arc<IggyTransportHandle>> {
    let config = cancellable(
        stop,
        IggyConnectorSettingsService::resolved_config(&request.connector),
    )
    .await?
    .map_err(configuration)?;
    crate::open_iggy_transport_with_cleanup_evidence(config, stop)
        .await?
        .ok_or(RuntimePreparationError::Stopped)
}

/// The host supplies its own effect decorator and declared subscription
/// obligations lazily, only for the applicable route. It cannot accidentally
/// open a second broker or publish an incomplete graph.
pub async fn prepare_event_graph(
    request: RuntimePreparation<'_>,
    stop: &watch::Receiver<bool>,
    prepare_effects: impl FnOnce(DeliveryEffectContext) -> Result<DeliveryEffects>,
    required_groups: impl FnOnce(&IggyJournalSettings) -> Result<BTreeMap<String, Vec<String>>>,
) -> Result<PreparedEventGraph> {
    check_stop(stop)?;
    if !(1..=MAX_EVENT_CHANNEL_CAPACITY).contains(&request.channel_capacity) {
        return Err(configuration(format!(
            "event channel capacity must be between 1 and {MAX_EVENT_CHANNEL_CAPACITY}"
        )));
    }
    request
        .selection
        .require_profile(request.profile)
        .map_err(configuration)?;
    let graph = match request.profile {
        EventDeliveryProfile::Iggy => {
            prepare_journal(&request, stop, prepare_effects, required_groups).await?
        }
        EventDeliveryProfile::Outbox | EventDeliveryProfile::OutboxIggy => {
            prepare_sql(&request, stop, prepare_effects).await?
        }
    };
    if let Some(config) = graph
        .runtime
        .relay_config
        .as_ref()
        .filter(|_| request.background_workers)
    {
        let verification = cancellable(stop, config.verify_startup_route())
            .await
            .and_then(|result| result.map_err(configuration));
        if let Err(error) = verification {
            return Err(compensate(error, graph.abort()).await);
        }
    }
    if let Err(error) = check_stop(stop) {
        return Err(compensate(error, graph.abort()).await);
    }
    Ok(graph)
}

/// Platform worker admission is distinct from the user's authorized profile
/// command. The caller owns the transaction and must roll it back on error.
pub(crate) fn relay_admission_context() -> rustok_api::PortContext {
    rustok_api::PortContext::new(
        "platform",
        rustok_api::PortActor::service("rustok-events.relay-admission"),
        "und",
        uuid::Uuid::new_v4().to_string(),
    )
    .with_idempotency_key(format!("relay-admission:{}", uuid::Uuid::new_v4()))
    .with_deadline(Duration::from_secs(60))
}

async fn prepare_sql(
    request: &RuntimePreparation<'_>,
    stop: &watch::Receiver<bool>,
    prepare_effects: impl FnOnce(DeliveryEffectContext) -> Result<DeliveryEffects>,
) -> Result<PreparedEventGraph> {
    request
        .relay_admission
        .require_selected()
        .map_err(configuration)?;
    let factory = request
        .outbox_factory
        .as_ref()
        .ok_or_else(|| configuration("selected Outbox runtime factory unavailable"))?;
    let legacy = request.profile == EventDeliveryProfile::OutboxIggy;
    let historical_factory = if legacy {
        Some(
            request
                .historical_factory
                .as_ref()
                .ok_or_else(|| configuration("selected historical Outbox factory unavailable"))?,
        )
    } else {
        None
    };
    let transport = cancellable(stop, crate::outbox_database_transport(request.db)).await??;
    let retention =
        crate::resolve_outbox_retention(request.db, request.retention, factory.as_ref())?;
    // Execution policy admission can write durable state. Do not cancel it;
    // let it settle before respecting the stop signal.
    let txn = request.db.begin().await.map_err(configuration)?;
    if let Err(error) = request
        .relay_admission
        .admit_in_tx(&txn, &relay_admission_context())
        .await
    {
        return match txn.rollback().await {
            Ok(()) => Err(configuration(error)),
            Err(rollback) => Err(configuration(format!(
                "{error}; relay admission rollback failed: {rollback}"
            ))),
        };
    }
    txn.commit().await.map_err(configuration)?;
    check_stop(stop)?;
    let decorate = prepare_effects(DeliveryEffectContext {
        transactional_writer: None,
        historical_local_drain: legacy,
        independent_consumer_intake: false,
    })?;
    let listener_bus = MemoryTransport::with_capacity(request.channel_capacity).event_bus();
    let mut resources: Vec<RuntimeResource> = Vec::new();
    let (relay, iggy_mode, iggy_consumer_runtime) = if let Some(historical_factory) =
        historical_factory
    {
        let broker = open_connector(request, stop).await?;
        let selected = (|| {
            let identity = rustok_outbox_ports::HistoricalRouteIdentity::for_fingerprint(
                broker.admitted_route_fingerprint(),
            )?;
            let selected = historical_factory.historical_route(
                request.db,
                broker.clone(),
                listener_bus.clone(),
                decorate.clone(),
                &request.relay_admission.policy,
            )?;
            selected.validate(&identity, &request.relay_admission.policy)?;
            Ok::<_, rustok_api::PortError>(selected)
        })();
        let selected = match selected {
            Ok(selected) => selected,
            Err(error) => {
                return Err(
                    compensate(configuration(error), crate::close_iggy_transport(&broker)).await,
                );
            }
        };
        let iggy_mode = Some(broker.config().mode.clone());
        let consumer = IggyConsumerRuntime::new(broker);
        let module_delivery = crate::iggy_module_delivery_worker::IggyModuleDeliveryConfig {
            db: request.db.clone(),
            route: crate::iggy_module_delivery_worker::IggyModuleDeliveryRoute::Outbox {
                identity: selected.identity,
                delivery: selected.delivery,
            },
            listeners: listener_bus.clone(),
            decorate,
        };
        resources.push(Arc::new(module_delivery));
        (selected.relay, iggy_mode, Some(consumer))
    } else {
        if request.background_workers {
            cancellable(stop, crate::verify_local_outbox_resume(request.db))
                .await?
                .map_err(configuration)?;
        }
        let target = decorate(Arc::new(LocalEventDeliveryTransport::new(
            listener_bus.clone(),
        )));
        let relay = factory
            .local_relay(request.db, target, &request.relay_admission.policy)
            .and_then(|runtime| runtime.into_selected(&request.relay_admission.policy))
            .map_err(configuration)?;
        (relay, None, None)
    };
    Ok(PreparedEventGraph {
        runtime: EventRuntime {
            delivery_profile: request.profile,
            iggy_mode,
            iggy_consumer_runtime,
            transport,
            listener_bus,
            relay_config: Some(RelayRuntimeConfig::new(request.relay_interval, relay)),
            outbox_retention: retention,
            owner_receipt_retention: None,
            channel_capacity: request.channel_capacity,
            relay_fallback_active: false,
        },
        resources,
    })
}

async fn prepare_journal(
    request: &RuntimePreparation<'_>,
    stop: &watch::Receiver<bool>,
    prepare_effects: impl FnOnce(DeliveryEffectContext) -> Result<DeliveryEffects>,
    required_groups: impl FnOnce(&IggyJournalSettings) -> Result<BTreeMap<String, Vec<String>>>,
) -> Result<PreparedEventGraph> {
    let journal = request
        .journal
        .ok_or_else(|| configuration("iggy requires events.iggy_journal configuration"))?;
    let required_groups = required_groups(journal)?;
    let transport = crate::journal_transport(request.db, journal).map_err(configuration)?;
    let owner_receipt_retention =
        crate::resolve_owner_receipt_retention(request.db, request.retention)?;
    if request.background_workers {
        crate::verify_outbox_drain_for_iggy(request.db)
            .await
            .map_err(configuration)?;
    }
    let replication = crate::iggy_journal_replication(journal).map_err(configuration)?;
    let decorate = prepare_effects(DeliveryEffectContext {
        transactional_writer: Some(transport.clone()),
        historical_local_drain: false,
        independent_consumer_intake: true,
    })?;
    let broker = open_connector(request, stop).await?;
    let admission = crate::admit_iggy_publisher_route(
        &transport,
        &journal.publication,
        &broker,
        request.background_workers,
        &required_groups,
    )
    .await;
    if let Err(error) = admission {
        return Err(compensate(configuration(error), crate::close_iggy_transport(&broker)).await);
    }
    if let Err(error) = check_stop(stop) {
        return Err(compensate(error, crate::close_iggy_transport(&broker)).await);
    }
    let listener_bus = MemoryTransport::with_capacity(request.channel_capacity).event_bus();
    let module_delivery = crate::journal_module_delivery(
        request.db,
        broker.clone(),
        listener_bus.clone(),
        move |downstream| decorate(downstream),
    );
    let journal_publisher = IggyJournalPublisherConfig {
        transport: transport.clone(),
        replication,
        broker: broker.clone(),
    };
    let iggy_mode = Some(broker.config().mode.clone());
    let consumer = IggyConsumerRuntime::new_journal(broker, request.db.clone());
    Ok(PreparedEventGraph {
        runtime: EventRuntime {
            delivery_profile: request.profile,
            iggy_mode,
            iggy_consumer_runtime: Some(consumer),
            transport,
            listener_bus,
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention,
            channel_capacity: request.channel_capacity,
            relay_fallback_active: false,
        },
        resources: vec![Arc::new(module_delivery), Arc::new(journal_publisher)],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stopped_or_closed_admission_never_runs_preparation() {
        for closed in [false, true] {
            let (sender, receiver) = watch::channel(!closed);
            if closed {
                drop(sender);
            }
            let result: Result<()> = cancellable(&receiver, async {
                panic!("preparation executed after admission closed")
            })
            .await;
            assert!(matches!(result, Err(RuntimePreparationError::Stopped)));
        }
    }

    #[tokio::test]
    async fn withdrawn_relay_admission_rejects_before_database_or_effects() {
        let db = DatabaseConnection::default();
        let deployment = crate::IggyConfig::default();
        let retention = OutboxRetentionSettings::default();
        let selection = EventModuleSelection::default();
        let (_sender, stop) = watch::channel(false);
        let result = prepare_event_graph(
            RuntimePreparation {
                db: &db,
                profile: EventDeliveryProfile::Outbox,
                selection: &selection,
                channel_capacity: 8,
                background_workers: true,
                relay_interval: Duration::from_secs(1),
                relay_admission: RelayAdmissionBinding::new(RelayConfig::default(), None),
                outbox_factory: Some(Arc::new(rustok_outbox::NativeOutboxRuntimeFactory)),
                historical_factory: None,
                retention: &retention,
                connector: IggyConnectorSettingsContext {
                    db: &db,
                    deployment: &deployment,
                    selection: selection.clone(),
                    active_runtime: None,
                    secrets: None,
                    settings_provider: None,
                },
                journal: None,
            },
            &stop,
            |_| panic!("withdrawn admission cannot prepare effects"),
            |_| panic!("local profile cannot invoke Iggy groups"),
        )
        .await;
        assert!(
            matches!(result, Err(RuntimePreparationError::Configuration(message)) if message.contains("outbox.relay_admission_unavailable"))
        );
    }

    #[tokio::test]
    async fn withdrawn_historical_factory_rejects_before_database_or_effects() {
        let db = DatabaseConnection::default();
        let deployment = crate::IggyConfig::default();
        let retention = OutboxRetentionSettings::default();
        let selection = EventModuleSelection::from_slugs(["iggy_connector"]);
        let (_sender, stop) = watch::channel(false);
        let result = prepare_event_graph(
            RuntimePreparation {
                db: &db,
                profile: EventDeliveryProfile::OutboxIggy,
                selection: &selection,
                channel_capacity: 8,
                background_workers: true,
                relay_interval: Duration::from_secs(1),
                relay_admission: RelayAdmissionBinding::new(
                    RelayConfig::default(),
                    Some(Arc::new(rustok_outbox::OutboxRelayAdmission)),
                ),
                outbox_factory: Some(Arc::new(rustok_outbox::NativeOutboxRuntimeFactory)),
                historical_factory: None,
                retention: &retention,
                connector: IggyConnectorSettingsContext {
                    db: &db,
                    deployment: &deployment,
                    selection: selection.clone(),
                    active_runtime: None,
                    secrets: None,
                    settings_provider: None,
                },
                journal: None,
            },
            &stop,
            |_| panic!("withdrawn historical factory cannot prepare effects"),
            |_| panic!("local profile cannot invoke Iggy groups"),
        )
        .await;
        assert!(
            matches!(result, Err(RuntimePreparationError::Configuration(message)) if message.contains("selected historical Outbox factory unavailable"))
        );
    }

    #[tokio::test]
    async fn uninstalled_broker_graph_never_opens_resources() {
        let db = DatabaseConnection::default();
        let deployment = crate::IggyConfig::default();
        let retention = OutboxRetentionSettings::default();
        let selection = EventModuleSelection::default();
        let (_sender, stop) = watch::channel(false);
        for profile in [EventDeliveryProfile::Iggy, EventDeliveryProfile::OutboxIggy] {
            let result = prepare_event_graph(
                RuntimePreparation {
                    db: &db,
                    profile,
                    selection: &selection,
                    channel_capacity: 8,
                    background_workers: true,
                    relay_interval: Duration::from_secs(1),
                    relay_admission: RelayAdmissionBinding::new(RelayConfig::default(), None),
                    outbox_factory: Some(Arc::new(rustok_outbox::NativeOutboxRuntimeFactory)),
                    historical_factory: None,
                    retention: &retention,
                    connector: IggyConnectorSettingsContext {
                        db: &db,
                        deployment: &deployment,
                        selection: selection.clone(),
                        active_runtime: None,
                        secrets: None,
                        settings_provider: None,
                    },
                    journal: None,
                },
                &stop,
                |_| panic!("missing connector must not prepare effects"),
                |_| panic!("missing connector must not admit subscription groups"),
            )
            .await;
            assert!(
                matches!(result, Err(RuntimePreparationError::Configuration(message)) if message.contains("not installed"))
            );
        }
    }

    #[tokio::test]
    async fn invalid_channel_capacity_is_rejected_before_route_admission() {
        let db = DatabaseConnection::default();
        let deployment = crate::IggyConfig::default();
        let retention = OutboxRetentionSettings::default();
        let (_sender, stop) = watch::channel(false);
        for profile in [
            EventDeliveryProfile::Outbox,
            EventDeliveryProfile::Iggy,
            EventDeliveryProfile::OutboxIggy,
        ] {
            for channel_capacity in [0, MAX_EVENT_CHANNEL_CAPACITY + 1] {
                let result = prepare_event_graph(
                    RuntimePreparation {
                        db: &db,
                        profile,
                        selection: &EventModuleSelection::default(),
                        channel_capacity,
                        background_workers: true,
                        relay_interval: Duration::from_secs(1),
                        relay_admission: RelayAdmissionBinding::new(RelayConfig::default(), None),
                        outbox_factory: Some(Arc::new(rustok_outbox::NativeOutboxRuntimeFactory)),
                        historical_factory: None,
                        retention: &retention,
                        connector: IggyConnectorSettingsContext {
                            db: &db,
                            deployment: &deployment,
                            selection: EventModuleSelection::default(),
                            active_runtime: None,
                            secrets: None,
                            settings_provider: None,
                        },
                        journal: None,
                    },
                    &stop,
                    |_| panic!("invalid capacity must not prepare effects"),
                    |_| panic!("invalid capacity must not admit journal subscriptions"),
                )
                .await;
                assert!(
                    matches!(result, Err(RuntimePreparationError::Configuration(message)) if message.contains("event channel capacity"))
                );
            }
        }
    }

    struct SubstitutedAdmission;
    #[async_trait::async_trait]
    impl rustok_outbox_ports::OutboxRelayAdmissionPort for SubstitutedAdmission {
        type Transaction = DatabaseTransaction;
        async fn admit_in_tx(
            &self,
            txn: &Self::Transaction,
            context: &rustok_api::PortContext,
            policy: &RelayConfig,
        ) -> std::result::Result<rustok_outbox_ports::RelayAdmissionEvidence, rustok_api::PortError>
        {
            let mut evidence = rustok_outbox_ports::OutboxRelayAdmissionPort::admit_in_tx(
                &rustok_outbox::OutboxRelayAdmission,
                txn,
                context,
                policy,
            )
            .await?;
            evidence.policy.worker_id = "foreign-worker".into();
            Ok(evidence)
        }
    }

    #[tokio::test]
    async fn substituted_relay_admission_rolls_back_before_preparing_effects() {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        use sea_orm_migration::{MigrationTrait, SchemaManager};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        rustok_outbox::SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let deployment = crate::IggyConfig::default();
        let retention = OutboxRetentionSettings::default();
        let selection = EventModuleSelection::default();
        let (_sender, stop) = watch::channel(false);
        let result = prepare_event_graph(
            RuntimePreparation {
                db: &db,
                profile: EventDeliveryProfile::Outbox,
                selection: &selection,
                channel_capacity: 8,
                background_workers: false,
                relay_interval: Duration::from_secs(1),
                relay_admission: RelayAdmissionBinding::new(
                    RelayConfig::default(),
                    Some(Arc::new(SubstitutedAdmission)),
                ),
                outbox_factory: Some(Arc::new(rustok_outbox::NativeOutboxRuntimeFactory)),
                historical_factory: None,
                retention: &retention,
                connector: IggyConnectorSettingsContext {
                    db: &db,
                    deployment: &deployment,
                    selection: selection.clone(),
                    active_runtime: None,
                    secrets: None,
                    settings_provider: None,
                },
                journal: None,
            },
            &stop,
            |_| panic!("foreign admission cannot prepare effects"),
            |_| panic!("local profile cannot invoke Iggy groups"),
        )
        .await;
        assert!(
            matches!(result, Err(RuntimePreparationError::Configuration(message)) if message.contains("outbox.relay_admission_mismatch"))
        );
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT claim_ttl_ms FROM outbox_execution_policy WHERE id = 1",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<Option<i64>>("", "claim_ttl_ms").unwrap(),
            None
        );
    }

    struct ForeignLocalFactory;
    impl rustok_outbox_ports::OutboxRuntimeFactory for ForeignLocalFactory {
        type Database = DatabaseConnection;
        type Target = dyn EventTransport;
        fn local_relay(
            &self,
            db: &Self::Database,
            target: Arc<Self::Target>,
            policy: &RelayConfig,
        ) -> std::result::Result<rustok_outbox_ports::LocalRelayRuntime, rustok_api::PortError>
        {
            let mut selected = rustok_outbox_ports::OutboxRuntimeFactory::local_relay(
                &rustok_outbox::NativeOutboxRuntimeFactory,
                db,
                target,
                policy,
            )?;
            selected.route = "foreign-route".into();
            Ok(selected)
        }
        fn retention(
            &self,
            db: &Self::Database,
            policy: rustok_outbox_ports::OutboxRetentionConfig,
        ) -> std::result::Result<
            rustok_outbox_ports::SharedOutboxRetentionPort,
            rustok_api::PortError,
        > {
            rustok_outbox_ports::OutboxRuntimeFactory::retention(
                &rustok_outbox::NativeOutboxRuntimeFactory,
                db,
                policy,
            )
        }
    }

    #[tokio::test]
    async fn local_factory_withdrawal_and_substitution_refuse_graph_publication() {
        use sea_orm_migration::{MigrationTrait, SchemaManager};
        for foreign in [false, true] {
            let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
            if foreign {
                rustok_outbox::SysEventsMigration
                    .up(&SchemaManager::new(&db))
                    .await
                    .unwrap();
            }
            let deployment = crate::IggyConfig::default();
            let retention = OutboxRetentionSettings::default();
            let selection = EventModuleSelection::default();
            let (_sender, stop) = watch::channel(false);
            let result = prepare_event_graph(
                RuntimePreparation {
                    db: &db,
                    profile: EventDeliveryProfile::Outbox,
                    selection: &selection,
                    channel_capacity: 8,
                    background_workers: false,
                    relay_interval: Duration::from_secs(1),
                    relay_admission: RelayAdmissionBinding::new(
                        RelayConfig::default(),
                        Some(Arc::new(rustok_outbox::OutboxRelayAdmission)),
                    ),
                    outbox_factory: foreign.then(|| {
                        Arc::new(ForeignLocalFactory)
                            as rustok_outbox_ports::SharedOutboxRuntimeFactory<
                                DatabaseConnection,
                                dyn EventTransport,
                            >
                    }),
                    historical_factory: None,
                    retention: &retention,
                    connector: IggyConnectorSettingsContext {
                        db: &db,
                        deployment: &deployment,
                        selection: selection.clone(),
                        active_runtime: None,
                        secrets: None,
                        settings_provider: None,
                    },
                    journal: None,
                },
                &stop,
                |_| {
                    assert!(foreign, "withdrawn factory must not prepare effects");
                    Ok(Arc::new(|downstream| downstream))
                },
                |_| panic!("local delivery must not invoke Iggy groups"),
            )
            .await;
            let expected = if foreign {
                "outbox.local_relay_mismatch"
            } else {
                "selected Outbox runtime factory unavailable"
            };
            assert!(
                matches!(result, Err(RuntimePreparationError::Configuration(message)) if message.contains(expected))
            );
        }
    }

    #[tokio::test]
    async fn local_graph_never_reads_connector_configuration_or_journal_obligations() {
        use rustok_core::events::ReliabilityLevel;
        use sea_orm_migration::{MigrationTrait, SchemaManager};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        // Only SQL event schema exists. Connector settings cannot be resolved
        // here, so accidental broker preparation would fail this test.
        rustok_outbox::SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let deployment = crate::IggyConfig::default();
        let retention = OutboxRetentionSettings::default();
        let (_sender, stop) = watch::channel(false);
        let graph = prepare_event_graph(
            RuntimePreparation {
                db: &db,
                profile: EventDeliveryProfile::Outbox,
                selection: &EventModuleSelection::default(),
                channel_capacity: 8,
                background_workers: false,
                relay_interval: Duration::from_secs(1),
                relay_admission: RelayAdmissionBinding::new(
                    RelayConfig::default(),
                    Some(Arc::new(rustok_outbox::OutboxRelayAdmission)),
                ),
                outbox_factory: Some(Arc::new(rustok_outbox::NativeOutboxRuntimeFactory)),
                historical_factory: None,
                retention: &retention,
                connector: IggyConnectorSettingsContext {
                    db: &db,
                    deployment: &deployment,
                    selection: EventModuleSelection::default(),
                    active_runtime: None,
                    secrets: None,
                    settings_provider: None,
                },
                journal: None,
            },
            &stop,
            |requirements| {
                assert!(requirements.transactional_writer.is_none());
                assert!(!requirements.historical_local_drain);
                assert!(!requirements.independent_consumer_intake);
                Ok(Arc::new(|downstream| downstream))
            },
            |_| panic!("local delivery must not resolve journal subscriptions"),
        )
        .await
        .unwrap();
        assert_eq!(
            graph.runtime.transport.reliability_level(),
            ReliabilityLevel::Outbox
        );
        assert!(graph.runtime.relay_config.is_some());
        assert!(graph.runtime.iggy_consumer_runtime.is_none());
        assert!(graph.resources.is_empty());
        graph.abort().await.unwrap();
    }

    #[tokio::test]
    async fn compensation_retains_primary_error_and_failed_close() {
        let primary = configuration("route refused");
        let result = compensate(primary, async {
            Err(rustok_core::Error::External("close refused".into()))
        })
        .await;
        assert_eq!(
            result.cleanup_failure(),
            Some("event_startup_cleanup_failed")
        );
        assert!(result.to_string().contains("route refused"));
        assert!(result.to_string().contains("close refused"));
    }
}
