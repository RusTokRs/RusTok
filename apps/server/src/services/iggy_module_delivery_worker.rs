use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustok_core::events::{EventBus, EventTransport};
use rustok_events::event_schemas;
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
pub(crate) struct IggyModuleDeliveryConfig {
    pub db: DatabaseConnection,
    pub target: Arc<IggyBrokerDelivery>,
    pub legacy_route: String,
    pub listeners: EventBus,
    pub decorate: Arc<DeliveryDecorator>,
}

impl IggyModuleDeliveryConfig {
    fn cutover<'a>(&'a self, group: &'a str) -> rustok_core::Result<IggyCutover<'a>> {
        IggyCutover::new(&self.db, &self.legacy_route, &self.target, group)
    }

    async fn open(
        &self,
        group: &str,
        topic: &str,
        event_types: &[String],
    ) -> rustok_core::Result<IggyModuleDelivery> {
        IggyModuleDelivery::open_with_delivery(
            self.db.clone(),
            &self.target,
            topic,
            group,
            event_types,
            self.listeners.clone(),
            |target| (self.decorate)(target),
        )
        .await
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
        let group: Arc<str> = IggyCutover::module_group(&self.db, &self.target)
            .await
            .map_err(start_error)?
            .into();
        self.cutover(&group)
            .map_err(start_error)?
            .ensure_initialized()
            .await
            .map_err(start_error)?;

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
                        return;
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

async fn close_opened(opened: Vec<(&str, Vec<String>, IggyModuleDelivery)>) {
    for (topic, _, delivery) in opened {
        if let Err(error) = delivery.shutdown().await {
            tracing::error!(topic, %error, "Could not close Iggy cursor after startup failure");
        }
    }
}

pub(crate) struct IggyModuleDeliveryWorkerHandle {
    task: JoinHandle<()>,
    ready: Vec<Arc<AtomicBool>>,
    failed: Arc<AtomicBool>,
}

impl IggyModuleDeliveryWorkerHandle {
    pub fn is_ready(&self) -> bool {
        !self.task.is_finished() && self.ready.iter().all(|ready| ready.load(Ordering::Acquire))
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
    mut delivery: IggyModuleDelivery,
    ready: Arc<AtomicBool>,
    mut stop: watch::Receiver<bool>,
) -> rustok_core::Result<()> {
    loop {
        let result = consume_topic(&mut delivery, &ready, &mut stop).await;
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
        let Some(opened) =
            reopen_until_stopped(&mut stop, RECONCILE_INTERVAL, close, move || async move {
                let result = reopen_topic(reopen_config, reopen_group, topic, reopen_types).await;
                if let Err(error) = &result {
                    tracing::warn!(topic, %error, "Could not reopen Iggy module cursor");
                }
                result
            })
            .await?
        else {
            return Ok(());
        };
        delivery = opened;
    }
}

async fn reopen_until_stopped<T, F>(
    stop: &mut watch::Receiver<bool>,
    delay: Duration,
    previous_close: rustok_core::Result<()>,
    mut reopen: impl FnMut() -> F,
) -> rustok_core::Result<Option<T>>
where
    F: Future<Output = rustok_core::Result<T>>,
{
    loop {
        if wait_for_worker_retry_or_stop(delay, stop).await {
            // Without a replacement cursor, this is the terminal close result.
            // Keep it visible to the runtime drain even if the poll also failed.
            return previous_close.map(|()| None);
        }
        if let Ok(cursor) = reopen().await {
            return Ok(Some(cursor));
        }
    }
}

async fn reopen_topic(
    config: &IggyModuleDeliveryConfig,
    group: &str,
    topic: &'static str,
    event_types: &[String],
) -> rustok_core::Result<IggyModuleDelivery> {
    config.cutover(group)?.ensure_initialized().await?;
    config.open(group, topic, event_types).await
}

async fn consume_topic(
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


#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stop_during_reopen_backoff_preserves_the_cursor_close_failure() {
        let (signal, mut stop) = watch::channel(false);
        let mut recovering = Box::pin(reopen_until_stopped(
            &mut stop,
            Duration::from_secs(60),
            Err(rustok_core::Error::External("cursor close failed".into())),
            || async { panic!("shutdown must not reopen the cursor") },
        ));
        assert!(futures_util::poll!(&mut recovering).is_pending());
        signal.send(true).unwrap();
        let result: rustok_core::Result<Option<()>> = recovering.await;
        assert!(result.unwrap_err().to_string().contains("cursor close failed"));
    }

    #[tokio::test]
    async fn stop_during_backoff_after_a_clean_close_is_not_a_failure() {
        let (signal, mut stop) = watch::channel(true);
        let result: rustok_core::Result<Option<()>> =
            reopen_until_stopped(&mut stop, Duration::ZERO, Ok(()), || async {
                panic!("shutdown must not reopen the cursor")
            })
            .await;
        assert_eq!(result.unwrap(), None);
        drop(signal);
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
        )
        .await
        .unwrap();
        assert_eq!(result, Some("replacement"));
        assert_eq!(attempts, 2);
        drop(signal);
    }
}
