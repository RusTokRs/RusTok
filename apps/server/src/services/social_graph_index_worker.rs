use std::env;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rustok_core::ModuleRuntimeExtensions;
use rustok_events_module::{
    ConsumerLoopExit, ConsumerOpenError, ConsumerRetryPolicy, ContractConsumer,
    ContractDecodeFailure, ContractDelivery, ContractEventDelivery, DEFAULT_CONSUMER_IDLE_POLL_MS,
    NeutralPoisonError, NeutralPoisonPolicy, consumer_idle_poll, establish_neutral_poison_result,
    finish_iggy_consumer, lookup_neutral_poison_receipt,
};
use rustok_iggy_connector::migrations::ConsumerPoisonReceiptStore;
use rustok_iggy_connector_ports::{
    ConsumerPoisonReceiptPort, ConsumerPoisonReceiptState, SharedConsumerPoisonReceiptPort,
};
use rustok_index_ports::MutationApplyOutcome;
use rustok_social_graph::index_consumer::{
    SOCIAL_GRAPH_INDEX_DLQ_RECEIPT_RECOVERED_CODE, SOCIAL_GRAPH_INDEX_TOPIC,
    SocialGraphIndexConsumer, SocialGraphIndexConsumerError, SocialGraphIndexDlqPublishOutcome,
    SocialGraphIndexProcessOutcome, SocialGraphIndexProjectionFactory,
};
use rustok_telemetry::runtime_consumer_metrics;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::services::app_lifecycle::DirectWorkerRegistrationLock;
use crate::services::event_transport_factory::EventRuntime;
use crate::services::server_runtime_context::published_worker_running;
use crate::services::server_runtime_context::{
    ServerRuntimeContext, ServerRuntimeStartReservation,
};
use crate::services::stop_handle::{
    StopHandle, may_admit_next_worker_operation, wait_for_worker_retry_or_stop,
};
use rustok_events_module::ContractConsumerSource;

use rustok_social_graph::module::{
    SOCIAL_GRAPH_INDEX_CONSUMER, SOCIAL_GRAPH_INDEX_CONSUMER_ENABLED_ENV as ENABLE_ENV,
};
const IDLE_POLL_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_CONSUMER_IDLE_POLL_MS";
const METRICS_CONSUMER: &str = "social_graph_index";
const STAGE_STARTUP: &str = "startup";
const STAGE_RECEIVE: &str = "receive";
const STAGE_PROJECTION: &str = "projection";
const STAGE_DLQ_PUBLISH: &str = "dlq_publish";
const STAGE_POISON_RECEIPT: &str = "poison_receipt";
const STAGE_ACKNOWLEDGEMENT: &str = "acknowledgement";
static SOCIAL_GRAPH_INDEX_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct SocialGraphIndexWorkerConfig {
    retry: ConsumerRetryPolicy,
    idle_poll: Duration,
    dlq_enabled: bool,
}

impl SocialGraphIndexWorkerConfig {
    fn from_context(ctx: &ServerRuntimeContext) -> Result<Self> {
        let settings = ctx.settings();
        let retry = ConsumerRetryPolicy::new(
            &settings.events.relay_retry_policy,
            Some(&settings.events.dlq),
        )
        .map_err(|error| Error::Message(format!("Social Graph Index: {error}")))?;
        let idle_poll_ms = optional_u64_env(IDLE_POLL_ENV, DEFAULT_CONSUMER_IDLE_POLL_MS)?;
        let idle_poll = consumer_idle_poll(IDLE_POLL_ENV, idle_poll_ms)
            .map_err(|error| Error::Message(error.to_string()))?;

        Ok(Self {
            retry,
            idle_poll,
            dlq_enabled: settings.events.dlq.enabled,
        })
    }
}

// Exclusive process-local consumer admission, including asynchronous open.
struct SocialGraphIndexStartupReservation;

pub struct SocialGraphIndexWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<rustok_core::Result<()>>,
}

impl SocialGraphIndexWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub(crate) fn into_task(self) -> JoinHandle<rustok_core::Result<()>> {
        self._handle
    }

    pub fn is_ready(&self) -> bool {
        !self.is_finished()
    }
}

pub fn social_graph_index_consumer_enabled() -> Result<bool> {
    rustok_events_module::persistent_consumer_enabled(SOCIAL_GRAPH_INDEX_CONSUMER)
        .map_err(Error::from)
}

fn selected_projection_factory(
    ctx: &ServerRuntimeContext,
) -> Result<SocialGraphIndexProjectionFactory> {
    ctx.shared_get::<Arc<ModuleRuntimeExtensions>>()
        .and_then(|extensions| {
            extensions
                .get::<SocialGraphIndexProjectionFactory>()
                .copied()
        })
        .ok_or_else(|| Error::Message("Selected Index mutation projection is unavailable".into()))
}

pub async fn start_social_graph_index_worker_if_enabled(ctx: &ServerRuntimeContext) -> Result<()> {
    if !ctx.settings().runtime.runs_background_workers() {
        return Ok(());
    }
    if published_worker_running::<SocialGraphIndexWorkerHandle>(
        ctx,
        "Social Graph Index consumer",
        SocialGraphIndexWorkerHandle::is_finished,
    )? {
        return Ok(());
    }
    if !social_graph_index_consumer_enabled()? {
        tracing::info!(
            env = ENABLE_ENV,
            "Social Graph Index consumer disabled by default-off runtime flag"
        );
        return Ok(());
    }

    if let Err(_error) = runtime_consumer_metrics::ensure_registered() {
        tracing::debug!(
            error_code = "runtime_consumer_metrics_unavailable",
            worker = METRICS_CONSUMER,
            "Runtime consumer metrics are unavailable; continuing without registration"
        );
    }

    ctx.require_worker_owner("social_graph", "Social Graph Index consumer")?;
    ctx.require_runtime_worker::<SocialGraphIndexWorkerHandle>();

    let event_runtime = ctx
        .shared_get::<Arc<EventRuntime>>()
        .ok_or_else(|| Error::Message("EventRuntime is unavailable".to_string()))?;
    let source = event_runtime
        .contract_consumer_source()
        .map_err(|error| Error::Message(format!("{ENABLE_ENV}=true: {error}")))?;
    let stop = StopHandle::ensure(ctx);
    if stop.is_stopping() {
        return Err(Error::Message(
            "Social Graph Index consumer cannot start during server shutdown".to_string(),
        ));
    }
    let Some(reservation) =
        ServerRuntimeStartReservation::try_claim(ctx, SocialGraphIndexStartupReservation)
    else {
        // Another caller is still preparing this worker; a successful return
        // would falsely tell bootstrap it is running if that starter fails.
        if published_worker_running::<SocialGraphIndexWorkerHandle>(
            ctx,
            "Social Graph Index consumer",
            SocialGraphIndexWorkerHandle::is_finished,
        )? {
            return Ok(());
        }
        return Err(Error::Message(
            "Social Graph Index worker startup is already in progress; retry".to_string(),
        ));
    };
    if published_worker_running::<SocialGraphIndexWorkerHandle>(
        ctx,
        "Social Graph Index consumer",
        SocialGraphIndexWorkerHandle::is_finished,
    )? {
        return Ok(());
    }
    let config = SocialGraphIndexWorkerConfig::from_context(ctx)?;
    let projection_factory = selected_projection_factory(ctx)?;
    // Every replica admits the same Events route before owner retention
    // preparation and cursor opening.
    let route = event_runtime
        .verified_contract_consumer_route()
        .await
        .map_err(|error| {
            Error::Message(format!(
                "Social Graph Index route observation failed: {error}"
            ))
        })?;
    if stop.is_stopping() {
        return Err(Error::Message(
            "Social Graph Index route admission interrupted by shutdown".into(),
        ));
    }
    let source_fence = ctx
        .shared_get::<rustok_iggy_connector_ports::SharedConsumerPoisonSourceFencePort<
            sea_orm::DatabaseTransaction,
        >>()
        .ok_or_else(|| Error::Message("Selected Iggy owner source fence is unavailable".into()))?;
    let neutral_group = ctx.shared_get::<rustok_iggy_connector_ports::SharedNeutralGroupReceiptPort<sea_orm::DatabaseTransaction>>()
        .ok_or_else(|| Error::Message("Selected Iggy neutral group receipt authority is unavailable".into()))?;
    let preparation = if source == ContractConsumerSource::Journal {
        SocialGraphIndexConsumer::prepare_admitted_standalone(
            ctx.db_clone(),
            &route,
            projection_factory,
            source_fence,
            neutral_group,
        )
        .await
    } else {
        // Historical Outbox retention owns the original logical group.
        // Never redirect this profile to a standalone successor.
        match SocialGraphIndexConsumer::bind_physical_source_route(
            ctx.db_clone(),
            &route,
            neutral_group.clone(),
        )
        .await
        {
            Ok(generation) => {
                if stop.is_stopping() {
                    return Err(Error::Message(
                        "Social Graph Index startup interrupted by shutdown".into(),
                    ));
                }
                SocialGraphIndexConsumer::prepare(
                    ctx.db_clone(),
                    projection_factory,
                    source_fence,
                    neutral_group,
                )
                .await
                .map(|preparation| (preparation, generation))
            }
            Err(error) => Err(error),
        }
    };
    let (preparation, admission_generation) = match preparation {
        Ok(admitted) => admitted,
        Err(error) => {
            runtime_consumer_metrics::record_failure(
                METRICS_CONSUMER,
                STAGE_STARTUP,
                error.stable_code(),
            );
            return Err(Error::Message(format!(
                "Social Graph Index route admission or preparation failed [{}]",
                error.stable_code()
            )));
        }
    };
    if stop.is_stopping() {
        return Err(Error::Message(
            "Social Graph Index startup interrupted by shutdown".into(),
        ));
    }
    let consumer = preparation.into_consumer();
    if let Err(error) = consumer
        .check_physical_source_admission(&route, admission_generation)
        .await
    {
        runtime_consumer_metrics::record_failure(
            METRICS_CONSUMER,
            STAGE_STARTUP,
            error.stable_code(),
        );
        return Err(Error::Message(format!(
            "Social Graph Index admission lost during preparation [{}]",
            error.stable_code(),
        )));
    }
    let cursor = event_runtime
        .open_contract_consumer(
            consumer.physical_group(),
            SOCIAL_GRAPH_INDEX_TOPIC,
            &stop.subscribe(),
        )
        .await;
    let group = match cursor {
        Ok(Some(group)) => group,
        Ok(None) => {
            return Err(Error::Message(
                "Social Graph Index startup interrupted by server shutdown".into(),
            ));
        }
        Err(error) => {
            let error = match error {
                ConsumerOpenError::Open(error) => error,
                ConsumerOpenError::Close(error) => {
                    crate::services::app_lifecycle::record_runtime_shutdown_failure(
                        ctx,
                        "Social Graph Index consumer",
                    );
                    error
                }
            };
            let error = SocialGraphIndexConsumerError::Transport(error.to_string());
            runtime_consumer_metrics::record_failure(
                METRICS_CONSUMER,
                STAGE_STARTUP,
                error.stable_code(),
            );
            return Err(Error::Message(format!(
                "Social Graph Index consumer startup failed [{}]",
                error.stable_code()
            )));
        }
    };
    if let Err(error) = consumer
        .check_physical_source_admission(&route, admission_generation)
        .await
    {
        runtime_consumer_metrics::record_failure(
            METRICS_CONSUMER,
            STAGE_STARTUP,
            error.stable_code(),
        );
        if let Err(close_error) = group.shutdown().await {
            crate::services::app_lifecycle::record_runtime_shutdown_failure(
                ctx,
                "Social Graph Index consumer",
            );
            tracing::error!(worker = METRICS_CONSUMER, error = %close_error,
                "Failed to close cursor after losing route admission");
        }
        return Err(Error::Message(format!(
            "Social Graph Index admission lost while opening cursor [{}]",
            error.stable_code(),
        )));
    }
    let group = Arc::new(group);
    let poison_receipts: SharedConsumerPoisonReceiptPort = Arc::new(
        ConsumerPoisonReceiptStore::new(ctx.db_clone())
            .with_claim_guard(consumer.neutral_poison_claim_guard()),
    );
    let poison_publisher_id = Uuid::new_v4();

    // The startup reservation excludes competing initializers; this short
    // registration gate excludes shutdown taking the handle between the final
    // stop check and publication. No async setup is performed under the gate.
    let registration = DirectWorkerRegistrationLock::ensure(ctx);
    {
        let _registration_guard = registration
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !stop.is_stopping() {
            let stop_rx = stop.subscribe();
            let instance_id =
                SOCIAL_GRAPH_INDEX_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
            runtime_consumer_metrics::record_worker_start(METRICS_CONSUMER);
            tracing::info!(
                worker = METRICS_CONSUMER,
                instance_id,
                consumer_group = consumer.physical_group(),
                dlq_enabled = config.dlq_enabled,
                max_attempts = config.retry.max_attempts(),
                "Starting Social Graph Index consumer worker"
            );
            ctx.shared_insert(SocialGraphIndexWorkerHandle {
                instance_id,
                _handle: tokio::spawn(social_graph_index_worker_loop(
                    consumer,
                    group,
                    poison_receipts,
                    poison_publisher_id,
                    config,
                    stop_rx,
                    route,
                    admission_generation,
                )),
            });
            reservation.commit();
            return Ok(());
        }
    }
    if let Err(error) = finish_iggy_consumer(
        "Social Graph Index consumer",
        ConsumerLoopExit::Stopped,
        group.shutdown(),
    )
    .await
    {
        crate::services::app_lifecycle::record_runtime_shutdown_failure(
            ctx,
            "Social Graph Index consumer",
        );
        return Err(Error::Message(error.to_string()));
    }
    Err(Error::Message(
        "Social Graph Index startup interrupted by server shutdown".to_string(),
    ))
}

#[allow(clippy::too_many_arguments)]
async fn social_graph_index_worker_loop(
    consumer: SocialGraphIndexConsumer,
    group: Arc<ContractConsumer>,
    poison_receipts: SharedConsumerPoisonReceiptPort,
    poison_publisher_id: Uuid,
    config: SocialGraphIndexWorkerConfig,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
    route: String,
    admission_generation: i64,
) -> rustok_core::Result<()> {
    let exit = loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            record_worker_termination("shutdown");
            tracing::info!(worker = METRICS_CONSUMER, "Worker received shutdown signal");
            break ConsumerLoopExit::Stopped;
        }

        if let Err(error) = consumer
            .check_physical_source_admission(&route, admission_generation)
            .await
        {
            record_route_admission_failure(&error);
            break ConsumerLoopExit::Failed("social_graph_index_route_admission_closed");
        }
        let Some(received) = rustok_events_module::receive_delivery_until_stop(
            &mut stop_rx,
            group.receive_delivery(),
        )
        .await
        else {
            record_worker_termination("shutdown");
            tracing::info!(
                worker = METRICS_CONSUMER,
                "Worker stopped before admitting the next broker delivery"
            );
            break ConsumerLoopExit::Stopped;
        };

        // A pause may have committed while the broker poll was outstanding.
        // A delivery admitted by this check may settle to completion; pause
        // is not an assertion that all in-flight work has drained.
        if matches!(&received, Ok(Some(_)))
            && let Err(error) = consumer
                .check_physical_source_admission(&route, admission_generation)
                .await
        {
            record_route_admission_failure(&error);
            break ConsumerLoopExit::Failed("social_graph_index_route_admission_closed");
        }
        match received {
            Ok(Some(ContractDelivery::Event(consumed))) => {
                if let Err(exit) = handle_event_delivery(
                    &consumer,
                    &group,
                    poison_receipts.as_ref(),
                    poison_publisher_id,
                    &config,
                    &mut stop_rx,
                    consumed,
                )
                .await
                {
                    break exit;
                }
            }
            Ok(Some(ContractDelivery::DecodeFailure(failure))) => {
                if let Err(exit) = handle_decode_failure(
                    &consumer,
                    &group,
                    poison_receipts.as_ref(),
                    poison_publisher_id,
                    &config,
                    &mut stop_rx,
                    *failure,
                )
                .await
                {
                    break exit;
                }
            }
            Ok(None) => {
                if wait_for_worker_retry_or_stop(config.idle_poll, &mut stop_rx).await {
                    record_worker_termination("shutdown");
                    break ConsumerLoopExit::Stopped;
                }
            }
            Err(_error) => {
                let error_code = "social_graph.index.transport_unavailable";
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_RECEIVE,
                    error_code,
                );
                record_worker_termination("receive_failure");
                tracing::error!(
                    worker = METRICS_CONSUMER,
                    error_code,
                    "Social Graph Index broker receive failed; persistent cursor remains uncommitted"
                );
                break ConsumerLoopExit::Failed("social_graph_index_receive_failed");
            }
        }
    };
    finish_iggy_consumer("Social Graph Index", exit, group.shutdown()).await
}

fn record_route_admission_failure(error: &SocialGraphIndexConsumerError) {
    runtime_consumer_metrics::record_failure(METRICS_CONSUMER, STAGE_RECEIVE, error.stable_code());
    record_worker_termination("route_admission_closed");
    tracing::warn!(
        worker = METRICS_CONSUMER,
        error_code = error.stable_code(),
        "Social Graph Index route admission lost; closing cursor without admitting another delivery"
    );
}

#[allow(clippy::too_many_arguments)]
async fn handle_event_delivery(
    consumer: &SocialGraphIndexConsumer,
    group: &Arc<ContractConsumer>,
    poison_receipts: &dyn ConsumerPoisonReceiptPort,
    poison_publisher_id: Uuid,
    config: &SocialGraphIndexWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    consumed: ContractEventDelivery,
) -> std::result::Result<(), ConsumerLoopExit> {
    let delivery_started = Instant::now();
    runtime_consumer_metrics::begin_delivery(METRICS_CONSUMER, consumed.offset());
    match process_delivery(
        consumer,
        group,
        poison_receipts,
        poison_publisher_id,
        config,
        stop_rx,
        &consumed,
    )
    .await
    {
        Ok(DeliveryCompletion::Completed(outcome)) => {
            let outcome_label = process_outcome_label(&outcome);
            runtime_consumer_metrics::complete_delivery(
                METRICS_CONSUMER,
                outcome_label,
                delivery_started.elapsed(),
                consumed.offset(),
            );
            tracing::debug!(
                worker = METRICS_CONSUMER,
                event_id = %consumed.envelope().id(),
                outcome = ?outcome,
                "Social Graph Index delivery completed"
            );
            Ok(())
        }
        Ok(DeliveryCompletion::Stopped) => {
            record_worker_termination("shutdown_in_flight");
            tracing::info!(
                worker = METRICS_CONSUMER,
                event_id = %consumed.envelope().id(),
                "Worker stopped with broker offset uncommitted"
            );
            Err(ConsumerLoopExit::Stopped)
        }
        Err(_error) => {
            record_worker_termination("delivery_failure");
            tracing::error!(
                worker = METRICS_CONSUMER,
                event_id = %consumed.envelope().id(),
                error_code = "social_graph_index_delivery_failed",
                "Social Graph Index worker terminated with broker offset uncommitted"
            );
            Err(ConsumerLoopExit::Failed(
                "social_graph_index_delivery_failed",
            ))
        }
    }
}

async fn handle_decode_failure(
    consumer: &SocialGraphIndexConsumer,
    group: &Arc<ContractConsumer>,
    poison_receipts: &dyn ConsumerPoisonReceiptPort,
    poison_publisher_id: Uuid,
    config: &SocialGraphIndexWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    failure: ContractDecodeFailure,
) -> std::result::Result<(), ConsumerLoopExit> {
    let delivery_started = Instant::now();
    runtime_consumer_metrics::begin_delivery(METRICS_CONSUMER, Some(failure.offset()));
    match process_decode_failure(
        consumer,
        group,
        poison_receipts,
        poison_publisher_id,
        config,
        stop_rx,
        &failure,
    )
    .await
    {
        Ok(RawPoisonCompletion::Completed { recovered }) => {
            runtime_consumer_metrics::complete_delivery(
                METRICS_CONSUMER,
                if recovered {
                    "decode_dead_letter_recovered"
                } else {
                    "decode_dead_lettered"
                },
                delivery_started.elapsed(),
                Some(failure.offset()),
            );
            tracing::warn!(
                worker = METRICS_CONSUMER,
                error_code = failure.stable_error_code(),
                recovered,
                "Undecodable Social Graph Index delivery reached a durable poison result and was acknowledged"
            );
            Ok(())
        }
        Ok(RawPoisonCompletion::ProjectionRecovered) => {
            runtime_consumer_metrics::complete_delivery(
                METRICS_CONSUMER,
                "decode_projection_recovered",
                delivery_started.elapsed(),
                Some(failure.offset()),
            );
            tracing::info!(
                worker = METRICS_CONSUMER,
                error_code = failure.stable_error_code(),
                "Undecodable Social Graph Index delivery recovered a committed projection and was acknowledged"
            );
            Ok(())
        }
        Ok(RawPoisonCompletion::Stopped) => {
            record_worker_termination("shutdown_in_flight");
            tracing::info!(
                worker = METRICS_CONSUMER,
                error_code = failure.stable_error_code(),
                "Worker stopped with undecodable broker offset uncommitted"
            );
            Err(ConsumerLoopExit::Stopped)
        }
        Err(_error) => {
            record_worker_termination("decode_failure_terminalization_failed");
            tracing::error!(
                worker = METRICS_CONSUMER,
                error_code = failure.stable_error_code(),
                failure_code = "social_graph_index_decode_terminalization_failed",
                "Social Graph Index worker terminated with undecodable broker offset uncommitted"
            );
            Err(ConsumerLoopExit::Failed(
                "social_graph_index_decode_terminalization_failed",
            ))
        }
    }
}

fn record_worker_termination(reason: &'static str) {
    runtime_consumer_metrics::record_worker_termination(METRICS_CONSUMER, reason);
}

#[derive(Debug)]
enum DeliveryCompletion {
    Completed(SocialGraphIndexProcessOutcome),
    Stopped,
}

#[derive(Debug)]
enum DlqPublishCompletion {
    Published(SocialGraphIndexDlqPublishOutcome),
    Stopped,
}

#[derive(Debug)]
enum RawPoisonCompletion {
    Completed { recovered: bool },
    ProjectionRecovered,
    Stopped,
}

#[allow(clippy::too_many_arguments)]
async fn process_delivery(
    consumer: &SocialGraphIndexConsumer,
    group: &Arc<ContractConsumer>,
    poison_receipts: &dyn ConsumerPoisonReceiptPort,
    poison_publisher_id: Uuid,
    config: &SocialGraphIndexWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    consumed: &ContractEventDelivery,
) -> std::result::Result<DeliveryCompletion, String> {
    // A schema/decoder upgrade must not turn an existing neutral poison
    // decision into a new Index mutation or a second owner DLQ publication.
    let policy = neutral_policy(config);
    let identity = group
        .neutral_event_identity(consumed)
        .map_err(|error| format!("neutral poison identity rejected [{error:?}]"))?;
    let existing =
        match lookup_neutral_poison_receipt(poison_receipts, &identity, policy, stop_rx).await {
            Ok(receipt) => receipt,
            Err(NeutralPoisonError::Stopped) => return Ok(DeliveryCompletion::Stopped),
            Err(error) => return Err(format!("neutral poison recovery lookup failed [{error:?}]")),
        };
    if let Some(receipt) = existing {
        if let Err(error) = consumer
            .ensure_no_owner_dlq_for_neutral_event(consumed)
            .await
        {
            runtime_consumer_metrics::record_failure(
                METRICS_CONSUMER,
                STAGE_POISON_RECEIPT,
                error.stable_code(),
            );
            tracing::error!(
                error_code = error.stable_code(),
                "Cannot establish exclusive neutral poison recovery authority"
            );
            return Err(format!(
                "neutral poison owner conflict check failed [{}]",
                error.stable_code()
            ));
        }
        if matches!(
            receipt.state,
            ConsumerPoisonReceiptState::Reserved | ConsumerPoisonReceiptState::Publishing
        ) {
            let poison = consumed
                .semantic_poison(
                    &receipt.stable_error_code,
                    receipt.first_delivery_attempt_count,
                )
                .map_err(|_| "neutral poison recovery descriptor rejected".to_owned())?;
            match establish_neutral_poison_result(
                group,
                poison_receipts,
                poison_publisher_id,
                policy,
                stop_rx,
                &identity,
                &poison,
            )
            .await
            {
                Ok(_) => {}
                Err(NeutralPoisonError::Stopped) => return Ok(DeliveryCompletion::Stopped),
                Err(error) => return Err(neutral_poison_terminalization_failure(error)),
            }
        } else {
            runtime_consumer_metrics::record_dlq(METRICS_CONSUMER, "already_published");
        }

        // The validated envelope now supplies the canonical Outbox payload;
        // preserve the owner retention obligation without projecting it.
        return match group
            .acknowledge_neutral_event_with_preparation(
                poison_receipts,
                policy,
                stop_rx,
                consumed,
                "social_graph.index.transport_unavailable",
                || async {
                    consumer
                        .prepare_neutral_event_acknowledgement(consumed)
                        .await
                        .map_err(|error| (error.stable_code(), error.is_retryable()))
                },
            )
            .await
        {
            Ok(()) => Ok(DeliveryCompletion::Completed(
                SocialGraphIndexProcessOutcome::DeadLettered {
                    error_code: SOCIAL_GRAPH_INDEX_DLQ_RECEIPT_RECOVERED_CODE,
                },
            )),
            Err(NeutralPoisonError::Stopped) => Ok(DeliveryCompletion::Stopped),
            Err(error) => Err(format!("neutral poison acknowledgement failed [{error:?}]")),
        };
    }

    let mut attempt = 1;
    loop {
        match consumer.project_consumed(consumed).await {
            Ok(outcome) => {
                return acknowledge_terminal_result(
                    consumer, group, config, stop_rx, consumed, outcome,
                )
                .await;
            }
            Err(error) => {
                let error_code = error.stable_code();
                let retryable = error.is_retryable();
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_PROJECTION,
                    error_code,
                );
                if retryable && config.retry.can_retry(attempt) {
                    let delay_ms = config.retry.retry_delay_ms(attempt);
                    runtime_consumer_metrics::record_retry(METRICS_CONSUMER, STAGE_PROJECTION);
                    tracing::warn!(
                        worker = METRICS_CONSUMER,
                        event_id = %consumed.envelope().id(),
                        error_code,
                        attempt,
                        retry_delay_ms = delay_ms,
                        "Social Graph Index projection failed; retrying without acknowledgement"
                    );
                    if wait_for_worker_retry_or_stop(Duration::from_millis(delay_ms), stop_rx).await
                    {
                        return Ok(DeliveryCompletion::Stopped);
                    }
                    attempt += 1;
                    continue;
                }

                let should_terminalize = consumer
                    .should_terminalize_to_dlq(consumed, config.dlq_enabled)
                    .await
                    .map_err(|error| {
                        format!(
                            "failed to resolve terminal outcome [{}]",
                            error.stable_code()
                        )
                    })?;
                if should_terminalize {
                    let publish_outcome = match publish_dead_lettered_result(
                        consumer, group, config, stop_rx, consumed, error_code, attempt,
                    )
                    .await?
                    {
                        DlqPublishCompletion::Published(outcome) => outcome,
                        DlqPublishCompletion::Stopped => return Ok(DeliveryCompletion::Stopped),
                    };
                    let terminal_error_code = if matches!(
                        publish_outcome,
                        SocialGraphIndexDlqPublishOutcome::PreviouslyPublished
                    ) {
                        SOCIAL_GRAPH_INDEX_DLQ_RECEIPT_RECOVERED_CODE
                    } else {
                        error_code
                    };
                    tracing::warn!(
                        worker = METRICS_CONSUMER,
                        event_id = %consumed.envelope().id(),
                        error_code = terminal_error_code,
                        retryable,
                        projection_attempts = attempt,
                        publish_outcome = ?publish_outcome,
                        "Social Graph Index poison delivery has a durable DLQ receipt; acknowledging source offset"
                    );
                    return acknowledge_terminal_result(
                        consumer,
                        group,
                        config,
                        stop_rx,
                        consumed,
                        SocialGraphIndexProcessOutcome::DeadLettered {
                            error_code: terminal_error_code,
                        },
                    )
                    .await;
                }

                return Err(format!(
                    "projection failed after {attempt} attempt(s) [{error_code}]; DLQ is disabled"
                ));
            }
        }
    }
}

async fn publish_dead_lettered_result(
    consumer: &SocialGraphIndexConsumer,
    group: &Arc<ContractConsumer>,
    config: &SocialGraphIndexWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    consumed: &ContractEventDelivery,
    stable_error_code: &'static str,
    projection_attempt_count: u32,
) -> std::result::Result<DlqPublishCompletion, String> {
    let mut attempt = 1;
    let mut publication_confirmation = None;
    loop {
        let result = if let Some(confirmation) = publication_confirmation.as_ref() {
            consumer
                .mark_consumed_dlq_published(confirmation)
                .await
                .map(|()| SocialGraphIndexDlqPublishOutcome::Published)
        } else {
            let publish_group = Arc::clone(group);
            consumer
                .publish_consumed_to_dlq(
                    consumed,
                    stable_error_code,
                    projection_attempt_count,
                    move |poison| {
                        let group = Arc::clone(&publish_group);
                        async move { group.publish_poison(&poison).await }
                    },
                )
                .await
        };

        match result {
            Ok(outcome) => {
                let result = match outcome {
                    SocialGraphIndexDlqPublishOutcome::Published => "published",
                    SocialGraphIndexDlqPublishOutcome::PreviouslyPublished => "already_published",
                };
                runtime_consumer_metrics::record_dlq(METRICS_CONSUMER, result);
                return Ok(DlqPublishCompletion::Published(outcome));
            }
            Err(error) => {
                let error = match error {
                    SocialGraphIndexConsumerError::DlqPublicationConfirmed {
                        error,
                        confirmation,
                    } => {
                        // The broker send succeeded. Retain its in-memory proof;
                        // every subsequent attempt settles the owner receipt /
                        // Outbox ACK only and cannot invoke the physical send.
                        publication_confirmation = Some(confirmation);
                        SocialGraphIndexConsumerError::DlqReceipt(error)
                    }
                    error => error,
                };

                if error.is_retryable() && config.retry.can_retry(attempt) {
                    let delay_ms = config.retry.retry_delay_ms(attempt);
                    runtime_consumer_metrics::record_failure(
                        METRICS_CONSUMER,
                        STAGE_DLQ_PUBLISH,
                        error.stable_code(),
                    );
                    runtime_consumer_metrics::record_retry(METRICS_CONSUMER, STAGE_DLQ_PUBLISH);
                    tracing::warn!(
                        worker = METRICS_CONSUMER,
                        event_id = %consumed.envelope().id(),
                        error_code = error.stable_code(),
                        attempt,
                        retry_delay_ms = delay_ms,
                        settlement_only = publication_confirmation.is_some(),
                        "Social Graph DLQ settlement is retryable; retaining the source delivery"
                    );
                    if wait_for_worker_retry_or_stop(Duration::from_millis(delay_ms), stop_rx).await
                    {
                        return Ok(DlqPublishCompletion::Stopped);
                    }
                    attempt += 1;
                } else {
                    runtime_consumer_metrics::record_failure(
                        METRICS_CONSUMER,
                        STAGE_DLQ_PUBLISH,
                        error.stable_code(),
                    );
                    runtime_consumer_metrics::record_dlq(METRICS_CONSUMER, "failure");
                    return Err(format!(
                        "durable DLQ receipt publication failed after {attempt} attempt(s) [{}]",
                        error.stable_code()
                    ));
                }
            }
        }
    }
}

async fn process_decode_failure(
    consumer: &SocialGraphIndexConsumer,
    group: &Arc<ContractConsumer>,
    poison_receipts: &dyn ConsumerPoisonReceiptPort,
    poison_publisher_id: Uuid,
    config: &SocialGraphIndexWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    failure: &ContractDecodeFailure,
) -> std::result::Result<RawPoisonCompletion, String> {
    let poison = failure.poison();
    let identity = group
        .neutral_poison_identity(&poison)
        .map_err(|error| format!("neutral poison identity rejected [{error:?}]"))?;

    let policy = neutral_policy(config);
    // The owner decision may predate a decoder/schema change. Do not select a
    // second neutral terminal result for the same physical source.
    let mut attempt = 1;
    loop {
        match consumer
            .prepare_raw_projection_acknowledgement(failure)
            .await
        {
            Ok(false) => {}
            Ok(true) => {
                match lookup_neutral_poison_receipt(poison_receipts, &identity, policy, stop_rx).await {
                    Ok(None) => {}
                    Ok(Some(_)) => return Err("conflicting projection and neutral poison receipts; reconciliation required".to_owned()),
                    Err(NeutralPoisonError::Stopped) => return Ok(RawPoisonCompletion::Stopped),
                    Err(error) => return Err(format!("neutral poison conflict lookup failed [{error:?}]")),
                }
                match group.acknowledge_decode_failure(failure).await {
                    Ok(()) => return Ok(RawPoisonCompletion::ProjectionRecovered),
                    Err(error) => {
                        let error = SocialGraphIndexConsumerError::Transport(error.to_string());
                        if !config.retry.can_retry(attempt) {
                            runtime_consumer_metrics::record_failure(
                                METRICS_CONSUMER,
                                STAGE_ACKNOWLEDGEMENT,
                                error.stable_code(),
                            );
                            return Err(format!(
                                "projection acknowledgement recovery failed [{}]",
                                error.stable_code()
                            ));
                        }
                        if wait_raw_owner_recovery_retry(
                            &error,
                            STAGE_ACKNOWLEDGEMENT,
                            attempt,
                            config,
                            stop_rx,
                        )
                        .await
                        {
                            return Ok(RawPoisonCompletion::Stopped);
                        }
                        attempt += 1;
                        continue;
                    }
                }
            }
            Err(error) if error.is_retryable() && config.retry.can_retry(attempt) => {
                if wait_raw_owner_recovery_retry(
                    &error,
                    STAGE_POISON_RECEIPT,
                    attempt,
                    config,
                    stop_rx,
                )
                .await
                {
                    return Ok(RawPoisonCompletion::Stopped);
                }
                attempt += 1;
                continue;
            }
            Err(error) => {
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_POISON_RECEIPT,
                    error.stable_code(),
                );
                return Err(format!(
                    "physical projection recovery failed [{}]",
                    error.stable_code()
                ));
            }
        }
        let recovery = consumer.find_raw_owner_dlq_recovery(failure).await;
        match recovery {
            Ok(None) => break,
            Ok(Some(recovery)) => {
                match lookup_neutral_poison_receipt(poison_receipts, &identity, policy, stop_rx)
                    .await
                {
                    Ok(None) => {}
                    Ok(Some(_)) => return Err(
                        "conflicting owner and neutral poison receipts; reconciliation required"
                            .to_owned(),
                    ),
                    Err(NeutralPoisonError::Stopped) => return Ok(RawPoisonCompletion::Stopped),
                    Err(error) => {
                        return Err(format!("neutral poison conflict lookup failed [{error:?}]"));
                    }
                }
                match consumer
                    .acknowledge_raw_owner_dlq(failure, recovery, || {
                        group.acknowledge_decode_failure(failure)
                    })
                    .await
                {
                    Ok(()) => {
                        runtime_consumer_metrics::record_dlq(METRICS_CONSUMER, "already_published");
                        return Ok(RawPoisonCompletion::Completed { recovered: true });
                    }
                    Err(error) if error.is_retryable() && config.retry.can_retry(attempt) => {
                        if wait_raw_owner_recovery_retry(
                            &error,
                            STAGE_ACKNOWLEDGEMENT,
                            attempt,
                            config,
                            stop_rx,
                        )
                        .await
                        {
                            return Ok(RawPoisonCompletion::Stopped);
                        }
                    }
                    Err(error) => {
                        runtime_consumer_metrics::record_failure(
                            METRICS_CONSUMER,
                            STAGE_ACKNOWLEDGEMENT,
                            error.stable_code(),
                        );
                        return Err(format!(
                            "owner DLQ acknowledgement recovery failed [{}]",
                            error.stable_code()
                        ));
                    }
                }
            }
            Err(error) if error.is_retryable() && config.retry.can_retry(attempt) => {
                if wait_raw_owner_recovery_retry(
                    &error,
                    STAGE_POISON_RECEIPT,
                    attempt,
                    config,
                    stop_rx,
                )
                .await
                {
                    return Ok(RawPoisonCompletion::Stopped);
                }
            }
            Err(error) => {
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_POISON_RECEIPT,
                    error.stable_code(),
                );
                tracing::error!(
                    error_code = error.stable_code(),
                    "Existing owner DLQ decision blocks new neutral poison publication"
                );
                return Err(format!(
                    "owner DLQ recovery failed [{}]",
                    error.stable_code()
                ));
            }
        }
        attempt += 1;
    }

    let recovered = match establish_neutral_poison_result(
        group,
        poison_receipts,
        poison_publisher_id,
        policy,
        stop_rx,
        &identity,
        &poison,
    )
    .await
    {
        Ok(recovered) => recovered,
        Err(NeutralPoisonError::Stopped) => return Ok(RawPoisonCompletion::Stopped),
        Err(error) => return Err(neutral_poison_terminalization_failure(error)),
    };

    acknowledge_raw_poison_result(
        consumer,
        group,
        poison_receipts,
        policy,
        stop_rx,
        failure,
        recovered,
    )
    .await
}

async fn wait_raw_owner_recovery_retry(
    error: &SocialGraphIndexConsumerError,
    stage: &'static str,
    attempt: u32,
    config: &SocialGraphIndexWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> bool {
    runtime_consumer_metrics::record_failure(METRICS_CONSUMER, stage, error.stable_code());
    runtime_consumer_metrics::record_retry(METRICS_CONSUMER, stage);
    let delay_ms = config.retry.retry_delay_ms(attempt);
    tracing::warn!(
        error_code = error.stable_code(),
        attempt,
        retry_delay_ms = delay_ms,
        "Existing owner result recovery failed; retaining source offset"
    );
    wait_for_worker_retry_or_stop(Duration::from_millis(delay_ms), stop_rx).await
}

fn neutral_policy(config: &SocialGraphIndexWorkerConfig) -> NeutralPoisonPolicy {
    NeutralPoisonPolicy {
        retry: config.retry,
        dlq_enabled: config.dlq_enabled,
        metrics_consumer: Some(METRICS_CONSUMER),
    }
}

fn neutral_poison_terminalization_failure(error: NeutralPoisonError) -> String {
    // Keep established Social Graph alert labels at the host boundary.
    match error {
        NeutralPoisonError::PublicationAmbiguous => runtime_consumer_metrics::record_failure(
            METRICS_CONSUMER,
            STAGE_DLQ_PUBLISH,
            "social_graph.index.dlq_publish_ambiguous",
        ),
        NeutralPoisonError::ReconciliationRequired => runtime_consumer_metrics::record_failure(
            METRICS_CONSUMER,
            STAGE_POISON_RECEIPT,
            "social_graph.index.poison_reconciliation_required",
        ),
        _ => {}
    }
    format!("neutral poison terminalization failed [{error:?}]; source offset remains uncommitted")
}

async fn acknowledge_raw_poison_result(
    consumer: &SocialGraphIndexConsumer,
    group: &Arc<ContractConsumer>,
    poison_receipts: &dyn ConsumerPoisonReceiptPort,
    policy: NeutralPoisonPolicy,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    failure: &ContractDecodeFailure,
    recovered: bool,
) -> std::result::Result<RawPoisonCompletion, String> {
    match group
        .acknowledge_neutral_decode_failure(
            poison_receipts,
            policy,
            stop_rx,
            failure,
            "social_graph.index.transport_unavailable",
            || async {
                consumer
                    .prepare_decode_failure_acknowledgement(failure)
                    .await
                    .map_err(|error| (error.stable_code(), error.is_retryable()))
            },
        )
        .await
    {
        Ok(()) => Ok(RawPoisonCompletion::Completed { recovered }),
        Err(NeutralPoisonError::Stopped) => Ok(RawPoisonCompletion::Stopped),
        Err(error) => Err(format!(
            "neutral poison acknowledgement failed [{error:?}]; source offset remains uncommitted"
        )),
    }
}

async fn acknowledge_terminal_result(
    consumer: &SocialGraphIndexConsumer,
    group: &Arc<ContractConsumer>,
    config: &SocialGraphIndexWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    consumed: &ContractEventDelivery,
    outcome: SocialGraphIndexProcessOutcome,
) -> std::result::Result<DeliveryCompletion, String> {
    let group = Arc::clone(group);
    let mut attempt = 1;
    loop {
        let acknowledge_group = Arc::clone(&group);
        match consumer
            .acknowledge_consumed(consumed, move |delivery| {
                let group = Arc::clone(&acknowledge_group);
                async move { group.acknowledge(&delivery).await }
            })
            .await
        {
            Ok(()) => return Ok(DeliveryCompletion::Completed(outcome)),
            Err(error) if error.is_retryable() && config.retry.can_retry(attempt) => {
                let delay_ms = config.retry.retry_delay_ms(attempt);
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_ACKNOWLEDGEMENT,
                    error.stable_code(),
                );
                runtime_consumer_metrics::record_retry(METRICS_CONSUMER, STAGE_ACKNOWLEDGEMENT);
                tracing::warn!(
                    worker = METRICS_CONSUMER,
                    event_id = %consumed.envelope().id(),
                    error_code = error.stable_code(),
                    attempt,
                    retry_delay_ms = delay_ms,
                    "Terminal result verification or broker acknowledgement failed; retrying without projection or publication"
                );
                if wait_for_worker_retry_or_stop(Duration::from_millis(delay_ms), stop_rx).await {
                    return Ok(DeliveryCompletion::Stopped);
                }
                attempt += 1;
            }
            Err(error) => {
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_ACKNOWLEDGEMENT,
                    error.stable_code(),
                );
                let recovery = match &outcome {
                    SocialGraphIndexProcessOutcome::DeadLettered { .. } => {
                        "durable DLQ receipt remains published; redelivery skips projection and DLQ publication and retries source acknowledgement only"
                    }
                    _ => "terminal handling remains replay-safe",
                };
                return Err(format!(
                    "broker acknowledgement failed after {attempt} attempt(s) [{}]; {recovery}",
                    error.stable_code()
                ));
            }
        }
    }
}

fn process_outcome_label(outcome: &SocialGraphIndexProcessOutcome) -> &'static str {
    match outcome {
        SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Applied { .. }) => {
            "applied"
        }
        SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Duplicate { .. }) => {
            "duplicate"
        }
        SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::StaleIgnored {
            ..
        }) => "stale_ignored",
        SocialGraphIndexProcessOutcome::IgnoredUnrelated { .. } => "ignored_unrelated",
        SocialGraphIndexProcessOutcome::DeadLettered { .. } => "dead_lettered",
    }
}

fn optional_u64_env(name: &str, default: u64) -> Result<u64> {
    match env::var(name) {
        Ok(value) => value
            .parse::<u64>()
            .map_err(|error| Error::Message(format!("{name} is invalid: {error}"))),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(Error::Message(format!("failed to read {name}: {error}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_factory_requires_selected_index_runtime() {
        use rustok_core::RusToKModule;

        let ctx =
            ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), Default::default());
        assert!(selected_projection_factory(&ctx).is_err());
        ctx.shared_insert(Arc::new(ModuleRuntimeExtensions::default()));
        assert!(selected_projection_factory(&ctx).is_err());
        let mut extensions = ModuleRuntimeExtensions::default();
        rustok_index::IndexModule
            .register_runtime_extensions(&mut extensions)
            .unwrap();
        ctx.shared_insert(Arc::new(extensions));
        assert!(selected_projection_factory(&ctx).is_ok());
    }

    #[test]
    fn enable_flag_is_strict_and_default_off_compatible() {
        assert_eq!(SOCIAL_GRAPH_INDEX_CONSUMER.enable.parse("true"), Ok(true));
        assert_eq!(SOCIAL_GRAPH_INDEX_CONSUMER.enable.parse("0"), Ok(false));
        assert!(SOCIAL_GRAPH_INDEX_CONSUMER.enable.parse("enabled").is_err());
    }

    #[test]
    fn exponential_retry_delay_is_bounded() {
        let retry = rustok_events_module::RelayRetryPolicy {
            max_attempts: 10,
            base_backoff_ms: 100,
            max_backoff_ms: 450,
        };
        let policy = ConsumerRetryPolicy::new(&retry, None).unwrap();
        assert_eq!(policy.retry_delay_ms(1), 100);
        assert_eq!(policy.retry_delay_ms(2), 200);
        assert_eq!(policy.retry_delay_ms(3), 400);
        assert_eq!(policy.retry_delay_ms(4), 450);
    }

    #[test]
    fn process_outcome_labels_are_bounded() {
        assert_eq!(
            process_outcome_label(&SocialGraphIndexProcessOutcome::Projected(
                MutationApplyOutcome::Applied { source_version: 1 }
            )),
            "applied"
        );
        assert_eq!(
            process_outcome_label(&SocialGraphIndexProcessOutcome::Projected(
                MutationApplyOutcome::Duplicate { source_version: 1 }
            )),
            "duplicate"
        );
        assert_eq!(
            process_outcome_label(&SocialGraphIndexProcessOutcome::Projected(
                MutationApplyOutcome::StaleIgnored {
                    incoming_source_version: 1,
                    current_source_version: 2,
                }
            )),
            "stale_ignored"
        );
        assert_eq!(
            process_outcome_label(&SocialGraphIndexProcessOutcome::IgnoredUnrelated {
                event_type: "other.event.v1".to_string(),
            }),
            "ignored_unrelated"
        );
        assert_eq!(
            process_outcome_label(&SocialGraphIndexProcessOutcome::DeadLettered {
                error_code: "social_graph.index.envelope_invalid",
            }),
            "dead_lettered"
        );
    }
}
