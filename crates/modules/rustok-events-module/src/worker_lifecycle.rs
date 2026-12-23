//! Events owns the required worker inventory, typed configurations, startup
//! sequencing and drain inventory. The serving host supplies only its
//! publication/stop fence and bounded task-join implementation.
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use rustok_core::{Error, Result};
use tokio::{sync::watch, task::JoinHandle};

use crate::{
    EventDeliveryProfile, EventRuntime,
    iggy_module_delivery_worker::{
        IggyJournalPublisherConfig, IggyJournalPublisherHandle, IggyModuleDeliveryConfig,
        IggyModuleDeliveryWorkerHandle,
    },
    outbox_relay_worker::{RelayRuntimeConfig, spawn_outbox_relay_worker},
    outbox_retention_worker::{
        OutboxRetentionRuntimeConfig, spawn_outbox_retention_worker,
        spawn_owner_receipt_retention_worker,
    },
};

static RELAY_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);
static RETENTION_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

macro_rules! worker_handle {
    ($name:ident) => {
        pub struct $name {
            instance_id: u64,
            task: JoinHandle<()>,
        }

        impl $name {
            pub fn from_task(instance_id: u64, task: JoinHandle<()>) -> Self {
                Self { instance_id, task }
            }

            pub fn instance_id(&self) -> u64 {
                self.instance_id
            }
            pub fn is_finished(&self) -> bool {
                self.task.is_finished()
            }
            pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
                self.task.await
            }
            fn into_task(self) -> JoinHandle<()> {
                self.task
            }
        }
    };
}

worker_handle!(OutboxRelayWorkerHandle);
worker_handle!(OutboxRetentionWorkerHandle);

pub struct OwnerReceiptRetentionWorkerHandle(JoinHandle<()>);

impl OwnerReceiptRetentionWorkerHandle {
    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventWorkerSnapshot {
    pub name: &'static str,
    pub required: bool,
    pub finished: Option<bool>,
}

/// The owner supplies the typed join task, including any non-panicking
/// consumer failure evidence, but the host selects its bounded join policy.
pub enum EventWorkerTask {
    Unit {
        name: &'static str,
        task: JoinHandle<()>,
        failed: Option<Arc<AtomicBool>>,
    },
    Fallible {
        name: &'static str,
        task: JoinHandle<Result<()>>,
    },
}

/// All publication methods must be guarded against the same stop fence that
/// governs take-for-shutdown. A rejected started handle remains with its
/// caller. create_and_publish must not invoke create on a stopped host.
#[async_trait::async_trait]
pub trait EventWorkerHost: Send + Sync {
    fn stop_receiver(&self) -> watch::Receiver<bool>;
    fn request_stop(&self);
    fn get<T: 'static + Send + Sync + Clone>(&self) -> Option<T>;
    fn observe<T: 'static + Send + Sync>(&self, observe: impl FnOnce(&T) -> bool) -> Option<bool>;
    fn running<T: 'static + Send + Sync>(
        &self,
        name: &'static str,
        is_finished: impl FnOnce(&T) -> bool,
    ) -> Result<bool>;
    fn publish_started<T: 'static + Send + Sync>(&self, value: T) -> std::result::Result<(), T>;
    fn create_and_publish<T: 'static + Send + Sync>(&self, create: impl FnOnce() -> T) -> bool;
    fn take<T: 'static + Send + Sync>(&self) -> Option<T>;
    async fn drain_task(&self, task: EventWorkerTask);
}

#[derive(Default)]
struct Requirements {
    relay: bool,
    consumer: bool,
    publisher: bool,
    retention: bool,
    receipt_retention: bool,
}

impl Requirements {
    fn from_runtime(runtime: &EventRuntime) -> Self {
        Self {
            relay: runtime.delivery_profile.requires_outbox_relay(),
            consumer: runtime.delivery_profile.requires_iggy(),
            publisher: runtime.delivery_profile == EventDeliveryProfile::Iggy,
            retention: runtime.outbox_retention.is_some(),
            receipt_retention: runtime.owner_receipt_retention.is_some(),
        }
    }
}

pub fn worker_snapshots(
    host: &impl EventWorkerHost,
    runtime: Option<&EventRuntime>,
    background_workers: bool,
) -> Vec<EventWorkerSnapshot> {
    let required = runtime
        .filter(|_| background_workers)
        .map(Requirements::from_runtime)
        .unwrap_or_default();
    vec![
        EventWorkerSnapshot {
            name: "outbox_relay",
            required: required.relay,
            finished: host.observe::<OutboxRelayWorkerHandle>(OutboxRelayWorkerHandle::is_finished),
        },
        EventWorkerSnapshot {
            name: "iggy_module_delivery",
            required: required.consumer,
            finished: host.observe::<IggyModuleDeliveryWorkerHandle>(|worker| !worker.is_ready()),
        },
        EventWorkerSnapshot {
            name: "iggy_journal_publisher",
            required: required.publisher,
            finished: host.observe::<IggyJournalPublisherHandle>(|worker| !worker.is_ready()),
        },
        EventWorkerSnapshot {
            name: "outbox_retention",
            required: required.retention,
            finished: host
                .observe::<OutboxRetentionWorkerHandle>(OutboxRetentionWorkerHandle::is_finished),
        },
        EventWorkerSnapshot {
            name: "owner_receipt_retention",
            required: required.receipt_retention,
            finished: host.observe::<OwnerReceiptRetentionWorkerHandle>(
                OwnerReceiptRetentionWorkerHandle::is_finished,
            ),
        },
    ]
}

async fn prepare_publisher(
    host: &impl EventWorkerHost,
    required: bool,
) -> Result<Option<IggyJournalPublisherHandle>> {
    if !required
        || host.running::<IggyJournalPublisherHandle>(
            "Iggy journal publisher",
            IggyJournalPublisherHandle::is_finished,
        )?
    {
        return Ok(None);
    }
    let config = host.get::<IggyJournalPublisherConfig>().ok_or_else(|| {
        Error::External("Iggy journal publisher is missing from the selected event runtime".into())
    })?;
    Ok(Some(config.start(host.stop_receiver()).await?))
}

async fn drain_publisher(host: &impl EventWorkerHost, worker: IggyJournalPublisherHandle) {
    host.drain_task(EventWorkerTask::Fallible {
        name: "Iggy journal publisher",
        task: worker.into_task(),
    })
    .await;
}

async fn drain_consumer(host: &impl EventWorkerHost, worker: IggyModuleDeliveryWorkerHandle) {
    let (task, failed) = worker.into_task();
    host.drain_task(EventWorkerTask::Unit {
        name: "Iggy module delivery",
        task,
        failed: Some(failed),
    })
    .await;
}

fn spawn_relay(config: RelayRuntimeConfig, stop: watch::Receiver<bool>) -> OutboxRelayWorkerHandle {
    let id = RELAY_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        worker = "outbox_relay",
        instance_id = id,
        "Starting runtime worker"
    );
    OutboxRelayWorkerHandle::from_task(id, spawn_outbox_relay_worker(config, stop))
}

fn spawn_retention(
    config: OutboxRetentionRuntimeConfig,
    stop: watch::Receiver<bool>,
) -> OutboxRetentionWorkerHandle {
    let id = RETENTION_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        worker = "outbox_retention",
        instance_id = id,
        "Starting runtime worker"
    );
    OutboxRetentionWorkerHandle::from_task(id, spawn_outbox_retention_worker(config, stop))
}

/// Host holds its startup reservation. Requirements follow the admitted
/// profile, not merely the presence of a worker configuration.
pub async fn start_delivery_workers(
    host: &impl EventWorkerHost,
    runtime: &EventRuntime,
) -> Result<()> {
    let required = Requirements::from_runtime(runtime);
    if required.relay != runtime.relay_config.is_some() {
        return Err(Error::External(format!(
            "Outbox relay configuration does not match selected Events profile '{}'",
            runtime.delivery_profile.as_str(),
        )));
    }
    let relay = match &runtime.relay_config {
        Some(config)
            if !host.running::<OutboxRelayWorkerHandle>(
                "Outbox relay worker",
                OutboxRelayWorkerHandle::is_finished,
            )? =>
        {
            Some(config.clone())
        }
        _ => None,
    };
    let consumer_config = if required.consumer
        && !host.running::<IggyModuleDeliveryWorkerHandle>(
            "Iggy module delivery",
            IggyModuleDeliveryWorkerHandle::is_finished,
        )? {
        Some(host.get::<IggyModuleDeliveryConfig>().ok_or_else(|| {
            Error::External(
                "Iggy module delivery is missing from the selected event runtime".into(),
            )
        })?)
    } else {
        None
    };

    if let Some(worker) = prepare_publisher(host, required.publisher).await? {
        // Register before the consumer start awaits external I/O. Dropping
        // that future must never detach an already started publisher.
        if let Err(worker) = host.publish_started(worker) {
            drain_publisher(host, worker).await;
            return Ok(());
        }
    }

    if let Some(config) = consumer_config {
        let worker = match config.start(host.stop_receiver()).await {
            Ok(worker) => worker,
            Err(error) => {
                // A bootstrap writer can already be registered before this
                // call. A failed required consumer must fence it too.
                if required.publisher {
                    host.request_stop();
                }
                return Err(error);
            }
        };
        // Register the consumer before admitting the legacy relay. A stop
        // between registrations leaves the consumer with the host drain and
        // prevents relay creation.
        if let Err(worker) = host.publish_started(worker) {
            drain_consumer(host, worker).await;
            return Ok(());
        }
    }
    if let Some(config) = relay {
        host.create_and_publish(|| spawn_relay(config, host.stop_receiver()));
    }
    Ok(())
}

pub fn requires_bootstrap_writer(runtime: &EventRuntime, background_workers: bool) -> bool {
    background_workers && Requirements::from_runtime(runtime).publisher
}

/// The durable writer must bind before provisioning writes. The host keeps
/// the same outer startup reservation used for later delivery admission.
pub async fn admit_bootstrap_writer(
    host: &impl EventWorkerHost,
    runtime: &EventRuntime,
) -> Result<()> {
    let Some(worker) =
        prepare_publisher(host, Requirements::from_runtime(runtime).publisher).await?
    else {
        return Ok(());
    };
    let Err(worker) = host.publish_started(worker) else {
        return Ok(());
    };
    drain_publisher(host, worker).await;
    Err(Error::External(
        "server shutdown started during bootstrap journal admission".into(),
    ))
}

pub fn start_retention_workers(host: &impl EventWorkerHost, runtime: &EventRuntime) -> Result<()> {
    if !host.running::<OutboxRetentionWorkerHandle>(
        "Outbox retention worker",
        OutboxRetentionWorkerHandle::is_finished,
    )? && let Some(config) = runtime.outbox_retention.clone()
    {
        host.create_and_publish(|| spawn_retention(config, host.stop_receiver()));
    }
    if !host.running::<OwnerReceiptRetentionWorkerHandle>(
        "Owner receipt retention worker",
        OwnerReceiptRetentionWorkerHandle::is_finished,
    )? && let Some(config) = runtime.owner_receipt_retention.clone()
    {
        host.create_and_publish(|| {
            OwnerReceiptRetentionWorkerHandle(spawn_owner_receipt_retention_worker(
                config,
                host.stop_receiver(),
            ))
        });
    }
    Ok(())
}

/// Drain every published Events worker, including partial startup handles,
/// regardless of the current profile. Must finish before the host drains its
/// dispatcher/forwarder and closes the transport.
pub async fn drain_workers(host: &impl EventWorkerHost) {
    tokio::join!(
        async {
            if let Some(worker) = host.take::<OutboxRelayWorkerHandle>() {
                host.drain_task(EventWorkerTask::Unit {
                    name: "Outbox relay worker",
                    task: worker.into_task(),
                    failed: None,
                })
                .await;
            }
        },
        async {
            if let Some(worker) = host.take::<IggyModuleDeliveryWorkerHandle>() {
                drain_consumer(host, worker).await;
            }
        },
        async {
            if let Some(worker) = host.take::<IggyJournalPublisherHandle>() {
                drain_publisher(host, worker).await;
            }
        },
        async {
            if let Some(worker) = host.take::<OutboxRetentionWorkerHandle>() {
                host.drain_task(EventWorkerTask::Unit {
                    name: "Outbox retention worker",
                    task: worker.into_task(),
                    failed: None,
                })
                .await;
            }
        },
        async {
            if let Some(worker) = host.take::<OwnerReceiptRetentionWorkerHandle>() {
                host.drain_task(EventWorkerTask::Unit {
                    name: "Owner receipt retention worker",
                    task: worker.0,
                    failed: None,
                })
                .await;
            }
        },
    );
}

/// Host diagnostics do not need to know which typed publisher a route uses.
pub async fn check_transport_readiness(
    host: &impl EventWorkerHost,
    runtime: &EventRuntime,
) -> std::result::Result<(), String> {
    let publisher = host.get::<IggyJournalPublisherConfig>();
    runtime.check_transport_readiness(publisher.as_ref()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::events::MemoryTransport;

    #[test]
    fn worker_requirements_follow_profile_even_without_configurations() {
        for (profile, relay, consumer, publisher) in [
            (EventDeliveryProfile::Outbox, true, false, false),
            (EventDeliveryProfile::Iggy, false, true, true),
            (EventDeliveryProfile::OutboxIggy, true, true, false),
        ] {
            let transport = Arc::new(MemoryTransport::with_capacity(8));
            let runtime = EventRuntime {
                delivery_profile: profile,
                iggy_mode: None,
                iggy_consumer_runtime: None,
                transport: transport.clone(),
                listener_bus: transport.event_bus(),
                relay_config: None,
                outbox_retention: None,
                owner_receipt_retention: None,
                channel_capacity: 8,
                relay_fallback_active: false,
            };
            let required = Requirements::from_runtime(&runtime);
            assert_eq!(required.relay, relay);
            assert_eq!(required.consumer, consumer);
            assert_eq!(required.publisher, publisher);
            assert_eq!(requires_bootstrap_writer(&runtime, true), publisher);
            assert!(!requires_bootstrap_writer(&runtime, false));
            assert!(!required.retention && !required.receipt_retention);
        }
    }
}
