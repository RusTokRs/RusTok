use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};
use rustok_notifications::{
    DEFAULT_NOTIFICATION_FANOUT_BATCH_SIZE, DEFAULT_NOTIFICATION_FANOUT_PAGE_SIZE,
    NotificationError, NotificationFanoutJobWorkItem, NotificationFanoutPolicyDeferral,
    NotificationFanoutSourceWorkItem, NotificationFanoutWorker,
};
use sea_orm::DatabaseConnection;
use tokio::task::JoinHandle;

use crate::error::{Error, Result};
use crate::services::app_lifecycle::DirectWorkerRegistrationLock;
use crate::services::effective_module_policy::EffectiveModulePolicyService;
use crate::services::server_runtime_context::published_worker_running;
use crate::services::server_runtime_context::{
    ServerRuntimeContext, ServerRuntimeStartReservation,
};
use crate::services::stop_handle::{StopHandle, may_admit_next_worker_operation};

pub const NOTIFICATION_FANOUT_WORKER_ENABLED_ENV: &str =
    "RUSTOK_NOTIFICATIONS_FANOUT_WORKER_ENABLED";
const FANOUT_POLL_INTERVAL: Duration = Duration::from_millis(500);
const NOTIFICATIONS_MODULE_SLUG: &str = "notifications";
static NOTIFICATION_FANOUT_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TenantNotificationPolicy {
    Enabled,
    Disabled,
    Unavailable,
}

// Marker owns the entire local bootstrap window, not just the JoinHandle slot.
// It is distinct from the published worker handle so callers cannot race
// while dependencies are being materialized.
struct NotificationFanoutWorkerStartupReservation;

pub struct NotificationFanoutWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl NotificationFanoutWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    /// Await a durable worker's current operation after the shutdown signal.
    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

pub fn start_notification_fanout_worker_if_ready(ctx: &ServerRuntimeContext) -> Result<()> {
    start_notification_fanout_worker(ctx, fanout_worker_enabled_from_environment)
}

fn start_notification_fanout_worker(
    ctx: &ServerRuntimeContext,
    enabled: impl FnOnce() -> bool,
) -> Result<()> {
    if !ctx.settings().runtime.runs_background_workers() {
        return Ok(());
    }
    if published_worker_running::<NotificationFanoutWorkerHandle>(
        ctx,
        "Notification fanout worker",
        NotificationFanoutWorkerHandle::is_finished,
    )? {
        return Ok(());
    }
    if !enabled() {
        tracing::info!(
            variable = NOTIFICATION_FANOUT_WORKER_ENABLED_ENV,
            "Notification fanout worker disabled by explicit runtime flag"
        );
        return Ok(());
    }

    let module_registry =
        ctx.require_worker_owner("notifications", "Notification fanout worker")?;
    ctx.require_runtime_worker::<NotificationFanoutWorkerHandle>();

    let extensions = ctx
        .shared_get::<Arc<ModuleRuntimeExtensions>>()
        .ok_or_else(|| Error::Message("module runtime extensions are unavailable".to_string()))?;
    let source_registry = rustok_notifications::api::notification_source_registry_from_extensions(
        extensions.as_ref(),
    )
    .ok_or_else(|| {
        Error::Message("notification source registry is unavailable for fanout worker".to_string())
    })?;
    if source_registry.is_empty() {
        return Err(Error::Message(
            "Notification fanout worker is enabled but no selected source providers were materialized"
                .to_string(),
        ));
    }
    let stop = StopHandle::ensure(ctx);
    if stop.is_stopping() {
        return Err(Error::Message(
            "notification fanout worker cannot start during server shutdown".to_string(),
        ));
    }
    let Some(reservation) =
        ServerRuntimeStartReservation::try_claim(ctx, NotificationFanoutWorkerStartupReservation)
    else {
        // Another caller is still preparing this worker; a successful return
        // would falsely tell bootstrap it is running if that starter fails.
        if published_worker_running::<NotificationFanoutWorkerHandle>(
            ctx,
            "Notification fanout worker",
            NotificationFanoutWorkerHandle::is_finished,
        )? {
            return Ok(());
        }
        return Err(Error::Message(
            "Notification fanout worker startup is already in progress; retry".to_string(),
        ));
    };
    // Another bootstrap may have committed the worker before this reservation
    // was created by an older caller. Never overwrite an existing JoinHandle.
    if published_worker_running::<NotificationFanoutWorkerHandle>(
        ctx,
        "Notification fanout worker",
        NotificationFanoutWorkerHandle::is_finished,
    )? {
        return Ok(());
    }
    let stop_rx = stop.subscribe();

    let instance_id = NOTIFICATION_FANOUT_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    let worker_id = notification_fanout_worker_id(instance_id);
    let worker = NotificationFanoutWorker::new(
        ctx.db_clone(),
        source_registry,
        worker_id,
        DEFAULT_NOTIFICATION_FANOUT_BATCH_SIZE,
        DEFAULT_NOTIFICATION_FANOUT_PAGE_SIZE,
    )
    .map_err(|error| Error::Message(format!("notification fanout worker is invalid: {error}")))?;

    tracing::info!(
        instance_id,
        batch_size = worker.batch_size(),
        page_size = worker.page_size(),
        "Starting notification fanout worker"
    );
    // The startup reservation fences competing initializers. This separate
    // registration gate closes the last stop-check -> spawn -> publish race
    // against shutdown taking the JoinHandle.
    let registration = DirectWorkerRegistrationLock::ensure(ctx);
    let _registration_guard = registration
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stop.is_stopping() {
        return Err(Error::Message(
            "notification fanout worker startup interrupted by server shutdown".to_string(),
        ));
    }
    ctx.shared_insert(NotificationFanoutWorkerHandle {
        instance_id,
        _handle: tokio::spawn(notification_fanout_worker_loop(
            worker,
            ctx.db_clone(),
            module_registry,
            stop_rx,
        )),
    });
    reservation.commit();
    Ok(())
}

fn notification_fanout_worker_id(instance_id: u64) -> String {
    format!("notification-fanout-{instance_id}-{}", uuid::Uuid::new_v4())
}

async fn notification_fanout_worker_loop(
    worker: NotificationFanoutWorker,
    db: DatabaseConnection,
    module_registry: ModuleRegistry,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!(
                worker_id = worker.worker_id(),
                "Notification fanout worker stopped"
            );
            return;
        }

        let source_work = match worker.claimable_source_inbox_work().await {
            Ok(source_work) => source_work,
            Err(error) => {
                tracing::error!(
                    worker_id = worker.worker_id(),
                    error_code = error.stable_code(),
                    retryable = error.is_retryable(),
                    "Notification fanout worker failed to select source inbox records"
                );
                Vec::new()
            }
        };
        for work in source_work {
            if !may_admit_next_worker_operation(&stop_rx) {
                tracing::info!(
                    worker_id = worker.worker_id(),
                    "Notification fanout worker stopped before next source claim"
                );
                return;
            }
            let source_enabled =
                source_work_is_enabled(&worker, &db, &module_registry, work, &stop_rx).await;
            // Policy lookup can await storage. Its disabled/unavailable
            // branches defer the row durably, so they must also recheck stop.
            if !may_admit_next_worker_operation(&stop_rx) {
                tracing::info!(
                    worker_id = worker.worker_id(),
                    "Notification fanout worker stopped after source policy evaluation"
                );
                return;
            }
            if !source_enabled {
                continue;
            }
            match worker.materialize_source_inbox(work.inbox_id).await {
                Ok(receipt) => tracing::debug!(
                    worker_id = worker.worker_id(),
                    tenant_id = %work.tenant_id,
                    inbox_id = %receipt.inbox_id,
                    status = ?receipt.status,
                    fanout_job_id = ?receipt.fanout_job_id,
                    replayed = receipt.replayed,
                    "Notification source inbox record materialized"
                ),
                Err(NotificationError::LeaseUnavailable) => tracing::debug!(
                    worker_id = worker.worker_id(),
                    tenant_id = %work.tenant_id,
                    inbox_id = %work.inbox_id,
                    "Notification source inbox lease lost to another worker"
                ),
                Err(error) => tracing::warn!(
                    worker_id = worker.worker_id(),
                    tenant_id = %work.tenant_id,
                    inbox_id = %work.inbox_id,
                    error_code = error.stable_code(),
                    retryable = error.is_retryable(),
                    "Notification source materialization returned a durable service error"
                ),
            }
        }

        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!(
                worker_id = worker.worker_id(),
                "Notification fanout worker stopped before selecting fanout jobs"
            );
            return;
        }

        let job_work = match worker.claimable_fanout_job_work().await {
            Ok(job_work) => job_work,
            Err(error) => {
                tracing::error!(
                    worker_id = worker.worker_id(),
                    error_code = error.stable_code(),
                    retryable = error.is_retryable(),
                    "Notification fanout worker failed to select fanout jobs"
                );
                Vec::new()
            }
        };
        for work in job_work {
            if !may_admit_next_worker_operation(&stop_rx) {
                tracing::info!(
                    worker_id = worker.worker_id(),
                    "Notification fanout worker stopped before next job claim"
                );
                return;
            }
            let job_enabled =
                job_work_is_enabled(&worker, &db, &module_registry, work, &stop_rx).await;
            // Respect shutdown even when a delayed tenant-policy lookup
            // completed after the preceding loop-entry stop check.
            if !may_admit_next_worker_operation(&stop_rx) {
                tracing::info!(
                    worker_id = worker.worker_id(),
                    "Notification fanout worker stopped after job policy evaluation"
                );
                return;
            }
            if !job_enabled {
                continue;
            }
            match worker.process_fanout_job(work.job_id).await {
                Ok(page) => tracing::debug!(
                    worker_id = worker.worker_id(),
                    tenant_id = %work.tenant_id,
                    job_id = %page.job_id,
                    candidates = page.candidates,
                    inserted_items = page.inserted_items,
                    completed = page.completed,
                    "Notification fanout page processed"
                ),
                Err(NotificationError::LeaseUnavailable) => tracing::debug!(
                    worker_id = worker.worker_id(),
                    tenant_id = %work.tenant_id,
                    job_id = %work.job_id,
                    "Notification fanout job lease lost to another worker"
                ),
                Err(error) => tracing::warn!(
                    worker_id = worker.worker_id(),
                    tenant_id = %work.tenant_id,
                    job_id = %work.job_id,
                    error_code = error.stable_code(),
                    retryable = error.is_retryable(),
                    "Notification fanout page returned a durable service error"
                ),
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(FANOUT_POLL_INTERVAL) => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    tracing::info!(worker_id = worker.worker_id(), "Notification fanout worker received shutdown signal");
                    return;
                }
            }
        }
    }
}

async fn source_work_is_enabled(
    worker: &NotificationFanoutWorker,
    db: &DatabaseConnection,
    module_registry: &ModuleRegistry,
    work: NotificationFanoutSourceWorkItem,
    stop_rx: &tokio::sync::watch::Receiver<bool>,
) -> bool {
    let policy = tenant_notification_policy(db, module_registry, work.tenant_id).await;
    if !may_admit_next_worker_operation(stop_rx) {
        return false;
    }
    match policy {
        TenantNotificationPolicy::Enabled => true,
        TenantNotificationPolicy::Disabled => {
            defer_source_work(
                worker,
                work,
                NotificationFanoutPolicyDeferral::TenantDisabled,
            )
            .await;
            false
        }
        TenantNotificationPolicy::Unavailable => {
            defer_source_work(
                worker,
                work,
                NotificationFanoutPolicyDeferral::PolicyUnavailable,
            )
            .await;
            false
        }
    }
}

async fn job_work_is_enabled(
    worker: &NotificationFanoutWorker,
    db: &DatabaseConnection,
    module_registry: &ModuleRegistry,
    work: NotificationFanoutJobWorkItem,
    stop_rx: &tokio::sync::watch::Receiver<bool>,
) -> bool {
    let policy = tenant_notification_policy(db, module_registry, work.tenant_id).await;
    if !may_admit_next_worker_operation(stop_rx) {
        return false;
    }
    match policy {
        TenantNotificationPolicy::Enabled => true,
        TenantNotificationPolicy::Disabled => {
            defer_job_work(
                worker,
                work,
                NotificationFanoutPolicyDeferral::TenantDisabled,
            )
            .await;
            false
        }
        TenantNotificationPolicy::Unavailable => {
            defer_job_work(
                worker,
                work,
                NotificationFanoutPolicyDeferral::PolicyUnavailable,
            )
            .await;
            false
        }
    }
}

async fn defer_source_work(
    worker: &NotificationFanoutWorker,
    work: NotificationFanoutSourceWorkItem,
    reason: NotificationFanoutPolicyDeferral,
) {
    match worker.defer_source_inbox(work, reason).await {
        Ok(()) => tracing::debug!(
            worker_id = worker.worker_id(),
            tenant_id = %work.tenant_id,
            inbox_id = %work.inbox_id,
            reason = ?reason,
            "Notification source work deferred by tenant policy"
        ),
        Err(NotificationError::LeaseUnavailable) => tracing::debug!(
            worker_id = worker.worker_id(),
            tenant_id = %work.tenant_id,
            inbox_id = %work.inbox_id,
            "Notification source deferral lost to concurrent claim"
        ),
        Err(error) => tracing::warn!(
            worker_id = worker.worker_id(),
            tenant_id = %work.tenant_id,
            inbox_id = %work.inbox_id,
            error_code = error.stable_code(),
            "Notification source tenant-policy deferral failed"
        ),
    }
}

async fn defer_job_work(
    worker: &NotificationFanoutWorker,
    work: NotificationFanoutJobWorkItem,
    reason: NotificationFanoutPolicyDeferral,
) {
    match worker.defer_fanout_job(work, reason).await {
        Ok(()) => tracing::debug!(
            worker_id = worker.worker_id(),
            tenant_id = %work.tenant_id,
            job_id = %work.job_id,
            reason = ?reason,
            "Notification fanout job deferred by tenant policy"
        ),
        Err(NotificationError::LeaseUnavailable) => tracing::debug!(
            worker_id = worker.worker_id(),
            tenant_id = %work.tenant_id,
            job_id = %work.job_id,
            "Notification job deferral lost to concurrent claim"
        ),
        Err(error) => tracing::warn!(
            worker_id = worker.worker_id(),
            tenant_id = %work.tenant_id,
            job_id = %work.job_id,
            error_code = error.stable_code(),
            "Notification job tenant-policy deferral failed"
        ),
    }
}

async fn tenant_notification_policy(
    db: &DatabaseConnection,
    module_registry: &ModuleRegistry,
    tenant_id: uuid::Uuid,
) -> TenantNotificationPolicy {
    match EffectiveModulePolicyService::is_enabled(
        db,
        module_registry,
        tenant_id,
        NOTIFICATIONS_MODULE_SLUG,
    )
    .await
    {
        Ok(true) => TenantNotificationPolicy::Enabled,
        Ok(false) => {
            tracing::debug!(
                tenant_id = %tenant_id,
                module_slug = NOTIFICATIONS_MODULE_SLUG,
                "Notification fanout skipped because tenant capability is disabled"
            );
            TenantNotificationPolicy::Disabled
        }
        Err(_error) => {
            tracing::warn!(
                tenant_id = %tenant_id,
                module_slug = NOTIFICATIONS_MODULE_SLUG,
                error_code = "notification_tenant_policy_lookup_failed",
                "Notification fanout policy lookup failed closed"
            );
            TenantNotificationPolicy::Unavailable
        }
    }
}

fn fanout_worker_enabled_from_environment() -> bool {
    match std::env::var(NOTIFICATION_FANOUT_WORKER_ENABLED_ENV) {
        Ok(value) => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "" | "0" | "false" | "no" | "off" => false,
            _ => {
                tracing::warn!(
                    variable = NOTIFICATION_FANOUT_WORKER_ENABLED_ENV,
                    value,
                    "Invalid notification fanout worker flag; keeping worker disabled"
                );
                false
            }
        },
        Err(std::env::VarError::NotPresent) => false,
        Err(_error) => {
            tracing::warn!(
                variable = NOTIFICATION_FANOUT_WORKER_ENABLED_ENV,
                "Notification fanout worker flag is unreadable; keeping worker disabled"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::notification_fanout_worker_id;

    #[test]
    fn explicit_fanout_requires_selected_owner_and_nonempty_source_registry() {
        use super::{NotificationFanoutWorkerHandle, start_notification_fanout_worker};
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};
        use std::sync::Arc;

        for selected in [false, true] {
            let ctx = ServerRuntimeContext::new(
                sea_orm::DatabaseConnection::default(),
                crate::common::settings::RustokSettings::default(),
            );
            let registry = if selected {
                ModuleRegistry::new().register(rustok_notifications::NotificationsModule)
            } else {
                ModuleRegistry::new()
            };
            ctx.shared_insert(registry.clone());
            ctx.shared_insert(Arc::new(ModuleRuntimeExtensions::default()));
            assert!(start_notification_fanout_worker(&ctx, || false).is_ok());
            assert!(!ctx.runtime_worker_required::<NotificationFanoutWorkerHandle>());
            assert!(start_notification_fanout_worker(&ctx, || true).is_err());
            assert!(!ctx.shared_contains::<NotificationFanoutWorkerHandle>());

            let extensions = registry.build_runtime_extensions().unwrap();
            ctx.shared_insert(Arc::new(extensions));
            let error = start_notification_fanout_worker(&ctx, || true).unwrap_err();
            if selected {
                assert!(
                    error
                        .to_string()
                        .contains("no selected source providers were materialized")
                );
                assert!(ctx.runtime_worker_required::<NotificationFanoutWorkerHandle>());
            }
            assert!(!ctx.shared_contains::<NotificationFanoutWorkerHandle>());
        }
    }

    #[test]
    fn fanout_lease_owner_ids_are_unique_even_when_local_instance_ids_match() {
        let first = notification_fanout_worker_id(1);
        let second = notification_fanout_worker_id(1);

        assert_ne!(first, second);
        assert!(first.starts_with("notification-fanout-1-"));
        assert!(
            first.len() <= 191,
            "owner identity must fit the module contract"
        );
    }
}
