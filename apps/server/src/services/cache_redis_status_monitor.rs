use std::sync::Arc;
use std::time::Duration;

use rustok_cache::CacheService;
use tokio::task::JoinHandle;

use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};

struct CacheStatusMonitorRuntime {
    task: std::sync::Mutex<Option<JoinHandle<()>>>,
    required: bool,
}

impl CacheStatusMonitorRuntime {
    fn is_running(&self) -> bool {
        if !self.required {
            return true;
        }
        self.task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }

    fn abort(&self) {
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            task.abort();
        }
    }

    fn take_task(&self) -> Option<JoinHandle<()>> {
        self.task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

impl Drop for CacheStatusMonitorRuntime {
    fn drop(&mut self) {
        if let Some(task) = self
            .task
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            task.abort();
        }
    }
}

#[derive(Clone)]
pub struct CacheStatusMonitorHandle(Arc<CacheStatusMonitorRuntime>);

impl CacheStatusMonitorHandle {
    fn new(task: Option<JoinHandle<()>>) -> Self {
        let required = task.is_some();
        Self(Arc::new(CacheStatusMonitorRuntime {
            task: std::sync::Mutex::new(task),
            required,
        }))
    }

    pub fn is_running(&self) -> bool {
        self.0.is_running()
    }

    pub(crate) fn take_task(&self) -> Option<JoinHandle<()>> {
        self.0.take_task()
    }

    fn abort(&self) {
        self.0.abort();
    }

    #[cfg(test)]
    fn abort_for_test(&self) {
        self.abort();
    }
}

#[derive(Clone, Default)]
struct CacheStatusMonitorStartLock(Arc<tokio::sync::Mutex<Vec<JoinHandle<()>>>>);

pub async fn start_cache_status_monitor(ctx: &ServerRuntimeContext, cache: CacheService) {
    ctx.shared_insert_if_absent(CacheStatusMonitorStartLock::default());
    let Some(start_lock) = ctx.shared_get::<CacheStatusMonitorStartLock>() else {
        tracing::error!("Cache backend status monitor start lock is unavailable");
        return;
    };
    let stop = StopHandle::ensure(ctx);
    let Some(mut start_guard) = await_worker_startup_or_stop(&stop, start_lock.0.lock()).await
    else {
        return;
    };

    if let Some(existing) = ctx.shared_get::<CacheStatusMonitorHandle>() {
        if existing.is_running() {
            return;
        }
        tracing::warn!("Cache backend status monitor stopped; replacing runtime");
        existing.abort();
        if let Some(task) = existing.take_task() {
            task.abort();
            start_guard.push(task);
        }
    }
    if !crate::services::stop_handle::join_retiring_listener_tasks(
        &stop,
        &mut start_guard,
        "Cache backend status monitor",
    )
    .await
    {
        return;
    }

    let Some(prepared) =
        await_worker_startup_or_stop(&stop, cache.prepare_backend_status_monitor()).await
    else {
        return;
    };
    let task = prepared.start(stop.subscribe());

    ctx.shared_insert(CacheStatusMonitorHandle::new(task));
}

pub(crate) async fn take_tasks_for_shutdown(ctx: &ServerRuntimeContext) -> Vec<JoinHandle<()>> {
    let start_lock = ctx.shared_get_or_insert_with(CacheStatusMonitorStartLock::default);
    let mut start_guard =
        match tokio::time::timeout(Duration::from_secs(5), start_lock.0.lock()).await {
            Ok(guard) => guard,
            Err(_) => {
                tracing::warn!(
                    "Timed out waiting for Cache backend status monitor startup during shutdown"
                );
                crate::services::app_lifecycle::record_runtime_shutdown_failure(
                    ctx,
                    "Cache backend status startup barrier",
                );
                return Vec::new();
            }
        };
    let mut tasks = std::mem::take(&mut *start_guard);
    if let Some(worker) = ctx.shared_take::<CacheStatusMonitorHandle>() {
        tasks.extend(worker.take_task());
    }
    tasks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shutdown_collects_retiring_and_current_monitor_tasks() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let start_lock = ctx.shared_get_or_insert_with(CacheStatusMonitorStartLock::default);
        let retired = tokio::spawn(std::future::pending::<()>());
        retired.abort();
        start_lock.0.lock().await.push(retired);
        ctx.shared_insert(CacheStatusMonitorHandle::new(Some(tokio::spawn(
            std::future::pending::<()>(),
        ))));
        let tasks = take_tasks_for_shutdown(&ctx).await;
        assert_eq!(tasks.len(), 2);
        for task in tasks {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        }
        assert!(take_tasks_for_shutdown(&ctx).await.is_empty());
    }

    #[tokio::test]
    async fn monitor_handle_reports_terminal_tasks() {
        let handle = CacheStatusMonitorHandle::new(Some(tokio::spawn(async {
            std::future::pending::<()>().await;
        })));
        assert!(handle.is_running());
        handle.abort_for_test();
        tokio::time::timeout(Duration::from_secs(1), async {
            while handle.is_running() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("aborted task terminates");
        assert!(!handle.is_running());
    }
}
