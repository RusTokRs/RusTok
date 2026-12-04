use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustok_core::events::{EventBus, EventTransport};
use rustok_events::event_schemas;
use rustok_iggy::IggyTransport;
use rustok_iggy::module_consumer::IggyModuleConsumer;
use rustok_iggy::postgres_journal::{PostgresJournalTransport, ReplicationConfig};
use rustok_iggy::producer::event_topic;
use rustok_outbox::{IggyBrokerDelivery, IggyCutover, IggyModuleDelivery};
use sea_orm::DatabaseConnection;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

use crate::error::{Error, Result};
use crate::services::stop_handle::{
    may_admit_next_worker_operation, wait_for_worker_retry_or_stop,
};

const POLL_TIMEOUT: Duration = Duration::from_secs(1);
const RECONCILE_INTERVAL: Duration = Duration::from_secs(5);

type DeliveryDecorator = dyn Fn(Arc<dyn EventTransport>) -> Arc<dyn EventTransport> + Send + Sync;

#[derive(Clone)]
pub(crate) enum IggyModuleDeliveryRoute {
    Outbox {
        target: Arc<IggyBrokerDelivery>,
        legacy_route: String,
    },
    Journal {
        broker: Arc<IggyTransport>,
        group: Arc<str>,
    },
}

enum TopicDelivery {
    Outbox(IggyModuleDelivery),
    Journal(IggyModuleConsumer),
}

impl TopicDelivery {
    async fn shutdown(&self) -> rustok_core::Result<()> {
        match self {
            Self::Outbox(delivery) => delivery.shutdown().await,
            Self::Journal(delivery) => delivery.shutdown().await,
        }
    }
}

#[derive(Clone)]
pub(crate) struct IggyModuleDeliveryConfig {
    pub db: DatabaseConnection,
    pub route: IggyModuleDeliveryRoute,
    pub listeners: EventBus,
    pub decorate: Arc<DeliveryDecorator>,
}

/// Opens the host's module cursors for a PostgreSQL journal broker route.
/// The caller owns the broker, stop signal and join through the returned handle.
pub async fn start_standalone_iggy_module_delivery(
    db: DatabaseConnection,
    broker: Arc<IggyTransport>,
    group: Arc<str>,
    listeners: EventBus,
    decorate: impl Fn(Arc<dyn EventTransport>) -> Arc<dyn EventTransport> + Send + Sync + 'static,
    stop: watch::Receiver<bool>,
) -> Result<IggyModuleDeliveryWorkerHandle> {
    IggyModuleDeliveryConfig {
        db,
        route: IggyModuleDeliveryRoute::Journal { broker, group },
        listeners,
        decorate: Arc::new(decorate),
    }
    .start(stop)
    .await
}

/// Supervises the retained PostgreSQL slot independently of Iggy module effects.
/// The caller owns the broker and waits for this task before closing it.
pub async fn start_iggy_journal_publisher(
    transport: Arc<PostgresJournalTransport>,
    replication: ReplicationConfig,
    broker: Arc<IggyTransport>,
    batch_size: NonZeroUsize,
    checkpoint_interval: Duration,
    mut stop: watch::Receiver<bool>,
) -> Result<IggyJournalPublisherHandle> {
    if !may_admit_next_worker_operation(&stop) {
        return Err(journal_start_error("server shutdown requested"));
    }
    if tokio::time::Instant::now()
        .checked_add(checkpoint_interval)
        .is_none()
    {
        return Err(journal_start_error("invalid checkpoint interval"));
    }
    let mut publisher = transport
        .open_publisher(replication.clone(), broker.clone())
        .await
        .map_err(journal_start_error)?;
    if !may_admit_next_worker_operation(&stop) {
        publisher.shutdown().await.map_err(journal_start_error)?;
        return Err(journal_start_error("server shutdown requested"));
    }
    let ready = Arc::new(AtomicBool::new(true));
    let task_ready = ready.clone();
    let task = tokio::spawn(async move {
        loop {
            let result = publisher
                .run(batch_size, checkpoint_interval, stop.clone())
                .await;
            task_ready.store(false, Ordering::Release);
            if !may_admit_next_worker_operation(&stop) {
                return result;
            }
            match result {
                Err(error) => tracing::warn!(%error, "Iggy journal publisher disconnected"),
                Ok(()) => {
                    return Err(rustok_core::Error::External(
                        "Iggy journal publisher stopped before shutdown".into(),
                    ));
                }
            }
            loop {
                if wait_for_worker_retry_or_stop(RECONCILE_INTERVAL, &mut stop).await {
                    return Ok(());
                }
                match transport
                    .open_publisher(replication.clone(), broker.clone())
                    .await
                {
                    Ok(opened) => {
                        publisher = opened;
                        task_ready.store(true, Ordering::Release);
                        break;
                    }
                    Err(error) => {
                        tracing::warn!(%error, "Could not reopen the Iggy journal publisher")
                    }
                }
            }
        }
    });
    Ok(IggyJournalPublisherHandle { task, ready })
}

fn journal_start_error(error: impl std::fmt::Display) -> Error {
    Error::Message(format!("Iggy journal publisher startup failed: {error}"))
}

pub struct IggyJournalPublisherHandle {
    task: JoinHandle<rustok_core::Result<()>>,
    ready: Arc<AtomicBool>,
}

impl IggyJournalPublisherHandle {
    pub fn is_ready(&self) -> bool {
        !self.task.is_finished() && self.ready.load(Ordering::Acquire)
    }

    pub fn into_task(self) -> JoinHandle<rustok_core::Result<()>> {
        self.task
    }
}

impl IggyModuleDeliveryConfig {
    async fn group(&self) -> rustok_core::Result<Arc<str>> {
        match &self.route {
            IggyModuleDeliveryRoute::Outbox { target, .. } => {
                Ok(IggyCutover::module_group(&self.db, target).await?.into())
            }
            IggyModuleDeliveryRoute::Journal { group, .. } => Ok(group.clone()),
        }
    }

    async fn initialize_route(&self, group: &str) -> rustok_core::Result<()> {
        if let IggyModuleDeliveryRoute::Outbox {
            target,
            legacy_route,
        } = &self.route
        {
            IggyCutover::new(&self.db, legacy_route, target, group)?
                .ensure_initialized()
                .await?;
        }
        Ok(())
    }

    async fn open(
        &self,
        group: &str,
        topic: &str,
        event_types: &[String],
    ) -> rustok_core::Result<TopicDelivery> {
        match &self.route {
            IggyModuleDeliveryRoute::Outbox { target, .. } => Ok(TopicDelivery::Outbox(
                IggyModuleDelivery::open_with_delivery(
                    self.db.clone(),
                    target,
                    topic,
                    group,
                    event_types,
                    self.listeners.clone(),
                    |target| (self.decorate)(target),
                )
                .await?,
            )),
            IggyModuleDeliveryRoute::Journal { broker, .. } => Ok(TopicDelivery::Journal(
                IggyModuleConsumer::open(
                    self.db.clone(),
                    broker,
                    group,
                    topic,
                    self.listeners.clone(),
                    |target| (self.decorate)(target),
                )
                .await?,
            )),
        }
    }

    pub async fn start(
        &self,
        stop: watch::Receiver<bool>,
    ) -> Result<IggyModuleDeliveryWorkerHandle> {
        if !may_admit_next_worker_operation(&stop) {
            return Err(start_error("server shutdown requested"));
        }
        self.listeners
            .ensure_local_listeners_running()
            .map_err(start_error)?;
        let group = self.group().await.map_err(start_error)?;
        self.initialize_route(&group).await.map_err(start_error)?;

        let mut topics = BTreeMap::<_, Vec<_>>::new();
        for schema in event_schemas() {
            topics
                .entry(event_topic(schema.event_type))
                .or_default()
                .push(schema.event_type.to_owned());
        }
        let mut opened = Vec::new();
        for (topic, event_types) in topics {
            if !may_admit_next_worker_operation(&stop) {
                close_opened(opened).await;
                return Err(start_error("server shutdown requested"));
            }
            match self.open(&group, topic, &event_types).await {
                Ok(delivery) => opened.push((topic, event_types, delivery)),
                Err(error) => {
                    close_opened(opened).await;
                    return Err(start_error(error));
                }
            }
        }
        if !may_admit_next_worker_operation(&stop) {
            close_opened(opened).await;
            return Err(start_error("server shutdown requested"));
        }
        let ready: Vec<_> = opened
            .iter()
            .map(|_| Arc::new(AtomicBool::new(true)))
            .collect();
        let topic_states = ready.clone();
        let failed = Arc::new(AtomicBool::new(false));
        let task_failed = failed.clone();
        let config = self.clone();
        let task = tokio::spawn(async move {
            let mut tasks = JoinSet::new();
            for ((topic, event_types, delivery), ready) in opened.into_iter().zip(topic_states) {
                tasks.spawn(run_topic(
                    config.clone(),
                    group.clone(),
                    topic,
                    event_types,
                    delivery,
                    ready,
                    stop.clone(),
                ));
            }
            while let Some(result) = tasks.join_next().await {
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        task_failed.store(true, Ordering::Release);
                        tracing::error!(%error, "Iggy module delivery shutdown failed");
                    }
                    Err(error) => {
                        tracing::error!(%error, "Iggy module delivery topic task failed");
                        task_failed.store(true, Ordering::Release);
                    }
                }
            }
        });
        Ok(IggyModuleDeliveryWorkerHandle {
            task,
            ready,
            failed,
        })
    }
}

fn start_error(error: impl std::fmt::Display) -> Error {
    Error::Message(format!("Iggy module delivery startup failed: {error}"))
}

async fn close_opened(opened: Vec<(&str, Vec<String>, TopicDelivery)>) {
    for (topic, _, delivery) in opened {
        if let Err(error) = delivery.shutdown().await {
            tracing::error!(topic, %error, "Could not close Iggy cursor after startup failure");
        }
    }
}

pub struct IggyModuleDeliveryWorkerHandle {
    task: JoinHandle<()>,
    ready: Vec<Arc<AtomicBool>>,
    failed: Arc<AtomicBool>,
}

impl IggyModuleDeliveryWorkerHandle {
    pub fn is_ready(&self) -> bool {
        !self.task.is_finished()
            && !self.failed.load(Ordering::Acquire)
            && self.ready.iter().all(|ready| ready.load(Ordering::Acquire))
    }

    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    pub fn into_task(self) -> (JoinHandle<()>, Arc<AtomicBool>) {
        (self.task, self.failed)
    }
}

async fn run_topic(
    config: IggyModuleDeliveryConfig,
    group: Arc<str>,
    topic: &'static str,
    event_types: Vec<String>,
    mut delivery: TopicDelivery,
    ready: Arc<AtomicBool>,
    mut stop: watch::Receiver<bool>,
) -> rustok_core::Result<()> {
    loop {
        let result = match &mut delivery {
            TopicDelivery::Outbox(delivery) => {
                consume_outbox_topic(delivery, &ready, &mut stop).await
            }
            TopicDelivery::Journal(delivery) => {
                ready.store(true, Ordering::Release);
                delivery.consume_until_stop(&mut stop).await
            }
        };
        ready.store(false, Ordering::Release);
        let close = delivery.shutdown().await;
        drop(delivery);
        let Err(error) = result else {
            return close;
        };
        if let Err(error) = close {
            tracing::warn!(topic, %error, "Could not close the failed Iggy cursor cleanly");
        }
        tracing::warn!(topic, %error, "Iggy module delivery paused and will reopen its cursor");
        loop {
            if wait_for_worker_retry_or_stop(RECONCILE_INTERVAL, &mut stop).await {
                return Ok(());
            }
            match reopen_topic(&config, &group, topic, &event_types).await {
                Ok(opened) => {
                    delivery = opened;
                    break;
                }
                Err(error) => tracing::warn!(topic, %error, "Could not reopen Iggy module cursor"),
            }
        }
    }
}

async fn reopen_topic(
    config: &IggyModuleDeliveryConfig,
    group: &str,
    topic: &'static str,
    event_types: &[String],
) -> rustok_core::Result<TopicDelivery> {
    config.initialize_route(group).await?;
    config.open(group, topic, event_types).await
}

async fn consume_outbox_topic(
    delivery: &mut IggyModuleDelivery,
    ready: &AtomicBool,
    stop: &mut watch::Receiver<bool>,
) -> rustok_core::Result<()> {
    let mut reconcile = tokio::time::Instant::now() + RECONCILE_INTERVAL;
    while may_admit_next_worker_operation(stop) {
        if tokio::time::Instant::now() >= reconcile {
            delivery.reconcile().await?;
            reconcile = tokio::time::Instant::now() + RECONCILE_INTERVAL;
        }
        if !may_admit_next_worker_operation(stop) {
            break;
        }
        let processed = delivery.poll_next(POLL_TIMEOUT).await?;
        ready.store(true, Ordering::Release);
        if !processed && wait_for_worker_retry_or_stop(Duration::from_millis(100), stop).await {
            break;
        }
    }
    Ok(())
}
