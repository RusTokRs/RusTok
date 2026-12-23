use std::env;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustok_core::ModuleRuntimeExtensions;
use rustok_events::{
    ContractEventEnvelope, ContractEventPayload, EventContractEnvelopeError,
    PRODUCT_INDEX_LOCALE_REFRESH_REQUESTED_EVENT_TYPE,
    PRODUCT_INDEX_VARIANT_REFRESH_REQUESTED_EVENT_TYPE, ProductIndexRefreshEvent,
};
use rustok_events_module::{
    ConsumerLoopExit, ConsumerRetryPolicy, ContractConsumer, ContractDelivery,
    ContractEventDelivery, DEFAULT_CONSUMER_IDLE_POLL_MS, consumer_idle_poll, finish_iggy_consumer,
};
use rustok_index::{
    DomainError, EntityKey, IndexSourceRefreshEventDelivery, IndexSourceRefreshEventError,
    LocaleKey, PostgresMutationStore, SchemaRef, SharedIndexMutationEventRegistry,
    SharedIndexSchemaRegistry, SharedIndexSourceRegistry, persist_index_source_refresh,
};
use rustok_telemetry::runtime_consumer_metrics;
use tokio::task::JoinHandle;

use crate::error::{Error, Result};
use crate::services::app_lifecycle::DirectWorkerRegistrationLock;
use crate::services::event_transport_factory::EventRuntime;
use crate::services::server_runtime_context::{
    ServerRuntimeContext, ServerRuntimeStartReservation, published_worker_running,
};
use crate::services::stop_handle::{
    StopHandle, may_admit_next_worker_operation, wait_for_worker_retry_or_stop,
};

const ENABLE_ENV: &str = "RUSTOK_PRODUCT_INDEX_REFRESH_CONSUMER_ENABLED";
const IDLE_POLL_ENV: &str = "RUSTOK_PRODUCT_INDEX_REFRESH_CONSUMER_IDLE_POLL_MS";
pub(crate) const PRODUCT_INDEX_REFRESH_TOPIC: &str = "domain";
pub(crate) const PRODUCT_INDEX_REFRESH_CONSUMER_GROUP: &str = "rustok-product-index-refresh";
const METRICS_CONSUMER: &str = "product_index_refresh";
const STAGE_STARTUP: &str = "startup";
const STAGE_RECEIVE: &str = "receive";
const STAGE_DECODE: &str = "decode";
const STAGE_PROCESS: &str = "process";
const STAGE_ACKNOWLEDGEMENT: &str = "acknowledgement";
const PROCESS_FAILURE_CODE: &str = "product_index.refresh.process_failed";
const ACK_FAILURE_CODE: &str = "product_index.refresh.ack_failed";
const DECODE_FAILURE_CODE: &str = "product_index.refresh.decode_failed";
static PRODUCT_INDEX_REFRESH_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct ProductIndexRefreshWorkerConfig {
    retry: ConsumerRetryPolicy,
    idle_poll: Duration,
}

impl ProductIndexRefreshWorkerConfig {
    fn from_context(ctx: &ServerRuntimeContext) -> Result<Self> {
        let settings = ctx.settings();
        let retry = ConsumerRetryPolicy::new(&settings.events.relay_retry_policy, None)
            .map_err(|error| Error::Message(format!("Product Index refresh: {error}")))?;
        let idle_poll_ms = optional_u64_env(IDLE_POLL_ENV, DEFAULT_CONSUMER_IDLE_POLL_MS)?;
        let idle_poll = consumer_idle_poll(IDLE_POLL_ENV, idle_poll_ms)
            .map_err(|error| Error::Message(error.to_string()))?;

        Ok(Self { retry, idle_poll })
    }
}

// Claims the local consumer lifecycle before opening its durable broker group.
struct ProductIndexRefreshStartupReservation;

pub struct ProductIndexRefreshWorkerHandle {
    handle: JoinHandle<rustok_core::Result<()>>,
}

impl ProductIndexRefreshWorkerHandle {
    pub fn is_ready(&self) -> bool {
        !self.handle.is_finished()
    }

    pub(crate) fn into_task(self) -> JoinHandle<rustok_core::Result<()>> {
        self.handle
    }
}

struct ProductIndexRefreshRuntime {
    group: Arc<ContractConsumer>,
    mutation_store: PostgresMutationStore,
    schemas: SharedIndexSchemaRegistry,
    sources: SharedIndexSourceRegistry,
    events: SharedIndexMutationEventRegistry,
}

pub fn product_index_refresh_consumer_enabled() -> Result<bool> {
    match env::var(ENABLE_ENV) {
        Ok(value) => parse_bool(ENABLE_ENV, &value).map_err(Error::Message),
        Err(env::VarError::NotPresent) => Ok(false),
        Err(error) => Err(Error::Message(format!(
            "failed to read {ENABLE_ENV}: {error}"
        ))),
    }
}

fn require_index_runtime_extensions(
    ctx: &ServerRuntimeContext,
) -> Result<Arc<ModuleRuntimeExtensions>> {
    ctx.shared_get::<Arc<ModuleRuntimeExtensions>>()
        .ok_or_else(|| {
            Error::Message(
                "ModuleRuntimeExtensions are unavailable for Product Index refresh consumer"
                    .to_string(),
            )
        })
}

pub async fn start_product_index_refresh_worker_if_enabled(
    ctx: &ServerRuntimeContext,
) -> Result<()> {
    if !ctx.settings().runtime.runs_background_workers() {
        return Ok(());
    }
    if published_worker_running::<ProductIndexRefreshWorkerHandle>(
        ctx,
        "Product Index refresh consumer",
        |worker| !worker.is_ready(),
    )? {
        return Ok(());
    }
    if !product_index_refresh_consumer_enabled()? {
        tracing::info!(
            env = ENABLE_ENV,
            "Product Index refresh consumer disabled by default-off runtime flag"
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

    ctx.require_worker_owner("product", "Product Index refresh consumer")?;
    ctx.require_runtime_worker::<ProductIndexRefreshWorkerHandle>();

    let event_runtime = ctx
        .shared_get::<Arc<EventRuntime>>()
        .ok_or_else(|| Error::Message("EventRuntime is unavailable".to_string()))?;
    if !event_runtime.delivery_profile.requires_iggy() {
        return Err(Error::Message(format!(
            "{ENABLE_ENV}=true requires an Iggy-backed Events profile"
        )));
    }

    let extensions = require_index_runtime_extensions(ctx)?;
    let schemas = extensions
        .get::<SharedIndexSchemaRegistry>()
        .cloned()
        .ok_or_else(|| {
            Error::Message("Product Index schema registry is unavailable".to_string())
        })?;
    let sources = extensions
        .get::<SharedIndexSourceRegistry>()
        .cloned()
        .ok_or_else(|| {
            Error::Message("Product Index source registry is unavailable".to_string())
        })?;
    let events = extensions
        .get::<SharedIndexMutationEventRegistry>()
        .cloned()
        .ok_or_else(|| Error::Message("Product Index event registry is unavailable".to_string()))?;
    for event_domain in [
        PRODUCT_INDEX_LOCALE_REFRESH_REQUESTED_EVENT_TYPE,
        PRODUCT_INDEX_VARIANT_REFRESH_REQUESTED_EVENT_TYPE,
    ] {
        if events.get(event_domain).is_none() {
            runtime_consumer_metrics::record_failure(
                METRICS_CONSUMER,
                STAGE_STARTUP,
                "product_index.refresh.route_missing",
            );
            return Err(Error::Message(format!(
                "Product Index refresh route is unavailable: {event_domain}"
            )));
        }
    }

    // A broker consumer may be opened asynchronously. Reserve first so two
    // starters cannot both establish a durable consumer and orphan one task.
    let stop = StopHandle::ensure(ctx);
    if stop.is_stopping() {
        return Err(Error::Message(
            "Product Index refresh consumer cannot start during server shutdown".to_string(),
        ));
    }
    let Some(reservation) =
        ServerRuntimeStartReservation::try_claim(ctx, ProductIndexRefreshStartupReservation)
    else {
        // Another caller is still preparing this worker; a successful return
        // would falsely tell bootstrap it is running if that starter fails.
        if published_worker_running::<ProductIndexRefreshWorkerHandle>(
            ctx,
            "Product Index refresh consumer",
            |worker| !worker.is_ready(),
        )? {
            return Ok(());
        }
        return Err(Error::Message(
            "Product Index refresh worker startup is already in progress; retry".to_string(),
        ));
    };
    if published_worker_running::<ProductIndexRefreshWorkerHandle>(
        ctx,
        "Product Index refresh consumer",
        |worker| !worker.is_ready(),
    )? {
        return Ok(());
    }
    let config = ProductIndexRefreshWorkerConfig::from_context(ctx)?;

    let group = event_runtime
        .open_contract_consumer(
            PRODUCT_INDEX_REFRESH_CONSUMER_GROUP,
            PRODUCT_INDEX_REFRESH_TOPIC,
            &stop.subscribe(),
        )
        .await
        .map_err(|error| {
            if matches!(&error, rustok_events_module::ConsumerOpenError::Close(_)) {
                crate::services::app_lifecycle::record_runtime_shutdown_failure(
                    ctx,
                    "Product Index refresh consumer",
                );
            }
            runtime_consumer_metrics::record_failure(
                METRICS_CONSUMER,
                STAGE_STARTUP,
                "product_index.refresh.consumer_open_failed",
            );
            Error::Message(format!(
                "Product Index refresh consumer startup failed: {error}"
            ))
        })?
        .ok_or_else(|| {
            Error::Message(
                "Product Index refresh consumer startup interrupted by server shutdown".into(),
            )
        })?;
    let group = Arc::new(group);
    let runtime = ProductIndexRefreshRuntime {
        group,
        mutation_store: PostgresMutationStore::new(ctx.db_clone()),
        schemas,
        sources,
        events,
    };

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
                PRODUCT_INDEX_REFRESH_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
            runtime_consumer_metrics::record_worker_start(METRICS_CONSUMER);
            tracing::info!(
                worker = METRICS_CONSUMER,
                instance_id,
                consumer_group = PRODUCT_INDEX_REFRESH_CONSUMER_GROUP,
                topic = PRODUCT_INDEX_REFRESH_TOPIC,
                max_attempts = config.retry.max_attempts(),
                "Starting Product Index refresh consumer worker"
            );
            ctx.shared_insert(ProductIndexRefreshWorkerHandle {
                handle: tokio::spawn(product_index_refresh_worker_loop(runtime, config, stop_rx)),
            });
            reservation.commit();
            return Ok(());
        }
    }
    if let Err(error) = finish_iggy_consumer(
        "Product Index refresh consumer",
        ConsumerLoopExit::Stopped,
        runtime.group.shutdown(),
    )
    .await
    {
        crate::services::app_lifecycle::record_runtime_shutdown_failure(
            ctx,
            "Product Index refresh consumer",
        );
        return Err(Error::Message(error.to_string()));
    }
    Err(Error::Message(
        "Product Index refresh consumer startup interrupted by server shutdown".to_string(),
    ))
}

async fn product_index_refresh_worker_loop(
    runtime: ProductIndexRefreshRuntime,
    config: ProductIndexRefreshWorkerConfig,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) -> rustok_core::Result<()> {
    let exit = loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            record_worker_termination("shutdown");
            break ConsumerLoopExit::Stopped;
        }
        let Some(received) = rustok_events_module::receive_delivery_until_stop(
            &mut stop_rx,
            runtime.group.receive_delivery(),
        )
        .await
        else {
            record_worker_termination("shutdown");
            break ConsumerLoopExit::Stopped;
        };
        match received {
            Ok(Some(ContractDelivery::Event(consumed))) => {
                if let Err(exit) =
                    process_consumed_delivery(&runtime, &config, &mut stop_rx, consumed).await
                {
                    break exit;
                }
            }
            Ok(Some(ContractDelivery::DecodeFailure(failure))) => {
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_DECODE,
                    failure.stable_error_code(),
                );
                record_worker_termination("decode_failure");
                tracing::error!(
                    worker = METRICS_CONSUMER,
                    error_code = failure.stable_error_code(),
                    "Product Index refresh consumer received undecodable contract bytes; source offset remains uncommitted"
                );
                break ConsumerLoopExit::Failed(DECODE_FAILURE_CODE);
            }
            Ok(None) => {
                if wait_for_worker_retry_or_stop(config.idle_poll, &mut stop_rx).await {
                    record_worker_termination("shutdown");
                    break ConsumerLoopExit::Stopped;
                }
            }
            Err(_error) => {
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_RECEIVE,
                    "product_index.refresh.receive_failed",
                );
                record_worker_termination("receive_failure");
                tracing::error!(
                    worker = METRICS_CONSUMER,
                    error_code = "product_index.refresh.receive_failed",
                    "Product Index refresh broker receive failed; source offset remains uncommitted"
                );
                break ConsumerLoopExit::Failed("product_index.refresh.receive_failed");
            }
        }
    };
    finish_iggy_consumer("Product Index refresh", exit, runtime.group.shutdown()).await
}

async fn process_consumed_delivery(
    runtime: &ProductIndexRefreshRuntime,
    config: &ProductIndexRefreshWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    consumed: ContractEventDelivery,
) -> std::result::Result<(), ConsumerLoopExit> {
    // Keep the broker acknowledgement authority in this worker. Index only
    // needs the logical refresh identity and source revision for persistence.
    let delivery = match product_index_refresh_delivery_from_envelope(
        consumed.envelope(),
        (),
        |domain| {
            runtime
                .events
                .get(domain)
                .map(|route| route.schema().clone())
        },
    ) {
        Ok(delivery) => delivery,
        Err(_error) => {
            runtime_consumer_metrics::record_failure(
                METRICS_CONSUMER,
                STAGE_DECODE,
                DECODE_FAILURE_CODE,
            );
            record_worker_termination("semantic_decode_failure");
            tracing::error!(
                worker = METRICS_CONSUMER,
                event_id = %consumed.envelope().id(),
                error_code = DECODE_FAILURE_CODE,
                "Product Index refresh envelope projection failed; source offset remains uncommitted"
            );
            return Err(ConsumerLoopExit::Failed(DECODE_FAILURE_CODE));
        }
    };

    let Some(delivery) = delivery else {
        return acknowledge_delivery(config, stop_rx, consumed.envelope().id(), 1, || {
            runtime.group.acknowledge(&consumed)
        })
        .await;
    };

    let mut attempt = 1;
    loop {
        match persist_index_source_refresh(
            &runtime.mutation_store,
            runtime.schemas.registry(),
            &runtime.sources,
            &runtime.events,
            &delivery,
        )
        .await
        {
            Ok(outcome) => {
                // Persistence is already durable. Retry only the exact Events ACK,
                // carrying forward the existing attempt budget.
                acknowledge_delivery(config, stop_rx, consumed.envelope().id(), attempt, || {
                    runtime.group.acknowledge(&consumed)
                })
                .await?;
                tracing::debug!(
                    worker = METRICS_CONSUMER,
                    event_id = %outcome.event_id(),
                    source_name = outcome.source_name(),
                    source_version = outcome.source_version(),
                    mutation_outcome = ?outcome.mutation_outcome(),
                    projection_attempt = attempt,
                    "Product Index refresh delivery durably applied and acknowledged"
                );
                return Ok(());
            }
            Err(_error) if config.retry.can_retry(attempt) => {
                let delay_ms = config.retry.retry_delay_ms(attempt);
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_PROCESS,
                    PROCESS_FAILURE_CODE,
                );
                runtime_consumer_metrics::record_retry(METRICS_CONSUMER, STAGE_PROCESS);
                tracing::warn!(
                    worker = METRICS_CONSUMER,
                    event_id = %consumed.envelope().id(),
                    error_code = PROCESS_FAILURE_CODE,
                    attempt,
                    retry_delay_ms = delay_ms,
                    "Product Index refresh processing failed; retrying without committing the broker offset"
                );
                if wait_for_worker_retry_or_stop(Duration::from_millis(delay_ms), stop_rx).await {
                    record_worker_termination("shutdown_in_flight");
                    return Err(ConsumerLoopExit::Stopped);
                }
                attempt += 1;
            }
            Err(_error) => {
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_PROCESS,
                    PROCESS_FAILURE_CODE,
                );
                record_worker_termination("delivery_failure");
                tracing::error!(
                    worker = METRICS_CONSUMER,
                    event_id = %consumed.envelope().id(),
                    error_code = PROCESS_FAILURE_CODE,
                    attempt,
                    "Product Index refresh processing exhausted bounded retries; source offset remains uncommitted for broker redelivery"
                );
                return Err(ConsumerLoopExit::Failed(PROCESS_FAILURE_CODE));
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProductIndexRefreshProjectionError {
    #[error(transparent)]
    Envelope(#[from] EventContractEnvelopeError),
    #[error(transparent)]
    Locale(#[from] DomainError),
    #[error("Product Index refresh route is unavailable: {0}")]
    MissingRoute(String),
    #[error(transparent)]
    Delivery(#[from] IndexSourceRefreshEventError),
}

pub fn product_index_refresh_delivery_from_envelope<T>(
    envelope: &ContractEventEnvelope,
    acknowledgement_token: T,
    route_schema: impl FnOnce(&str) -> Option<SchemaRef>,
) -> std::result::Result<
    Option<IndexSourceRefreshEventDelivery<T>>,
    ProductIndexRefreshProjectionError,
> {
    let (entity_id, locale, source_version) = match envelope.payload()? {
        ContractEventPayload::ProductIndexRefresh(
            ProductIndexRefreshEvent::LocaleRefreshRequested {
                product_id,
                locale,
                source_version,
            },
        ) => (
            *product_id,
            Some(LocaleKey::new(locale.clone())?),
            *source_version,
        ),
        ContractEventPayload::ProductIndexRefresh(
            ProductIndexRefreshEvent::VariantRefreshRequested {
                variant_id,
                source_version,
                ..
            },
        ) => (*variant_id, None, *source_version),
        _ => return Ok(None),
    };
    let event_domain = envelope.event_type();
    let schema = route_schema(event_domain)
        .ok_or_else(|| ProductIndexRefreshProjectionError::MissingRoute(event_domain.to_owned()))?;
    let key = EntityKey {
        tenant_id: envelope.tenant_id(),
        schema,
        entity_id,
        locale,
    };
    Ok(Some(IndexSourceRefreshEventDelivery::new(
        event_domain,
        envelope.id(),
        key,
        source_version,
        acknowledgement_token,
    )?))
}

async fn acknowledge_delivery<F, Fut, E>(
    config: &ProductIndexRefreshWorkerConfig,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    event_id: uuid::Uuid,
    mut attempt: u32,
    mut acknowledge: F,
) -> std::result::Result<(), ConsumerLoopExit>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = std::result::Result<(), E>>,
{
    loop {
        match acknowledge().await {
            Ok(()) => return Ok(()),
            Err(_error) if config.retry.can_retry(attempt) => {
                let delay_ms = config.retry.retry_delay_ms(attempt);
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_ACKNOWLEDGEMENT,
                    ACK_FAILURE_CODE,
                );
                runtime_consumer_metrics::record_retry(METRICS_CONSUMER, STAGE_ACKNOWLEDGEMENT);
                tracing::warn!(
                    worker = METRICS_CONSUMER,
                    event_id = %event_id,
                    error_code = ACK_FAILURE_CODE,
                    attempt,
                    retry_delay_ms = delay_ms,
                    "Product Index delivery acknowledgement failed; retrying acknowledgement only"
                );
                if wait_for_worker_retry_or_stop(Duration::from_millis(delay_ms), stop_rx).await {
                    record_worker_termination("shutdown_in_flight");
                    return Err(ConsumerLoopExit::Stopped);
                }
                attempt += 1;
            }
            Err(_error) => {
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_ACKNOWLEDGEMENT,
                    ACK_FAILURE_CODE,
                );
                record_worker_termination("acknowledgement_failure");
                tracing::error!(
                    worker = METRICS_CONSUMER,
                    event_id = %event_id,
                    error_code = ACK_FAILURE_CODE,
                    attempt,
                    "Product Index delivery acknowledgement exhausted bounded retries; source offset remains uncommitted"
                );
                return Err(ConsumerLoopExit::Failed(ACK_FAILURE_CODE));
            }
        }
    }
}

fn record_worker_termination(reason: &'static str) {
    runtime_consumer_metrics::record_worker_termination(METRICS_CONSUMER, reason);
}

fn parse_bool(name: &str, value: &str) -> std::result::Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(format!("{name} must be a boolean value")),
    }
}

fn optional_u64_env(name: &str, default: u64) -> Result<u64> {
    match env::var(name) {
        Ok(value) => value.trim().parse::<u64>().map_err(|error| {
            Error::Message(format!("{name} must be an unsigned integer: {error}"))
        }),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(Error::Message(format!("failed to read {name}: {error}"))),
    }
}

#[cfg(test)]
mod tests {
    use rustok_events::ContractEventEnvelope;
    use uuid::Uuid;

    use super::*;

    fn fixture_route(event_domain: &str) -> Option<SchemaRef> {
        use rustok_index::{EntityName, ModuleName, SchemaVersion};
        let (entity, version) = match event_domain {
            PRODUCT_INDEX_LOCALE_REFRESH_REQUESTED_EVENT_TYPE => ("product", 4),
            PRODUCT_INDEX_VARIANT_REFRESH_REQUESTED_EVENT_TYPE => ("product_variant", 2),
            _ => return None,
        };
        Some(SchemaRef {
            module: ModuleName::new("rustok-product").unwrap(),
            entity: EntityName::new(entity).unwrap(),
            version: SchemaVersion::new(version),
        })
    }

    #[test]
    fn missing_runtime_extensions_returns_error_instead_of_panicking() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        assert!(matches!(
            require_index_runtime_extensions(&ctx),
            Err(Error::Message(message)) if message.contains("ModuleRuntimeExtensions")
        ));
    }

    #[test]
    fn canonical_locale_envelope_maps_to_product_delivery_with_same_identity() {
        let tenant_id = Uuid::from_u128(20);
        let product_id = Uuid::from_u128(30);
        let event_id = Uuid::from_u128(40);
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            event_id,
            tenant_id,
            None,
            ProductIndexRefreshEvent::LocaleRefreshRequested {
                product_id,
                locale: "en-us".to_string(),
                source_version: 7,
            },
        )
        .unwrap();

        let delivery = product_index_refresh_delivery_from_envelope(&envelope, (), fixture_route)
            .unwrap()
            .unwrap();

        let delivery: IndexSourceRefreshEventDelivery<()> = delivery;
        assert_eq!(delivery.event_id(), event_id);
        assert_eq!(delivery.key().tenant_id, tenant_id);
        assert_eq!(delivery.key().entity_id, product_id);
        assert_eq!(delivery.key().locale.as_ref().unwrap().as_str(), "en-US");
        assert_eq!(delivery.minimum_source_version(), 7);
    }

    #[test]
    fn canonical_variant_envelope_maps_to_variant_delivery_without_locale() {
        let tenant_id = Uuid::from_u128(21);
        let product_id = Uuid::from_u128(31);
        let variant_id = Uuid::from_u128(41);
        let event_id = Uuid::from_u128(51);
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            event_id,
            tenant_id,
            None,
            ProductIndexRefreshEvent::VariantRefreshRequested {
                product_id,
                variant_id,
                source_version: 9,
            },
        )
        .unwrap();

        let delivery =
            product_index_refresh_delivery_from_envelope(&envelope, "opaque-ack", fixture_route)
                .unwrap()
                .unwrap();

        assert_eq!(delivery.event_id(), event_id);
        assert_eq!(delivery.key().tenant_id, tenant_id);
        assert_eq!(delivery.key().entity_id, variant_id);
        assert!(delivery.key().locale.is_none());
        assert_eq!(delivery.minimum_source_version(), 9);
    }

    #[test]
    fn canonical_refresh_without_a_registered_route_fails_closed() {
        let id = Uuid::from_u128(1);
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            id,
            id,
            None,
            ProductIndexRefreshEvent::VariantRefreshRequested {
                product_id: id,
                variant_id: Uuid::from_u128(2),
                source_version: 1,
            },
        )
        .unwrap();

        assert!(matches!(
            product_index_refresh_delivery_from_envelope(&envelope, "opaque-ack", |_| None),
            Err(ProductIndexRefreshProjectionError::MissingRoute(domain))
                if domain == PRODUCT_INDEX_VARIANT_REFRESH_REQUESTED_EVENT_TYPE
        ));
    }

    #[tokio::test]
    async fn acknowledgement_retries_use_remaining_attempt_budget() {
        let config = ProductIndexRefreshWorkerConfig {
            retry: ConsumerRetryPolicy::new(
                &rustok_events_module::RelayRetryPolicy {
                    max_attempts: 3,
                    base_backoff_ms: 1,
                    max_backoff_ms: 1,
                },
                None,
            )
            .unwrap(),
            idle_poll: Duration::from_millis(1),
        };
        let (_stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let mut calls = 0;
        let result = acknowledge_delivery(&config, &mut stop_rx, Uuid::nil(), 2, || {
            calls += 1;
            std::future::ready(Err::<(), ()>(()))
        })
        .await;
        assert!(matches!(
            result,
            Err(ConsumerLoopExit::Failed(ACK_FAILURE_CODE))
        ));
        assert_eq!(calls, 2);
    }

    #[test]
    fn retry_backoff_is_exponential_and_bounded() {
        let retry = rustok_events_module::RelayRetryPolicy {
            max_attempts: 5,
            base_backoff_ms: 100,
            max_backoff_ms: 250,
        };
        let policy = ConsumerRetryPolicy::new(&retry, None).unwrap();
        assert_eq!(policy.retry_delay_ms(1), 100);
        assert_eq!(policy.retry_delay_ms(2), 200);
        assert_eq!(policy.retry_delay_ms(3), 250);
        assert_eq!(policy.retry_delay_ms(20), 250);
    }
}
