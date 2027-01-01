use std::collections::BTreeMap;
use std::future::Future;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::module_consumer::IggyModuleConsumer;
use rustok_core::events::{EventBus, EventTransport};
use rustok_events::event_schemas;
use rustok_iggy::IggyTransport;
use rustok_iggy::postgres_journal::{
    JOURNAL_MODULE_GROUP, PostgresJournalTransport, ReplicationConfig,
};
use rustok_iggy::producer::event_topic;
#[cfg(feature = "profile-control")]
use rustok_outbox_ports::{
    BoxedHistoricalCursor, HistoricalRouteIdentity, HistoricalTopicScope,
    OutboxHistoricalCursorPort, SharedHistoricalRoute, validate_historical_group,
};
use sea_orm::DatabaseConnection;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

use rustok_core::{Error, Result};
use rustok_runtime::{may_admit_next_worker_operation, wait_for_worker_retry_or_stop};

#[cfg(feature = "profile-control")]
const POLL_TIMEOUT: Duration = Duration::from_secs(1);
const RECONCILE_INTERVAL: Duration = Duration::from_secs(5);

type DeliveryDecorator = dyn Fn(Arc<dyn EventTransport>) -> Arc<dyn EventTransport> + Send + Sync;

#[derive(Clone)]
pub enum IggyModuleDeliveryRoute {
    #[cfg(feature = "profile-control")]
    Outbox {
        identity: HistoricalRouteIdentity,
        delivery: SharedHistoricalRoute<watch::Receiver<bool>>,
    },
    Journal {
        broker: Arc<IggyTransport>,
        group: Arc<str>,
    },
}

enum TopicDelivery {
    #[cfg(feature = "profile-control")]
    Outbox(BoxedHistoricalCursor<watch::Receiver<bool>>),
    Journal(IggyModuleConsumer),
}

impl TopicDelivery {
    async fn shutdown(&self) -> rustok_core::Result<()> {
        match self {
            #[cfg(feature = "profile-control")]
            Self::Outbox(delivery) => delivery.shutdown().await.map_err(historical_error),
            Self::Journal(delivery) => delivery.shutdown().await,
        }
    }
}

#[derive(Clone)]
pub struct IggyModuleDeliveryConfig {
    pub db: DatabaseConnection,
    pub route: IggyModuleDeliveryRoute,
    pub listeners: EventBus,
    pub decorate: Arc<DeliveryDecorator>,
}

/// Compose the canonical module consumer route for standalone Iggy.
pub fn journal_module_delivery(
    db: &DatabaseConnection,
    broker: Arc<IggyTransport>,
    listeners: EventBus,
    decorate: impl Fn(Arc<dyn EventTransport>) -> Arc<dyn EventTransport> + Send + Sync + 'static,
) -> IggyModuleDeliveryConfig {
    IggyModuleDeliveryConfig {
        db: db.clone(),
        route: IggyModuleDeliveryRoute::Journal {
            broker,
            group: JOURNAL_MODULE_GROUP.into(),
        },
        listeners,
        decorate: Arc::new(decorate),
    }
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
    let task =
        tokio::spawn(async move {
            loop {
                let result = publisher
                    .run(batch_size, checkpoint_interval, stop.clone())
                    .await;
                task_ready.store(false, Ordering::Release);
                if !may_admit_next_worker_operation(&stop) {
                    return result;
                }
                let error = match result {
                    Err(error) => error,
                    Ok(()) => {
                        return Err(Error::External(
                            "Iggy journal publisher stopped before shutdown".into(),
                        ));
                    }
                };
                tracing::warn!(%error, "Iggy journal publisher disconnected");
                // run() includes reader shutdown. Preserve its error until an
                // admitted replacement actually supersedes the failed reader.
                let Some(opened) = reopen_until_stopped(
                &mut stop,
                RECONCILE_INTERVAL,
                Err(error),
                || {
                    let transport = transport.clone();
                    let replication = replication.clone();
                    let broker = broker.clone();
                    async move {
                        let result = transport.open_publisher(replication, broker).await;
                        if let Err(error) = &result {
                            tracing::warn!(%error, "Could not reopen the Iggy journal publisher");
                        }
                        result
                    }
                },
                |publisher| async move { publisher.shutdown().await },
            ).await? else {
                return Ok(());
            };
                publisher = opened;
                task_ready.store(true, Ordering::Release);
            }
        });
    Ok(IggyJournalPublisherHandle { task, ready })
}

fn journal_start_error(error: impl std::fmt::Display) -> Error {
    Error::External(format!("Iggy journal publisher startup failed: {error}"))
}

pub struct IggyJournalPublisherHandle {
    task: JoinHandle<rustok_core::Result<()>>,
    ready: Arc<AtomicBool>,
}

impl IggyJournalPublisherHandle {
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    pub fn is_ready(&self) -> bool {
        !self.task.is_finished() && self.ready.load(Ordering::Acquire)
    }

    pub fn into_task(self) -> JoinHandle<rustok_core::Result<()>> {
        self.task
    }
}

#[derive(Clone)]
pub struct IggyJournalPublisherConfig {
    pub transport: Arc<PostgresJournalTransport>,
    pub replication: ReplicationConfig,
    pub broker: Arc<IggyTransport>,
}

impl IggyJournalPublisherConfig {
    pub async fn start(&self, stop: watch::Receiver<bool>) -> Result<IggyJournalPublisherHandle> {
        start_iggy_journal_publisher(
            self.transport.clone(),
            self.replication.clone(),
            self.broker.clone(),
            NonZeroUsize::new(128).expect("positive journal batch size"),
            Duration::from_millis(25),
            stop,
        )
        .await
    }
}

impl IggyModuleDeliveryConfig {
    async fn group(&self) -> rustok_core::Result<Arc<str>> {
        match &self.route {
            #[cfg(feature = "profile-control")]
            IggyModuleDeliveryRoute::Outbox { delivery, .. } => {
                let group = delivery.group().await.map_err(historical_error)?;
                validate_historical_group(&group).map_err(historical_error)?;
                Ok(group.into())
            }
            IggyModuleDeliveryRoute::Journal { group, .. } => Ok(group.clone()),
        }
    }

    async fn initialize_route(&self, group: &str) -> rustok_core::Result<()> {
        match &self.route {
            #[cfg(feature = "profile-control")]
            IggyModuleDeliveryRoute::Outbox { delivery, .. } => {
                validate_historical_group(group).map_err(historical_error)?;
                delivery.initialize(group).await.map_err(historical_error)?;
            }
            IggyModuleDeliveryRoute::Journal { .. } => {
                // Journal admission is owned by the publisher.
                let _ = group;
            }
        }
        Ok(())
    }

    async fn open(
        &self,
        group: &str,
        topic: &str,
        event_types: &[String],
    ) -> rustok_core::Result<TopicDelivery> {
        #[cfg(not(feature = "profile-control"))]
        let _ = event_types;
        match &self.route {
            #[cfg(feature = "profile-control")]
            IggyModuleDeliveryRoute::Outbox { identity, delivery } => {
                let scope = HistoricalTopicScope {
                    route: identity.clone(),
                    group: group.into(),
                    topic: topic.into(),
                    event_types: event_types.to_vec(),
                };
                scope.validate().map_err(historical_error)?;
                let selected = delivery.open(&scope).await.map_err(historical_error)?;
                if selected.scope != scope {
                    // Opening joined a broker cursor; never discard it on mismatched proof.
                    let cleanup = selected.cursor.shutdown().await;
                    let message = "Outbox historical cursor returned a different group, topic, route or event inventory";
                    return Err(Error::External(match cleanup {
                        Ok(()) => message.into(),
                        Err(error) => format!("{message}; cursor cleanup failed: {error}"),
                    }));
                }
                Ok(TopicDelivery::Outbox(selected.cursor))
            }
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
        if !may_admit_next_worker_operation(&stop) {
            return Err(start_error("server shutdown requested"));
        }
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
                close_opened(opened)
                    .await
                    .map_err(|error| start_error(format!("server shutdown requested; {error}")))?;
                return Err(start_error("server shutdown requested"));
            }
            match self.open(&group, topic, &event_types).await {
                Ok(delivery) => opened.push((topic, event_types, delivery)),
                Err(error) => {
                    return Err(match close_opened(opened).await {
                        Ok(()) => start_error(error),
                        Err(cleanup) => {
                            start_error(format!("{error}; cursor cleanup failed: {cleanup}"))
                        }
                    });
                }
            }
        }
        if !may_admit_next_worker_operation(&stop) {
            close_opened(opened)
                .await
                .map_err(|error| start_error(format!("server shutdown requested; {error}")))?;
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
            observe_topic_tasks(tasks, &task_failed).await;
        });
        Ok(IggyModuleDeliveryWorkerHandle {
            task,
            ready,
            failed,
        })
    }
}

async fn observe_topic_tasks(mut tasks: JoinSet<rustok_core::Result<()>>, failed: &AtomicBool) {
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                failed.store(true, Ordering::Release);
                tracing::error!(%error, "Iggy module delivery shutdown failed");
            }
            Err(error) => {
                failed.store(true, Ordering::Release);
                tracing::error!(%error, "Iggy module delivery topic task failed");
                // Dropping the JoinSet here would also abort healthy topics,
                // potentially interrupting their admitted work and cursor close.
                // The host still owns their normal shutdown and bounded drain.
            }
        }
    }
}

#[cfg(feature = "profile-control")]
fn historical_error(error: rustok_api::PortError) -> Error {
    Error::External(error.to_string())
}

fn start_error(error: impl std::fmt::Display) -> Error {
    Error::External(format!("Iggy module delivery startup failed: {error}"))
}

async fn close_opened(opened: Vec<(&str, Vec<String>, TopicDelivery)>) -> Result<()> {
    let mut failures = Vec::new();
    for (topic, _, delivery) in opened {
        if let Err(error) = delivery.shutdown().await {
            tracing::error!(topic, %error, "Could not close Iggy cursor after startup failure");
            failures.push(format!("{topic}: {error}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::External(format!(
            "Iggy cursor cleanup incomplete: {}",
            failures.join("; ")
        )))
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
            #[cfg(feature = "profile-control")]
            TopicDelivery::Outbox(delivery) => {
                consume_outbox_topic(delivery.as_mut(), &ready, &mut stop).await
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
        if let Err(error) = &close {
            tracing::warn!(topic, %error, "Could not close the failed Iggy cursor cleanly");
        }
        tracing::warn!(topic, %error, "Iggy module delivery paused and will reopen its cursor");
        let reopen_config = &config;
        let reopen_group = group.as_ref();
        let reopen_types = event_types.as_slice();
        let Some(opened) = reopen_until_stopped(
            &mut stop,
            RECONCILE_INTERVAL,
            close,
            move || async move {
                let result = reopen_topic(reopen_config, reopen_group, topic, reopen_types).await;
                if let Err(error) = &result {
                    tracing::warn!(topic, %error, "Could not reopen Iggy module cursor");
                }
                result
            },
            |cursor| async move { cursor.shutdown().await },
        )
        .await?
        else {
            return Ok(());
        };
        delivery = opened;
    }
}

/// Recover the same admitted transport resource. Opening can have external
/// effects: let it settle, then recheck stop before accepting a replacement.
/// Only an admitted replacement can supersede the previous failure.
async fn reopen_until_stopped<T, F, CloseFuture>(
    stop: &mut watch::Receiver<bool>,
    delay: Duration,
    previous_result: rustok_core::Result<()>,
    mut reopen: impl FnMut() -> F,
    close: impl FnOnce(T) -> CloseFuture,
) -> rustok_core::Result<Option<T>>
where
    F: Future<Output = rustok_core::Result<T>>,
    CloseFuture: Future<Output = rustok_core::Result<()>>,
{
    loop {
        if wait_for_worker_retry_or_stop(delay, stop).await {
            return previous_result.map(|()| None);
        }
        if let Ok(resource) = reopen().await {
            if may_admit_next_worker_operation(stop) {
                return Ok(Some(resource));
            }
            let closed = close(resource).await;
            return match (previous_result, closed) {
                (Ok(()), Ok(())) => Ok(None),
                (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
                (Err(error), Err(cleanup)) => Err(Error::External(format!(
                    "{error}; failed to close replacement after shutdown: {cleanup}"
                ))),
            };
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

#[cfg(feature = "profile-control")]
async fn consume_outbox_topic(
    delivery: &mut dyn OutboxHistoricalCursorPort<Stop = watch::Receiver<bool>>,
    ready: &AtomicBool,
    stop: &mut watch::Receiver<bool>,
) -> rustok_core::Result<()> {
    let mut reconcile = tokio::time::Instant::now() + RECONCILE_INTERVAL;
    while may_admit_next_worker_operation(stop) {
        if tokio::time::Instant::now() >= reconcile {
            delivery.reconcile().await.map_err(historical_error)?;
            reconcile = tokio::time::Instant::now() + RECONCILE_INTERVAL;
        }
        if !may_admit_next_worker_operation(stop) {
            break;
        }
        let processed = delivery
            .poll_next_until_stop(POLL_TIMEOUT, stop)
            .await
            .map_err(historical_error)?;
        ready.store(true, Ordering::Release);
        if !processed && wait_for_worker_retry_or_stop(Duration::from_millis(100), stop).await {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "profile-control")]
    struct TestHistoricalRoute {
        substitute: bool,
        fail_close: bool,
        closed: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[cfg(feature = "profile-control")]
    struct TestHistoricalCursor {
        fail_close: bool,
        closed: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[cfg(feature = "profile-control")]
    #[async_trait::async_trait]
    impl OutboxHistoricalCursorPort for TestHistoricalCursor {
        type Stop = watch::Receiver<bool>;
        async fn poll_next_until_stop(
            &mut self,
            _: Duration,
            _: &mut Self::Stop,
        ) -> std::result::Result<bool, rustok_api::PortError> {
            panic!("cursor must not be polled by open")
        }
        async fn reconcile(&self) -> std::result::Result<(), rustok_api::PortError> {
            Ok(())
        }
        async fn shutdown(&self) -> std::result::Result<(), rustok_api::PortError> {
            self.closed.fetch_add(1, Ordering::SeqCst);
            if self.fail_close {
                Err(rustok_api::PortError::unavailable(
                    "test.close_failed",
                    "close failed",
                ))
            } else {
                Ok(())
            }
        }
    }

    #[cfg(feature = "profile-control")]
    #[async_trait::async_trait]
    impl rustok_outbox_ports::OutboxHistoricalRoutePort for TestHistoricalRoute {
        type Stop = watch::Receiver<bool>;
        async fn group(&self) -> std::result::Result<String, rustok_api::PortError> {
            Ok("selected".into())
        }
        async fn initialize(&self, _: &str) -> std::result::Result<(), rustok_api::PortError> {
            Ok(())
        }
        async fn open(
            &self,
            scope: &HistoricalTopicScope,
        ) -> std::result::Result<
            rustok_outbox_ports::HistoricalCursorRuntime<Self::Stop>,
            rustok_api::PortError,
        > {
            let mut scope = scope.clone();
            if self.substitute {
                scope.group = "foreign".into();
            }
            Ok(rustok_outbox_ports::HistoricalCursorRuntime {
                scope,
                cursor: Box::new(TestHistoricalCursor {
                    fail_close: self.fail_close,
                    closed: self.closed.clone(),
                }),
            })
        }
    }

    #[cfg(feature = "profile-control")]
    #[tokio::test]
    async fn substituted_historical_cursor_is_closed_before_rejection() {
        for (substitute, fail_close) in [(false, false), (true, false), (true, true)] {
            let closed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let config = IggyModuleDeliveryConfig {
                db: DatabaseConnection::default(),
                route: IggyModuleDeliveryRoute::Outbox {
                    identity: HistoricalRouteIdentity::for_fingerprint("test").unwrap(),
                    delivery: Arc::new(TestHistoricalRoute {
                        substitute,
                        fail_close,
                        closed: closed.clone(),
                    }),
                },
                listeners: rustok_core::events::MemoryTransport::with_capacity(8).event_bus(),
                decorate: Arc::new(|target| target),
            };
            let group = config.group().await.unwrap();
            let result = config.open(&group, "domain", &["Event".into()]).await;
            if substitute {
                let Err(error) = result else {
                    panic!("substituted cursor admitted")
                };
                assert!(error.to_string().contains("different group"));
                assert_eq!(
                    error.to_string().contains("cursor cleanup failed"),
                    fail_close
                );
            } else {
                assert_eq!(closed.load(Ordering::SeqCst), 0);
                result.unwrap().shutdown().await.unwrap();
            }
            assert_eq!(closed.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn failed_topic_marks_worker_unready_without_aborting_healthy_topics() {
        let (crash_tx, crash_rx) = tokio::sync::oneshot::channel();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        let failed = Arc::new(AtomicBool::new(false));
        let task_failed = Arc::clone(&failed);
        let task = tokio::spawn(async move {
            let mut topics = JoinSet::new();
            topics.spawn(async move {
                crash_rx.await.expect("trigger topic panic");
                panic!("topic panicked");
            });
            topics.spawn(async move {
                stop_rx.await.expect("host requests healthy topic shutdown");
                closed_tx.send(()).expect("observe healthy topic close");
                Ok(())
            });
            observe_topic_tasks(topics, &task_failed).await;
        });
        // A panicking topic may leave its local ready bit set.
        let handle = IggyModuleDeliveryWorkerHandle {
            task,
            ready: vec![
                Arc::new(AtomicBool::new(true)),
                Arc::new(AtomicBool::new(true)),
            ],
            failed,
        };
        assert!(handle.is_ready());
        crash_tx.send(()).expect("panicking topic remains owned");
        tokio::time::timeout(Duration::from_secs(1), async {
            while handle.is_ready() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("topic failure withdraws readiness");
        assert!(!handle.is_finished(), "healthy topic must stay supervised");
        stop_tx.send(()).expect("healthy topic still admits stop");
        let (task, failed) = handle.into_task();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("supervisor drains healthy topic")
            .expect("supervisor exits normally");
        closed_rx.await.expect("healthy topic completed its close");
        assert!(
            failed.load(Ordering::Acquire),
            "drain retains failure evidence"
        );
    }

    #[tokio::test]
    async fn stop_during_reopen_backoff_preserves_the_cursor_close_failure() {
        let (signal, mut stop) = watch::channel(false);
        let mut recovering = Box::pin(reopen_until_stopped(
            &mut stop,
            Duration::from_secs(60),
            Err(rustok_core::Error::External("cursor close failed".into())),
            || async { panic!("shutdown must not reopen the cursor") },
            |_: ()| async { panic!("no replacement to close") },
        ));
        assert!(futures_util::poll!(&mut recovering).is_pending());
        signal.send(true).unwrap();
        let result: rustok_core::Result<Option<()>> = recovering.await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("cursor close failed")
        );
    }

    #[tokio::test]
    async fn stop_during_backoff_after_a_clean_close_is_not_a_failure() {
        let (signal, mut stop) = watch::channel(true);
        let result: rustok_core::Result<Option<()>> = reopen_until_stopped(
            &mut stop,
            Duration::ZERO,
            Ok(()),
            || async { panic!("shutdown must not reopen the cursor") },
            |_: ()| async { panic!("no replacement to close") },
        )
        .await;
        assert_eq!(result.unwrap(), None);
        drop(signal);
    }

    #[tokio::test]
    async fn stop_during_reopen_closes_replacement_without_admitting_it() {
        for close_failed in [false, true] {
            for previous_failed in [false, true] {
                let (signal, mut stop) = watch::channel(false);
                let closed = std::cell::Cell::new(false);
                let previous_result = if previous_failed {
                    Err(Error::External("previous failure".into()))
                } else {
                    Ok(())
                };
                let result = reopen_until_stopped(
                    &mut stop,
                    Duration::ZERO,
                    previous_result,
                    || {
                        signal.send(true).unwrap();
                        std::future::ready(Ok(42))
                    },
                    |resource| {
                        assert_eq!(resource, 42);
                        closed.set(true);
                        std::future::ready(if close_failed {
                            Err(Error::External("replacement close failed".into()))
                        } else {
                            Ok(())
                        })
                    },
                )
                .await;
                assert!(closed.get());
                if previous_failed || close_failed {
                    let message = result.unwrap_err().to_string();
                    assert_eq!(message.contains("previous failure"), previous_failed);
                    assert_eq!(message.contains("replacement close failed"), close_failed);
                } else {
                    assert_eq!(result.unwrap(), None);
                }
            }
        }
    }

    #[tokio::test]
    async fn closed_stop_channel_during_reopen_closes_replacement() {
        let (signal, mut stop) = watch::channel(false);
        let mut signal = Some(signal);
        let closed = std::cell::Cell::new(false);
        let result = reopen_until_stopped(
            &mut stop,
            Duration::ZERO,
            Ok(()),
            || {
                drop(signal.take());
                std::future::ready(Ok(42))
            },
            |resource| {
                assert_eq!(resource, 42);
                closed.set(true);
                std::future::ready(Ok(()))
            },
        )
        .await
        .unwrap();
        assert!(closed.get());
        assert_eq!(result, None);
    }

    #[tokio::test]
    async fn successful_reopen_returns_the_replacement_for_normal_processing() {
        let (signal, mut stop) = watch::channel(false);
        let mut attempts = 0;
        let result = reopen_until_stopped(
            &mut stop,
            Duration::ZERO,
            Err(rustok_core::Error::External("superseded cursor".into())),
            || {
                attempts += 1;
                std::future::ready(if attempts == 1 {
                    Err(rustok_core::Error::External("retry".into()))
                } else {
                    Ok("replacement")
                })
            },
            |_| async { panic!("admitted replacement must not close") },
        )
        .await
        .unwrap();
        assert_eq!(result, Some("replacement"));
        assert_eq!(attempts, 2);
        drop(signal);
    }
}
