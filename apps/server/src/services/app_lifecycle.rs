use crate::error::{Error, Result};
use std::future::Future;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::task::{JoinError, JoinHandle, JoinSet};

#[cfg(feature = "mod-seo")]
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::event_transport_factory::{
    EventRuntime, OutboxRetentionRuntimeConfig, RelayRuntimeConfig, spawn_outbox_relay_worker,
};
use crate::services::iggy_module_delivery_worker::{
    IggyJournalPublisherConfig, IggyJournalPublisherHandle, IggyModuleDeliveryConfig,
    IggyModuleDeliveryWorkerHandle,
};
use crate::services::module_transition_watchdog::ModuleTransitionWatchdogHandle;
use crate::services::outbox_retention_worker::{
    spawn_outbox_retention_worker, spawn_owner_receipt_retention_worker,
};
use crate::services::server_runtime_context::{ServerRuntimeContext, published_worker_running};
#[cfg(feature = "mod-seo")]
use rustok_core::ModuleRuntimeExtensions;
use rustok_modules::ModuleControlPlane;
#[cfg(feature = "mod-seo")]
use rustok_seo::{SeoApplicationServices, SeoWorkerAuthorization};

// ── Graceful-shutdown handle ─────────────────────────────────────────────────

pub use crate::services::stop_handle::StopHandle;
use crate::services::stop_handle::{await_worker_startup_or_stop, may_admit_next_worker_operation};

static OUTBOX_RELAY_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);
static OUTBOX_RETENTION_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);
static AUTH_RETENTION_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);
static REMOTE_EXECUTOR_REAPER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);
#[cfg(feature = "mod-seo")]
static SEO_BULK_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);
static MODULE_WORK_SCHEDULER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);
#[cfg(feature = "mod-workflow")]
static WORKFLOW_CRON_SCHEDULER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

#[cfg(feature = "mod-seo")]
const SEO_BULK_WORKER_POLL_INTERVAL_MS: u64 = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeWorkerLifecycleState {
    Starting,
    Ready,
    Degraded,
    Stopping,
    Failed,
}

impl RuntimeWorkerLifecycleState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Degraded => "degraded",
            Self::Stopping => "stopping",
            Self::Failed => "failed",
        }
    }

    pub fn metric_value(self) -> i8 {
        match self {
            Self::Starting => 1,
            Self::Ready => 2,
            Self::Degraded => 3,
            Self::Stopping => 4,
            Self::Failed => 5,
        }
    }

    pub fn from_worker_snapshot(
        required: bool,
        handle_finished: Option<bool>,
        stop_requested: bool,
    ) -> Self {
        if stop_requested {
            return Self::Stopping;
        }

        match (required, handle_finished) {
            (true, None) => Self::Starting,
            (true, Some(false)) => Self::Ready,
            (true, Some(true)) => Self::Failed,
            (false, Some(true)) => Self::Degraded,
            (false, _) => Self::Ready,
        }
    }
}

pub struct OutboxRelayWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl OutboxRelayWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

pub struct OutboxRetentionWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl OutboxRetentionWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

pub struct OwnerReceiptRetentionWorkerHandle(JoinHandle<()>);

impl OwnerReceiptRetentionWorkerHandle {
    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }
}

pub struct AuthRetentionWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl AuthRetentionWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

pub struct RemoteExecutorReaperHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl RemoteExecutorReaperHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

#[cfg(feature = "mod-seo")]
pub struct SeoBulkWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

#[cfg(feature = "mod-seo")]
impl SeoBulkWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

/// Whether module-work composition registered any scheduled work. A missing
/// snapshot means composition has not yet established whether a task is required.
#[derive(Clone, Copy)]
pub(crate) struct ModuleWorkSchedulerRequirement(pub bool);

// Serializes module-work initialization with shutdown's handle drain. This is
// stored per runtime context rather than globally, so independent hosts remain
// independent and a cancelled initializer releases the reservation.
#[derive(Clone, Default)]
pub(crate) struct ModuleWorkSchedulerInitializationLock(
    pub(crate) std::sync::Arc<tokio::sync::Mutex<()>>,
);

impl ModuleWorkSchedulerInitializationLock {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }
}

#[cfg(feature = "mod-workflow")]
#[derive(Clone, Default)]
pub(crate) struct WorkflowCronSchedulerInitializationLock(
    pub(crate) std::sync::Arc<tokio::sync::Mutex<()>>,
);

#[cfg(feature = "mod-workflow")]
impl WorkflowCronSchedulerInitializationLock {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }
}

#[derive(Clone, Default)]
struct ModuleArtifactMaintenanceInitializationLock(std::sync::Arc<tokio::sync::Mutex<()>>);

impl ModuleArtifactMaintenanceInitializationLock {
    fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }
}

/// Serializes the physical DLQ duplicate scanner and its companion's
/// admission with shutdown's JoinHandle snapshot. Only synchronous operations
/// run while this lock is held, including the async scanner starter (which has
/// no await points); it is distinct from the router bootstrap mutex.
#[derive(Clone, Default)]
pub(crate) struct EventDlqObserverInitializationLock(
    pub(crate) std::sync::Arc<std::sync::Mutex<()>>,
);

impl EventDlqObserverInitializationLock {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }
}

/// Serializes both Social Graph operational observers' handle publication
/// against the runtime shutdown snapshot. This lock is independent of the
/// bootstrap lock: direct observer starters also use it without needing to
/// acquire the bootstrap lock recursively.
#[cfg(feature = "mod-social_graph")]
#[derive(Clone, Default)]
pub(crate) struct SocialGraphObserverInitializationLock(
    pub(crate) std::sync::Arc<tokio::sync::Mutex<()>>,
);

#[cfg(feature = "mod-social_graph")]
impl SocialGraphObserverInitializationLock {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }
}

/// Direct, synchronous worker starters can bypass router bootstrap. Guard
/// their final shutdown check -> task spawn -> JoinHandle publication against
/// the matching shutdown take. Do not hold this blocking gate across awaits or
/// while joining tasks. One runtime-local gate covers the Product Search channel
/// projection repair, three Notifications, Forum Search inbox/contract,
/// Product Index, Social Graph Index, Comments TCP listener, and Comments
/// durable audit handoff workers.
#[derive(Clone, Default)]
pub(crate) struct DirectWorkerRegistrationLock(pub(crate) std::sync::Arc<std::sync::Mutex<()>>);

impl DirectWorkerRegistrationLock {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }
}

/// Take a directly registered worker under the same gate as its final spawn.
/// Shutdown publishes stop before entering the drain, so a starter that loses
/// this gate will observe stop and refuse to publish a new task.
fn take_direct_worker_for_shutdown<T>(ctx: &ServerRuntimeContext) -> Option<T>
where
    T: 'static + Send + Sync,
{
    let registration = DirectWorkerRegistrationLock::ensure(ctx);
    let _guard = registration
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ctx.shared_take::<T>()
}

/// Serializes the complete server bootstrap against competing bootstraps and
/// the shutdown drain. Several worker starters intentionally use a
/// check-then-insert sequence; this host-level fence makes that sequence
/// single-owner for one ServerRuntimeContext.
#[derive(Clone, Default)]
pub(crate) struct ServerBootstrapInitializationLock(std::sync::Arc<tokio::sync::Mutex<()>>);

impl ServerBootstrapInitializationLock {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }

    pub(crate) async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.0.lock().await
    }
}

/// Owns the ordered drain independently of the futures awaiting it.
/// A cancelled waiter leaves the task and its upstream JoinHandles registered.
/// A completed clean drain is terminal; failed drains can still be retried.
#[derive(Clone, Default)]
struct RuntimeShutdownDrain(std::sync::Arc<tokio::sync::Mutex<RuntimeShutdownState>>);

#[derive(Default)]
enum RuntimeShutdownState {
    #[default]
    Idle,
    Draining(JoinHandle<Result<()>>),
    Drained,
}

/// Monotonic process-local evidence: a subsequent drain cannot prove that
/// work discarded by an earlier timeout or cancellation completed normally.
#[derive(Clone, Default)]
pub(crate) struct RuntimeShutdownFailures(
    std::sync::Arc<Mutex<std::collections::BTreeSet<&'static str>>>,
);

impl RuntimeShutdownFailures {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }

    pub(crate) fn record(&self, stage: &'static str) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(stage);
    }

    fn result(&self) -> Result<()> {
        let failures = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if failures.is_empty() {
            Ok(())
        } else {
            Err(Error::Message(format!(
                "Runtime shutdown incomplete: {}",
                failures.iter().copied().collect::<Vec<_>>().join(", ")
            )))
        }
    }
}

pub(crate) fn record_runtime_shutdown_failure(ctx: &ServerRuntimeContext, stage: &'static str) {
    RuntimeShutdownFailures::ensure(ctx).record(stage);
}

struct RuntimeShutdownAttempt {
    failures: RuntimeShutdownFailures,
    finished: bool,
}

impl Drop for RuntimeShutdownAttempt {
    fn drop(&mut self) {
        if !self.finished {
            self.failures.record("runtime drain cancelled");
        }
    }
}

impl RuntimeShutdownDrain {
    fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }
}

pub struct ModuleWorkSchedulerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl ModuleWorkSchedulerHandle {
    pub fn new(handle: JoinHandle<()>) -> Self {
        Self {
            instance_id: MODULE_WORK_SCHEDULER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed),
            _handle: handle,
        }
    }

    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

#[cfg(feature = "mod-workflow")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct WorkflowCronSchedulerRequirement(pub(crate) bool);

#[cfg(feature = "mod-workflow")]
pub struct WorkflowCronSchedulerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

#[cfg(feature = "mod-workflow")]
impl WorkflowCronSchedulerHandle {
    pub fn new(handle: JoinHandle<()>) -> Self {
        Self {
            instance_id: WORKFLOW_CRON_SCHEDULER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed),
            _handle: handle,
        }
    }

    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self._handle.await
    }

    fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

/// One host-owned worker observation, shared by readiness and Prometheus.
/// It reports local task availability and supervisor health, not backlog drainage or recent progress.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RuntimeWorkerSnapshot {
    pub name: &'static str,
    pub required: bool,
    pub finished: Option<bool>,
}

/// A process-local publisher needs its forwarder regardless of whether
/// this host also runs general background consumers.
pub(crate) fn event_forwarder_snapshot(ctx: &ServerRuntimeContext) -> RuntimeWorkerSnapshot {
    RuntimeWorkerSnapshot {
        name: "event_forwarder",
        required: ctx.shared_contains::<crate::services::event_bus::SharedEventBus>(),
        finished: ctx.shared_map::<crate::services::event_bus::EventForwarderHandle, _>(|worker| {
            !worker.is_running()
        }),
    }
}

pub(crate) fn serving_runtime_worker_snapshots(
    ctx: &ServerRuntimeContext,
) -> Vec<RuntimeWorkerSnapshot> {
    #[cfg(feature = "mod-comments")]
    use crate::services::comments_provider_runtime::CommentsTcpListenerTask;

    vec![
        event_forwarder_snapshot(ctx),
        #[cfg(feature = "mod-comments")]
        RuntimeWorkerSnapshot {
            name: "comments_tcp_listener",
            required: ctx.settings().runtime.serves_http()
                && ctx.runtime_worker_required::<CommentsTcpListenerTask>(),
            finished: ctx.shared_map::<CommentsTcpListenerTask, _>(|task| task.task.is_finished()),
        },
        RuntimeWorkerSnapshot {
            name: "field_definition_cache_generation",
            required: ctx.settings().runtime.serves_http(),
            finished: ctx.shared_map::<
                crate::services::field_definition_cache::FieldDefinitionCacheGenerationReconciliationHandle,
                _,
            >(|worker| !worker.is_ready()),
        },
        #[cfg(feature = "mod-seo")]
        RuntimeWorkerSnapshot {
            name: "seo_redirect_cache_reconciliation",
            required: crate::services::seo_redirect_cache_reconciliation::seo_redirect_cache_reconciliation_required(ctx),
            finished: ctx.shared_map::<
                crate::services::seo_redirect_cache_reconciliation::SeoRedirectCacheReconciliationHandle,
                _,
            >(|worker| !worker.is_ready()),
        },
    ]
}

/// Shared inventory for readiness and Prometheus, including the workers
/// whose requirement is determined by the selected event runtime.
pub(crate) fn runtime_worker_snapshots(ctx: &ServerRuntimeContext) -> Vec<RuntimeWorkerSnapshot> {
    let settings = ctx.settings();
    let local = settings.runtime.runs_background_workers();
    let event_runtime = ctx.shared_get::<std::sync::Arc<EventRuntime>>();
    let mut snapshots = vec![
        RuntimeWorkerSnapshot {
            name: "outbox_relay",
            required: local
                && event_runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.delivery_profile.requires_outbox_relay()),
            finished: ctx
                .shared_map::<OutboxRelayWorkerHandle, _>(OutboxRelayWorkerHandle::is_finished),
        },
        RuntimeWorkerSnapshot {
            name: "iggy_module_delivery",
            required: local
                && event_runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.delivery_profile.requires_iggy()),
            finished: ctx
                .shared_map::<IggyModuleDeliveryWorkerHandle, _>(|worker| !worker.is_ready()),
        },
        RuntimeWorkerSnapshot {
            name: "iggy_journal_publisher",
            required: local
                && event_runtime.as_ref().is_some_and(|runtime| {
                    runtime.delivery_profile == crate::common::settings::EventDeliveryProfile::Iggy
                }),
            finished: ctx.shared_map::<IggyJournalPublisherHandle, _>(|worker| !worker.is_ready()),
        },
        RuntimeWorkerSnapshot {
            name: "outbox_retention",
            required: local
                && event_runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.outbox_retention.is_some()),
            finished: ctx.shared_map::<OutboxRetentionWorkerHandle, _>(
                OutboxRetentionWorkerHandle::is_finished,
            ),
        },
        RuntimeWorkerSnapshot {
            name: "owner_receipt_retention",
            required: local
                && event_runtime
                    .as_ref()
                    .is_some_and(|runtime| runtime.owner_receipt_retention.is_some()),
            finished: ctx.shared_map::<OwnerReceiptRetentionWorkerHandle, _>(
                OwnerReceiptRetentionWorkerHandle::is_finished,
            ),
        },
        RuntimeWorkerSnapshot {
            name: "remote_executor_reaper",
            required: local && settings.registry.remote_executor.enabled,
            finished: ctx.shared_map::<RemoteExecutorReaperHandle, _>(
                RemoteExecutorReaperHandle::is_finished,
            ),
        },
    ];
    snapshots.extend(additional_runtime_worker_snapshots(ctx));
    // All three SEO legs share one task. Sample it once and derive both
    // readiness and metrics from the same configured leg inventory.
    #[cfg(feature = "mod-seo")]
    let seo_finished = ctx.shared_map::<SeoBulkWorkerHandle, _>(SeoBulkWorkerHandle::is_finished);
    #[cfg(not(feature = "mod-seo"))]
    let seo_finished = None;
    for (name, enabled) in [
        (
            "seo_bulk",
            settings.runtime.background_workers.seo_bulk_enabled,
        ),
        (
            "seo_sitemap",
            settings.runtime.background_workers.seo_sitemap_enabled,
        ),
        (
            "seo_index_repair",
            settings.runtime.background_workers.seo_index_repair_enabled,
        ),
    ] {
        snapshots.push(RuntimeWorkerSnapshot {
            name,
            required: local && cfg!(feature = "mod-seo") && enabled,
            finished: seo_finished,
        });
    }
    snapshots
}

pub(crate) fn additional_runtime_worker_snapshots(
    ctx: &ServerRuntimeContext,
) -> Vec<RuntimeWorkerSnapshot> {
    #[cfg(feature = "mod-comments")]
    use crate::services::comments_provider_runtime::CommentsTcpDelegationScheduleAuditHandoffWorkerHandle;
    #[cfg(feature = "mod-forum")]
    use crate::services::forum_search_inbox_worker::{
        ForumSearchContractConsumerWorkerHandle, ForumSearchInboxWorkerHandle,
    };
    #[cfg(feature = "commerce-marketplace-financial")]
    use crate::services::marketplace_financial_worker::MarketplaceFinancialWorkerHandle;
    use crate::services::module_artifact_maintenance::ModuleArtifactMaintenanceHandle;
    use crate::services::module_event_dispatcher::{
        ModuleEventDispatcherHandle, ModuleEventDispatcherRequirement,
    };
    use crate::services::module_transition_watchdog::ModuleTransitionWatchdogHandle;
    #[cfg(feature = "mod-notifications")]
    use crate::services::notification_candidate_worker::NotificationCandidateWorkerHandle;
    #[cfg(feature = "mod-notifications")]
    use crate::services::notification_fanout_worker::NotificationFanoutWorkerHandle;
    #[cfg(feature = "mod-notifications")]
    use crate::services::notification_outbox_intake_worker::NotificationOutboxIntakeWorkerHandle;
    #[cfg(feature = "mod-commerce")]
    use crate::services::paid_order_label_worker::PaidOrderCreateLabelWorkerHandle;
    #[cfg(feature = "mod-payment")]
    use crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle;
    #[cfg(feature = "mod-product")]
    use crate::services::product_index_refresh_worker::ProductIndexRefreshWorkerHandle;
    #[cfg(feature = "mod-product")]
    use crate::services::product_media_release_worker::ProductMediaReleaseWorkerHandle;
    #[cfg(feature = "mod-social_graph")]
    use crate::services::social_graph_index_worker::SocialGraphIndexWorkerHandle;

    let local = ctx.settings().runtime.runs_background_workers();
    let listeners_required = ctx
        .shared_get::<ModuleEventDispatcherRequirement>()
        .map(|requirement| requirement.0)
        // Until composition has evaluated its listener set, fail closed.
        .unwrap_or(true);
    let module_work_required = ctx
        .shared_get::<ModuleWorkSchedulerRequirement>()
        .map(|requirement| requirement.0)
        // Before work registrations have been inspected, fail closed.
        .unwrap_or(true);
    let mut snapshots = vec![
        RuntimeWorkerSnapshot {
            name: "module_work_scheduler",
            required: local && module_work_required,
            finished: ctx
                .shared_map::<ModuleWorkSchedulerHandle, _>(ModuleWorkSchedulerHandle::is_finished),
        },
        RuntimeWorkerSnapshot {
            name: "auth_retention",
            required: local
                && ctx
                    .settings()
                    .runtime
                    .background_workers
                    .auth_retention_enabled,
            finished: ctx
                .shared_map::<AuthRetentionWorkerHandle, _>(AuthRetentionWorkerHandle::is_finished),
        },
        RuntimeWorkerSnapshot {
            name: "module_event_dispatcher",
            required: local && listeners_required,
            finished: ctx.shared_map::<ModuleEventDispatcherHandle, _>(
                ModuleEventDispatcherHandle::is_finished,
            ),
        },
        RuntimeWorkerSnapshot {
            name: "module_transition_watchdog",
            required: local,
            finished: ctx.shared_map::<ModuleTransitionWatchdogHandle, _>(
                ModuleTransitionWatchdogHandle::is_finished,
            ),
        },
        // Composition elects these durable consumers before publishing their
        // handles. Missing or terminated elected tasks must not be interpreted
        // as disabled while durable work or uncommitted offsets remain.
        #[cfg(feature = "mod-product")]
        RuntimeWorkerSnapshot {
            name: "product_index_refresh",
            required: local && ctx.runtime_worker_required::<ProductIndexRefreshWorkerHandle>(),
            finished: ctx
                .shared_map::<ProductIndexRefreshWorkerHandle, _>(|worker| !worker.is_ready()),
        },
        #[cfg(feature = "mod-social_graph")]
        RuntimeWorkerSnapshot {
            name: "social_graph_index",
            required: local && ctx.runtime_worker_required::<SocialGraphIndexWorkerHandle>(),
            finished: ctx.shared_map::<SocialGraphIndexWorkerHandle, _>(
                SocialGraphIndexWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-forum")]
        RuntimeWorkerSnapshot {
            name: "forum_search_inbox",
            required: local && ctx.runtime_worker_required::<ForumSearchInboxWorkerHandle>(),
            finished: ctx.shared_map::<ForumSearchInboxWorkerHandle, _>(
                ForumSearchInboxWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-forum")]
        RuntimeWorkerSnapshot {
            name: "forum_search_contract_consumer",
            required: local
                && ctx.runtime_worker_required::<ForumSearchContractConsumerWorkerHandle>(),
            finished: ctx.shared_map::<ForumSearchContractConsumerWorkerHandle, _>(|worker| {
                worker.is_finished()
            }),
        },
        #[cfg(feature = "mod-comments")]
        RuntimeWorkerSnapshot {
            name: "comments_schedule_audit_handoff",
            required: local
                && ctx.runtime_worker_required::<CommentsTcpDelegationScheduleAuditHandoffWorkerHandle>(),
            finished: ctx.shared_map::<CommentsTcpDelegationScheduleAuditHandoffWorkerHandle, _>(
                CommentsTcpDelegationScheduleAuditHandoffWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-notifications")]
        RuntimeWorkerSnapshot {
            name: "notification_outbox_intake",
            required: local
                && ctx.runtime_worker_required::<NotificationOutboxIntakeWorkerHandle>(),
            finished: ctx.shared_map::<NotificationOutboxIntakeWorkerHandle, _>(
                NotificationOutboxIntakeWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-notifications")]
        RuntimeWorkerSnapshot {
            name: "notification_fanout",
            required: local && ctx.runtime_worker_required::<NotificationFanoutWorkerHandle>(),
            finished: ctx.shared_map::<NotificationFanoutWorkerHandle, _>(
                NotificationFanoutWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-notifications")]
        RuntimeWorkerSnapshot {
            name: "notification_candidate",
            required: local && ctx.runtime_worker_required::<NotificationCandidateWorkerHandle>(),
            finished: ctx.shared_map::<NotificationCandidateWorkerHandle, _>(
                NotificationCandidateWorkerHandle::is_finished,
            ),
        },
        RuntimeWorkerSnapshot {
            name: "module_artifact_maintenance",
            required: local,
            finished: ctx.shared_map::<ModuleArtifactMaintenanceHandle, _>(
                ModuleArtifactMaintenanceHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-payment")]
        RuntimeWorkerSnapshot {
            name: "payment_provider_event_recovery",
            required: local,
            finished: ctx.shared_map::<PaymentProviderEventWorkerHandle, _>(
                PaymentProviderEventWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-commerce")]
        RuntimeWorkerSnapshot {
            name: "paid_order_create_label",
            required: local && ctx.runtime_worker_required::<PaidOrderCreateLabelWorkerHandle>(),
            finished: ctx.shared_map::<PaidOrderCreateLabelWorkerHandle, _>(
                PaidOrderCreateLabelWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "commerce-marketplace-financial")]
        RuntimeWorkerSnapshot {
            name: "marketplace_financial_recovery",
            required: local && ctx.runtime_worker_required::<MarketplaceFinancialWorkerHandle>(),
            finished: ctx.shared_map::<MarketplaceFinancialWorkerHandle, _>(
                MarketplaceFinancialWorkerHandle::is_finished,
            ),
        },
        RuntimeWorkerSnapshot {
            name: "auth_recovery_email_recovery",
            required: local && ctx.runtime_worker_required::<
                crate::services::email::RecoveryEmailWorkerHandle,
            >(),
            finished: ctx.shared_map::<crate::services::email::RecoveryEmailWorkerHandle, _>(
                crate::services::email::RecoveryEmailWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-product")]
        RuntimeWorkerSnapshot {
            name: "product_media_release",
            required: local,
            finished: ctx.shared_map::<ProductMediaReleaseWorkerHandle, _>(
                ProductMediaReleaseWorkerHandle::is_finished,
            ),
        },
        #[cfg(feature = "mod-workflow")]
        RuntimeWorkerSnapshot {
            name: "workflow_cron",
            required: local
                && ctx
                    .shared_get::<WorkflowCronSchedulerRequirement>()
                    .map(|requirement| requirement.0)
                    .unwrap_or_else(|| {
                        ctx.settings()
                            .runtime
                            .background_workers
                            .workflow_cron_enabled
                    }),
            finished: ctx.shared_map::<WorkflowCronSchedulerHandle, _>(
                WorkflowCronSchedulerHandle::is_finished,
            ),
        },
    ];
    snapshots.extend(serving_runtime_worker_snapshots(ctx));
    snapshots
}

/// Transfer a successfully started event worker to the host before the next
/// asynchronous startup step. Losing the stop race returns ownership to the
/// caller for cleanup; shutdown uses the same registration gate for its take.
fn register_started_event_worker<T>(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
    worker: T,
) -> std::result::Result<(), T>
where
    T: 'static + Send + Sync,
{
    let registration = DirectWorkerRegistrationLock::ensure(ctx);
    let _guard = registration
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stop.is_stopping() {
        return Err(worker);
    }
    ctx.shared_insert(worker);
    Ok(())
}

/// The caller owns the host worker startup reservation. The registration lock
/// keeps the prepared consumer and relay from publishing after shutdown.
/// Bind a domain acceptance handler to the same dispatcher and selected
/// delivery-worker startup used by the host. No backend-specific test path.
#[cfg(test)]
pub(crate) async fn start_events_acceptance_delivery(
    ctx: &ServerRuntimeContext,
    handler: impl rustok_core::events::EventHandler,
) -> Result<()> {
    let runtime = ctx
        .shared_get::<std::sync::Arc<EventRuntime>>()
        .ok_or_else(|| Error::Message("EventRuntime not initialized".into()))?;
    let mut dispatcher = rustok_core::events::EventDispatcher::new(runtime.listener_bus.clone());
    dispatcher.register(handler);
    let running = dispatcher.start_with_contract_delivery()?;
    ctx.shared_insert(
        crate::services::module_event_dispatcher::ModuleEventDispatcherHandle::for_acceptance(
            running,
        ),
    );
    start_event_delivery_workers(ctx, &StopHandle::ensure(ctx)).await
}

pub(super) async fn start_event_delivery_workers(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
) -> Result<()> {
    let runtime = ctx
        .shared_get::<std::sync::Arc<EventRuntime>>()
        .ok_or_else(|| Error::Message("EventRuntime not initialized".to_string()))?;
    // Worker requirements come from the admitted profile, not from whether
    // composition happened to provide a configuration.
    if runtime.delivery_profile.requires_outbox_relay() != runtime.relay_config.is_some() {
        return Err(Error::Message(format!(
            "Outbox relay configuration does not match selected Events profile '{}'",
            runtime.delivery_profile.as_str(),
        )));
    }
    let relay = match &runtime.relay_config {
        Some(config)
            if !published_worker_running::<OutboxRelayWorkerHandle>(
                ctx,
                "Outbox relay worker",
                OutboxRelayWorkerHandle::is_finished,
            )? =>
        {
            Some(config.clone())
        }
        _ => None,
    };
    let consumer_config = if runtime.delivery_profile.requires_iggy()
        && !published_worker_running::<IggyModuleDeliveryWorkerHandle>(
            ctx,
            "Iggy module delivery",
            IggyModuleDeliveryWorkerHandle::is_finished,
        )? {
        let config = ctx
            .shared_get::<IggyModuleDeliveryConfig>()
            .ok_or_else(|| {
                Error::Message(
                    "Iggy module delivery is missing from the selected event runtime".into(),
                )
            })?;
        Some(config)
    } else {
        None
    };

    let publisher_started =
        if let Some(worker) = prepare_iggy_journal_publisher(ctx, &runtime, stop).await? {
            // Opening module cursors below can await external I/O. Do not keep a
            // running publisher in that cancellable future's local variables.
            if let Err(worker) = register_started_event_worker(ctx, stop, worker) {
                drain_iggy_journal_publisher(ctx, worker).await;
                return Ok(());
            }
            true
        } else {
            false
        };
    let mut consumer = if let Some(config) = consumer_config {
        match config.start(stop.subscribe()).await {
            Ok(worker) => Some(worker),
            Err(error) => {
                if publisher_started {
                    // The publisher is already registered. Keep its handle
                    // for the ordered host drain, even if this caller is
                    // cancelled during error propagation.
                    stop.request_stop();
                }
                return Err(error.into());
            }
        }
    } else {
        None
    };

    if relay.is_none() && consumer.is_none() {
        return Ok(());
    }

    let registration = DirectWorkerRegistrationLock::ensure(ctx);
    {
        let _guard = registration
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !stop.is_stopping() {
            // Both starts are governed by the selected profile. When the
            // transition still uses a relay, require the Iggy cursors first.
            if let Some(worker) = consumer.take() {
                ctx.shared_insert(worker);
            }
            if let Some(config) = relay {
                ctx.shared_insert(spawn_relay_worker_handle(config, stop.subscribe()));
            }
        }
    }
    if let Some(worker) = consumer {
        drain_iggy_module_delivery(ctx, worker).await;
    }
    Ok(())
}

async fn prepare_iggy_journal_publisher(
    ctx: &ServerRuntimeContext,
    runtime: &EventRuntime,
    stop: &StopHandle,
) -> Result<Option<IggyJournalPublisherHandle>> {
    if runtime.delivery_profile != crate::common::settings::EventDeliveryProfile::Iggy
        || published_worker_running::<IggyJournalPublisherHandle>(
            ctx,
            "Iggy journal publisher",
            IggyJournalPublisherHandle::is_finished,
        )?
    {
        return Ok(None);
    }
    let config = ctx
        .shared_get::<IggyJournalPublisherConfig>()
        .ok_or_else(|| {
            Error::Message(
                "Iggy journal publisher is missing from the selected event runtime".into(),
            )
        })?;
    Ok(Some(config.start(stop.subscribe()).await?))
}

/// A combined host must bind the WAL journal before provisioning can write.
/// Module consumers still start once the host has composed its handlers.
pub(super) async fn admit_iggy_journal_for_bootstrap(
    ctx: &ServerRuntimeContext,
    runtime: &EventRuntime,
    stop: &StopHandle,
) -> Result<()> {
    if runtime.delivery_profile != crate::common::settings::EventDeliveryProfile::Iggy
        || !ctx.settings().runtime.runs_background_workers()
    {
        return Ok(());
    }
    let initialization = ModuleArtifactMaintenanceInitializationLock::ensure(ctx);
    let Some(_startup) = await_worker_startup_or_stop(stop, initialization.0.lock()).await else {
        return Err(Error::Message(
            "server shutdown started before bootstrap journal admission".into(),
        ));
    };
    let Some(worker) = prepare_iggy_journal_publisher(ctx, runtime, stop).await? else {
        return Ok(());
    };
    let Err(worker) = register_started_event_worker(ctx, stop, worker) else {
        return Ok(());
    };
    drain_iggy_journal_publisher(ctx, worker).await;
    Err(Error::Message(
        "server shutdown started during bootstrap journal admission".into(),
    ))
}

async fn drain_iggy_journal_publisher(
    ctx: &ServerRuntimeContext,
    worker: IggyJournalPublisherHandle,
) {
    drain_fallible_event_worker(ctx, "Iggy journal publisher", worker.into_task()).await;
}

// Preserve transport close failures as well as task join failures.
async fn drain_fallible_event_worker(
    ctx: &ServerRuntimeContext,
    stage: &'static str,
    task: JoinHandle<rustok_core::Result<()>>,
) {
    let mut task = ShutdownJoinHandle::new(task);
    match tokio::time::timeout(Duration::from_secs(5), task.handle_mut()).await {
        Ok(Ok(Ok(()))) => task.disarm(),
        Ok(result) => {
            task.disarm();
            tracing::warn!(
                worker = stage,
                ?result,
                "Event worker failed during shutdown"
            );
            record_runtime_shutdown_failure(ctx, stage);
        }
        Err(_) => {
            task.abort();
            if tokio::time::timeout(RUNTIME_WORKER_ABORT_JOIN_GRACE, task.handle_mut())
                .await
                .is_ok()
            {
                task.disarm();
            }
            tracing::warn!(worker = stage, "Event worker shutdown timed out");
            record_runtime_shutdown_failure(ctx, stage);
        }
    }
}

async fn drain_iggy_module_delivery(
    ctx: &ServerRuntimeContext,
    worker: IggyModuleDeliveryWorkerHandle,
) {
    let (task, failed) = worker.into_task();
    if !await_runtime_worker_shutdown("Iggy module delivery", Some(task)).await
        || failed.load(Ordering::Acquire)
    {
        record_runtime_shutdown_failure(ctx, "Iggy module delivery");
    }
}

/// Start runtime workers from framework-neutral server runtime state.
pub async fn connect_runtime_workers_with_runtime(runtime_ctx: ServerRuntimeContext) -> Result<()> {
    let settings = runtime_ctx.settings().clone();
    settings
        .registry
        .remote_executor
        .validate_timing()
        .map_err(Error::Message)?;
    #[cfg(feature = "mod-seo")]
    let seo_bulk_worker_enabled = settings.runtime.background_workers.seo_bulk_enabled;
    #[cfg(feature = "mod-seo")]
    let seo_sitemap_worker_enabled = settings.runtime.background_workers.seo_sitemap_enabled;
    #[cfg(feature = "mod-seo")]
    let seo_index_repair_worker_enabled =
        settings.runtime.background_workers.seo_index_repair_enabled;
    #[cfg(feature = "mod-seo")]
    let seo_worker_enabled =
        seo_bulk_worker_enabled || seo_sitemap_worker_enabled || seo_index_repair_worker_enabled;

    if !settings.runtime.runs_background_workers() {
        tracing::info!(host_mode = ?settings.runtime.host_mode, "Skipping background workers for non-worker host mode");
        return Ok(());
    }

    // Register the graceful-shutdown handle atomically so concurrent bootstrap calls cannot
    // create divergent stop channels.
    let stop_handle = StopHandle::ensure(&runtime_ctx);
    if stop_handle.is_stopping() {
        tracing::warn!("Shutdown already requested; skipping background worker startup");
        return Ok(());
    }
    // Serialize the entire host worker registration sequence with concurrent
    // startup and shutdown. Observe live handles in place; only shutdown
    // takes ownership of terminal durable workers for join accounting.
    let artifact_initialization = ModuleArtifactMaintenanceInitializationLock::ensure(&runtime_ctx);
    let Some(_artifact_initialization_guard) =
        await_worker_startup_or_stop(&stop_handle, artifact_initialization.0.lock()).await
    else {
        tracing::warn!("Shutdown requested while waiting for artifact maintenance initialization");
        return Ok(());
    };
    if stop_handle.is_stopping() {
        return Ok(());
    }
    let artifact_maintenance_running = published_worker_running::<
        crate::services::module_artifact_maintenance::ModuleArtifactMaintenanceHandle,
    >(
        &runtime_ctx,
        "Module artifact maintenance",
        crate::services::module_artifact_maintenance::ModuleArtifactMaintenanceHandle::is_finished,
    )?;
    let durable_storage_available = runtime_ctx.shared_contains::<rustok_storage::StorageRuntime>();
    if !artifact_maintenance_running && !durable_storage_available {
        return Err(Error::Message(
            "Module artifact maintenance is required for background-worker hosts, but durable storage is not initialized"
                .to_string(),
        ));
    }
    // Validate the actual owner service, not just the presence of the
    // extension Arc. A configured SEO worker must not exit asynchronously
    // because its target registry was missing at bootstrap.
    #[cfg(feature = "mod-seo")]
    let seo_prepared = if seo_worker_enabled {
        let authorization = SeoWorkerAuthorization::from_runtime_config(
            settings.runtime.runs_background_workers(),
            seo_worker_enabled,
        )
        .map_err(|_| {
            Error::Message(
                "SEO worker execution is not authorized by runtime background-worker settings"
                    .into(),
            )
        })?;
        Some((prepare_seo_worker_service(&runtime_ctx)?, authorization))
    } else {
        None
    };

    let stop_rx = stop_handle.subscribe();

    start_event_delivery_workers(&runtime_ctx, &stop_handle).await?;
    if stop_handle.is_stopping() {
        return Ok(());
    }

    if !published_worker_running::<OutboxRetentionWorkerHandle>(
        &runtime_ctx,
        "Outbox retention worker",
        OutboxRetentionWorkerHandle::is_finished,
    )? {
        let retention_config = runtime_ctx
            .shared_get::<std::sync::Arc<EventRuntime>>()
            .and_then(|runtime| runtime.outbox_retention.clone());
        if let Some(retention_config) = retention_config {
            runtime_ctx.shared_insert(spawn_outbox_retention_handle(
                retention_config,
                stop_rx.clone(),
            ));
        }
    }

    if !published_worker_running::<OwnerReceiptRetentionWorkerHandle>(
        &runtime_ctx,
        "Owner receipt retention worker",
        OwnerReceiptRetentionWorkerHandle::is_finished,
    )? && let Some(config) = runtime_ctx
        .shared_get::<std::sync::Arc<EventRuntime>>()
        .and_then(|runtime| runtime.owner_receipt_retention.clone())
    {
        runtime_ctx.shared_insert(OwnerReceiptRetentionWorkerHandle(
            spawn_owner_receipt_retention_worker(config, stop_rx.clone()),
        ));
    }

    if settings.runtime.background_workers.auth_retention_enabled
        && !published_worker_running::<AuthRetentionWorkerHandle>(
            &runtime_ctx,
            "Auth retention worker",
            AuthRetentionWorkerHandle::is_finished,
        )?
    {
        runtime_ctx.shared_insert(spawn_auth_retention_handle(
            runtime_ctx.db_clone(),
            stop_rx.clone(),
        ));
    }

    if settings.registry.remote_executor.enabled
        && !published_worker_running::<RemoteExecutorReaperHandle>(
            &runtime_ctx,
            "Remote executor reaper",
            RemoteExecutorReaperHandle::is_finished,
        )?
    {
        runtime_ctx.shared_insert(spawn_remote_executor_reaper_handle(
            runtime_ctx.clone(),
            settings.registry.remote_executor.requeue_scan_interval_ms,
            stop_rx.clone(),
        ));
    }

    #[cfg(feature = "mod-seo")]
    if seo_worker_enabled
        && !published_worker_running::<SeoBulkWorkerHandle>(
            &runtime_ctx,
            "SEO bulk worker",
            SeoBulkWorkerHandle::is_finished,
        )?
    {
        let (service, authorization) = seo_prepared
            .ok_or_else(|| Error::Message("SEO worker service was not prepared".into()))?;
        runtime_ctx.shared_insert(spawn_seo_bulk_worker_handle(
            service,
            stop_rx.clone(),
            authorization,
            seo_bulk_worker_enabled,
            seo_sitemap_worker_enabled,
            seo_index_repair_worker_enabled,
        ));
    } else if !seo_worker_enabled {
        tracing::info!("SEO workers disabled by runtime.background_workers config");
    }

    if settings.runtime.runs_background_workers()
        && !published_worker_running::<ModuleTransitionWatchdogHandle>(
            &runtime_ctx,
            "Module transition watchdog",
            ModuleTransitionWatchdogHandle::is_finished,
        )?
    {
        runtime_ctx.shared_insert(
            crate::services::module_transition_watchdog::spawn_module_transition_watchdog_handle(
                runtime_ctx.db_clone(),
                5_000,
                stop_rx.clone(),
            ),
        );
    }

    if !artifact_maintenance_running {
        match runtime_ctx.shared_get::<rustok_storage::StorageRuntime>() {
            Some(storage) => {
                let worker = crate::services::module_artifact_maintenance::spawn_module_artifact_maintenance_handle(
                    runtime_ctx.db_clone(),
                    storage,
                    60_000,
                    stop_rx.clone(),
                )
                .map_err(Error::Message)?;
                runtime_ctx.shared_insert(worker);
            }
            None => {
                return Err(Error::Message(
                    "Module artifact maintenance is required for background-worker hosts, but durable storage is not initialized"
                        .to_string(),
                ));
            }
        }
    }

    Ok(())
}

const INSTALLER_JOB_SHUTDOWN_GRACE: Duration = Duration::from_secs(60);
const INSTALLER_JOB_ABORT_JOIN_GRACE: Duration = Duration::from_secs(5);

struct InstallerJobTaskRegistry {
    state: Mutex<InstallerJobTaskRegistryState>,
    drain_lock: tokio::sync::Mutex<()>,
}

/// If the actual installer drain (not its outer shutdown waiter) is
/// cancelled, the local JoinSet aborts its remaining tasks on drop. Never
/// allow another drain to interpret the resulting empty registry as clean.
struct InstallerJobDrainAttempt<'a> {
    registry: &'a InstallerJobTaskRegistry,
    finished: bool,
}

impl Drop for InstallerJobDrainAttempt<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.registry
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .failed = true;
        }
    }
}

struct InstallerJobTaskRegistryState {
    closed: bool,
    failed: bool,
    tasks: JoinSet<()>,
}

impl Default for InstallerJobTaskRegistry {
    fn default() -> Self {
        Self {
            state: Mutex::new(InstallerJobTaskRegistryState {
                closed: false,
                failed: false,
                tasks: JoinSet::new(),
            }),
            drain_lock: Default::default(),
        }
    }
}

impl InstallerJobTaskRegistry {
    fn spawn<F>(&self, stop: &StopHandle, task: F) -> bool
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed || stop.is_stopping() {
            return false;
        }

        // Reap completed jobs before admitting another one. The JoinSet keeps
        // ownership of every live task and makes panics observable.
        while let Some(result) = state.tasks.try_join_next() {
            if !observe_installer_job_task_result(result) {
                state.failed = true;
            }
        }
        // Reaping may take time. Check the terminal host signal again at
        // admission, while holding the same mutex used by the drain.
        if stop.is_stopping() {
            return false;
        }
        let _abort_handle = state.tasks.spawn(task);
        true
    }

    async fn drain(&self) -> bool {
        self.drain_with_timeout(INSTALLER_JOB_SHUTDOWN_GRACE, INSTALLER_JOB_ABORT_JOIN_GRACE)
            .await
    }

    async fn drain_with_timeout(&self, grace: Duration, abort_join_grace: Duration) -> bool {
        // Only one caller can take ownership of accepted tasks. Waiting for
        // this lock is harmless to cancel; cancellation after ownership is
        // transferred must leave durable-in-runtime failure evidence.
        let _drain_guard = self.drain_lock.lock().await;
        let mut attempt = InstallerJobDrainAttempt {
            registry: self,
            finished: false,
        };
        let (mut tasks, mut completed) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.closed = true;
            (
                std::mem::replace(&mut state.tasks, JoinSet::new()),
                !state.failed,
            )
        };

        if tasks.is_empty() {
            attempt.finished = true;
            return completed;
        }

        let pending = tasks.len();
        tracing::info!(pending, "Draining accepted installer HTTP jobs");
        let drained = tokio::time::timeout(grace, async {
            while let Some(result) = tasks.join_next().await {
                completed &= observe_installer_job_task_result(result);
            }
        })
        .await;

        if drained.is_err() {
            completed = false;
            let pending = tasks.len();
            tracing::error!(
                pending,
                "Installer HTTP job shutdown grace expired; aborting in-flight work and leaving any durable running claim in place for operator reconciliation"
            );
            tasks.abort_all();
            let joined = tokio::time::timeout(abort_join_grace, async {
                while let Some(result) = tasks.join_next().await {
                    completed &= observe_installer_job_task_result(result);
                }
            })
            .await;
            if joined.is_err() {
                tracing::error!(
                    pending = tasks.len(),
                    "Installer HTTP job tasks did not finish after abort; dropping the JoinSet will abort remaining tasks"
                );
            }
        }
        if !completed {
            self.state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .failed = true;
        }
        attempt.finished = true;
        completed
    }
}

fn observe_installer_job_task_result(result: std::result::Result<(), JoinError>) -> bool {
    if let Err(error) = result {
        if error.is_cancelled() {
            tracing::warn!("Installer HTTP job task was cancelled during shutdown");
        } else {
            tracing::error!(
                panicked = error.is_panic(),
                "Installer HTTP job task exited without completing normally"
            );
        }
        false
    } else {
        true
    }
}

/// Register an HTTP installer job in the runtime-owned JoinSet.
///
/// The registry checks the host stop signal under its admission mutex, even
/// before shutdown reaches the installer drain. A task admitted before stop
/// remains owned by the registry and is included in the drain.
pub(crate) fn spawn_installer_job_task<F>(ctx: &ServerRuntimeContext, task: F) -> bool
where
    F: Future<Output = ()> + Send + 'static,
{
    let registry =
        ctx.shared_get_or_insert_with(|| std::sync::Arc::new(InstallerJobTaskRegistry::default()));
    registry.spawn(&StopHandle::ensure(ctx), task)
}

/// Close installer-job admission and join all accepted tasks before the event
/// forwarder is drained.
pub(crate) async fn drain_installer_job_tasks(ctx: &ServerRuntimeContext) -> bool {
    let registry =
        ctx.shared_get_or_insert_with(|| std::sync::Arc::new(InstallerJobTaskRegistry::default()));
    registry.drain().await
}

/// Stops all runtime workers that were registered during server bootstrap.
pub async fn shutdown_runtime_workers(runtime_ctx: &ServerRuntimeContext) -> Result<()> {
    shutdown_runtime_workers_with_startup_barrier(runtime_ctx, Duration::from_secs(5)).await
}

async fn shutdown_runtime_workers_with_startup_barrier(
    runtime_ctx: &ServerRuntimeContext,
    startup_barrier_timeout: Duration,
) -> Result<()> {
    let drain = RuntimeShutdownDrain::ensure(runtime_ctx);
    let mut state = drain.0.lock().await;
    if matches!(*state, RuntimeShutdownState::Idle) {
        let ctx = runtime_ctx.clone();
        *state = RuntimeShutdownState::Draining(tokio::spawn(async move {
            drain_runtime_workers(&ctx, startup_barrier_timeout).await
        }));
    }
    let RuntimeShutdownState::Draining(task) = &mut *state else {
        return RuntimeShutdownFailures::ensure(runtime_ctx).result();
    };

    // Joining by mutable reference is cancellation-safe. Only a waiter
    // that observed completion may replace the registered task.
    match task.await {
        Ok(Ok(())) => {
            *state = RuntimeShutdownState::Drained;
            Ok(())
        }
        Ok(Err(error)) => {
            *state = RuntimeShutdownState::Idle;
            Err(error)
        }
        Err(error) => {
            *state = RuntimeShutdownState::Idle;
            tracing::error!(
                panicked = error.is_panic(),
                cancelled = error.is_cancelled(),
                "Runtime-owned shutdown task exited without completion"
            );
            let failures = RuntimeShutdownFailures::ensure(runtime_ctx);
            failures.record("runtime drain task failed");
            failures.result()
        }
    }
}

async fn drain_runtime_workers(
    runtime_ctx: &ServerRuntimeContext,
    startup_barrier_timeout: Duration,
) -> Result<()> {
    let failures = RuntimeShutdownFailures::ensure(runtime_ctx);
    let mut attempt = RuntimeShutdownAttempt {
        failures: failures.clone(),
        finished: false,
    };

    // Publish shutdown even when startup has not created a stop handle yet.
    // A concurrent initializer must not start workers after the drain.
    let http_shutdown = crate::services::stop_handle::HttpShutdown::ensure(runtime_ctx);
    http_shutdown.begin().await;
    let stop = StopHandle::ensure(runtime_ctx);
    tracing::info!("Stopping background workers");
    stop.stop().await;

    // Upgraded connection futures outlive the HTTP upgrade response.
    if !http_shutdown.drain_websockets(Duration::from_secs(6)).await {
        failures.record("WebSocket drain");
        tracing::warn!(
            failure_code = "websocket_shutdown_timeout",
            "WebSocket drain did not finish within the shutdown grace"
        );
    }

    // A single deadline bounds the startup-publication barrier. Every worker
    // starter has its own stop/admission fence; if a pre-publication operation
    // stalls, shutdown must still reach the worker drains instead of waiting
    // indefinitely on the outer bootstrap mutex.
    let timeout_duration = Duration::from_secs(5);
    let startup_deadline = tokio::time::Instant::now() + startup_barrier_timeout;

    let bootstrap_initialization = ServerBootstrapInitializationLock::ensure(runtime_ctx);
    let _bootstrap_guard = match tokio::time::timeout_at(
        startup_deadline,
        bootstrap_initialization.lock(),
    )
    .await
    {
        Ok(guard) => Some(guard),
        Err(_) => {
            failures.record("server bootstrap barrier");
            tracing::warn!(
                "Server bootstrap did not quiesce within the shutdown startup barrier; continuing with per-worker stop fences"
            );
            None
        }
    };

    // Direct event-runtime construction can bypass router bootstrap. Give its
    // publication owner the same bounded window before taking worker snapshots.
    let event_initialization =
        crate::services::event_transport_factory::EventRuntimeInitializationLock::ensure(
            runtime_ctx,
        );
    if !event_initialization
        .settle_for_shutdown(startup_deadline)
        .await
    {
        failures.record("event runtime startup barrier");
        tracing::warn!(
            "Event runtime preparation did not settle cleanly within the shutdown startup barrier"
        );
    }

    // Router bootstrap holds the lock above, but this public startup function
    // can also be invoked directly. Its own stop gate prevents late publication
    // if the shared startup barrier expires.
    let worker_initialization = ModuleArtifactMaintenanceInitializationLock::ensure(runtime_ctx);
    match tokio::time::timeout_at(startup_deadline, worker_initialization.0.lock()).await {
        Ok(guard) => drop(guard),
        Err(_) => {
            failures.record("module artifact startup barrier");
            tracing::warn!(
                "Module artifact maintenance initialization did not quiesce within the shutdown startup barrier"
            );
        }
    }

    // Direct observer startup can bypass router bootstrap. Bound its
    // check-stop -> spawn -> publish barrier by the same deadline.
    #[cfg(feature = "mod-social_graph")]
    {
        let observer_initialization = SocialGraphObserverInitializationLock::ensure(runtime_ctx);
        match tokio::time::timeout_at(startup_deadline, observer_initialization.0.lock()).await {
            Ok(guard) => drop(guard),
            Err(_) => {
                failures.record("Social Graph observer startup barrier");
                tracing::warn!(
                    "Social Graph observer initialization did not quiesce within the shutdown startup barrier"
                );
            }
        }
    }

    // Direct DLQ observer/projection startup uses a synchronous critical
    // section, so this lock cannot be held across an asynchronous operation.
    let dlq_observer_initialization = EventDlqObserverInitializationLock::ensure(runtime_ctx);
    let _dlq_observer_guard = dlq_observer_initialization
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    drop(_dlq_observer_guard);

    let storage_health_probe_drain = async {
        if !crate::services::storage_health_probe::drain_storage_health_probe(runtime_ctx).await {
            failures.record("storage health probe");
            tracing::warn!("Storage health probe did not finish within its shutdown grace");
        }
    };

    let rate_limit_cleanup_drain = async {
        // Retain the terminal registry even if shutdown wins before the first
        // initializer. Its mutex serializes the snapshot with publication.
        let registry = runtime_ctx.shared_get_or_insert_with(
            crate::middleware::rate_limit::RateLimitCleanupTaskRegistry::default,
        );
        let tasks = registry.close_and_take_tasks();
        if !await_cancelled_runtime_workers("Rate-limit cleanup", tasks, timeout_duration).await {
            failures.record("Rate-limit cleanup");
        }
    };

    let relay_drain = async {
        if let Some(worker) =
            take_direct_worker_for_shutdown::<OutboxRelayWorkerHandle>(runtime_ctx)
            && !await_runtime_worker_shutdown("Outbox relay worker", Some(worker.into_task())).await
        {
            failures.record("Outbox relay worker");
        }
    };

    let retention_drain = async {
        if let Some(worker) = runtime_ctx.shared_take::<OutboxRetentionWorkerHandle>()
            && !await_runtime_worker_shutdown("Outbox retention worker", Some(worker.into_task()))
                .await
        {
            failures.record("Outbox retention worker");
        }
    };

    let owner_receipt_retention_drain = async {
        if let Some(worker) = runtime_ctx.shared_take::<OwnerReceiptRetentionWorkerHandle>()
            && !await_runtime_worker_shutdown("Owner receipt retention worker", Some(worker.0))
                .await
        {
            failures.record("Owner receipt retention worker");
        }
    };

    let iggy_module_delivery_drain = async {
        if let Some(worker) =
            take_direct_worker_for_shutdown::<IggyModuleDeliveryWorkerHandle>(runtime_ctx)
        {
            drain_iggy_module_delivery(runtime_ctx, worker).await;
        }
    };
    let iggy_journal_publisher_drain = async {
        if let Some(worker) =
            take_direct_worker_for_shutdown::<IggyJournalPublisherHandle>(runtime_ctx)
        {
            drain_iggy_journal_publisher(runtime_ctx, worker).await;
        }
    };

    let auth_retention_drain = async {
        if let Some(worker) = runtime_ctx.shared_take::<AuthRetentionWorkerHandle>()
            && !await_runtime_worker_shutdown("Auth retention worker", Some(worker.into_task()))
                .await
        {
            failures.record("Auth retention worker");
        }
    };

    // The Core Auth recovery worker is started through the dispatcher gate.
    let auth_recovery_email_drain = async {
        if let Some(worker) =
            crate::services::module_event_dispatcher::take_dispatcher_started_worker_for_shutdown::<
                crate::services::email::RecoveryEmailWorkerHandle,
            >(runtime_ctx)
            && !await_module_worker_shutdown("Auth recovery email recovery", worker.into_task())
                .await
        {
            failures.record("Auth recovery email recovery");
        }
    };
    // Auth sends are request-spawned, not startup-owned. Their registry retains
    // task ownership after HTTP callers discard JoinHandles, and closes new
    // admission while allowing a bounded grace period for accepted sends.
    let auth_email_drain = async {
        if !crate::services::email::drain_auth_email_tasks(runtime_ctx).await {
            failures.record("auth email drain");
        }
    };
    let installer_job_drain = async {
        if !drain_installer_job_tasks(runtime_ctx).await {
            failures.record("installer job drain");
        }
    };

    let reaper_drain = async {
        if let Some(worker) = runtime_ctx.shared_take::<RemoteExecutorReaperHandle>()
            && !await_runtime_worker_shutdown(
                "Remote executor reaper worker",
                Some(worker.into_task()),
            )
            .await
        {
            failures.record("Remote executor reaper worker");
        }
    };

    #[cfg(feature = "mod-seo")]
    let seo_drain = async {
        if let Some(worker) = runtime_ctx.shared_take::<SeoBulkWorkerHandle>()
            && !await_runtime_worker_shutdown("SEO bulk worker", Some(worker.into_task())).await
        {
            failures.record("SEO bulk worker");
        }
    };
    #[cfg(not(feature = "mod-seo"))]
    let seo_drain = std::future::ready(());

    let module_work_drain = async {
        let initialization = ModuleWorkSchedulerInitializationLock::ensure(runtime_ctx);
        let deadline = tokio::time::Instant::now() + timeout_duration;
        let worker = match tokio::time::timeout_at(deadline, initialization.0.lock()).await {
            Ok(_guard) => runtime_ctx.shared_take::<ModuleWorkSchedulerHandle>(),
            Err(_) => {
                failures.record("module work startup barrier");
                tracing::warn!("Module work scheduler initialization did not stop within 5s");
                return;
            }
        };
        if let Some(worker) = worker
            && !await_runtime_worker_shutdown_until(
                "Module work scheduler",
                worker.into_task(),
                deadline,
            )
            .await
        {
            failures.record("Module work scheduler");
        }
    };

    #[cfg(feature = "mod-workflow")]
    let workflow_drain = async {
        let initialization = WorkflowCronSchedulerInitializationLock::ensure(runtime_ctx);
        let deadline = tokio::time::Instant::now() + timeout_duration;
        let worker = match tokio::time::timeout_at(deadline, initialization.0.lock()).await {
            Ok(_guard) => runtime_ctx.shared_take::<WorkflowCronSchedulerHandle>(),
            Err(_) => {
                failures.record("workflow startup barrier");
                tracing::warn!("Workflow cron scheduler initialization did not stop within 5s");
                return;
            }
        };
        if let Some(worker) = worker
            && !await_runtime_worker_shutdown_until(
                "Workflow cron scheduler",
                worker.into_task(),
                deadline,
            )
            .await
        {
            failures.record("Workflow cron scheduler");
        }
    };
    #[cfg(not(feature = "mod-workflow"))]
    let workflow_drain = std::future::ready(());

    let watchdog_drain = async {
        if let Some(worker) = runtime_ctx.shared_take::<crate::services::module_transition_watchdog::ModuleTransitionWatchdogHandle>()
            && !await_runtime_worker_shutdown("Module transition watchdog", Some(worker.into_task())).await
        {
            failures.record("Module transition watchdog");
        }
    };

    let module_event_dispatcher_drain = async {
        if let Some(worker) =
            crate::services::module_event_dispatcher::take_module_dispatcher_for_shutdown(
                runtime_ctx,
            )
        {
            // Request a cooperative drain first; the bounded helper aborts and
            // joins the dispatcher if an in-flight handler exceeds the deadline.
            worker.request_stop();
            if !await_runtime_worker_shutdown("Module event dispatcher", Some(worker.into_task()))
                .await
            {
                failures.record("Module event dispatcher");
            }
        }
    };

    let module_artifact_maintenance_drain = async {
        let initialization = ModuleArtifactMaintenanceInitializationLock::ensure(runtime_ctx);
        let deadline = tokio::time::Instant::now() + timeout_duration;
        let worker = match tokio::time::timeout_at(deadline, initialization.0.lock()).await {
            Ok(_guard) => runtime_ctx
                .shared_take::<crate::services::module_artifact_maintenance::ModuleArtifactMaintenanceHandle>(),
            Err(_) => {
                failures.record("module artifact startup barrier");
                tracing::warn!("Module artifact maintenance initialization did not stop within 5s");
                return;
            }
        };
        if let Some(worker) = worker
            && !await_runtime_worker_shutdown_until(
                "Module artifact maintenance",
                worker.into_task(),
                deadline,
            )
            .await
        {
            failures.record("Module artifact maintenance");
        }
    };

    #[cfg(feature = "mod-comments")]
    let comments_tcp_drain = async {
        if let Some(listener_task) = take_direct_worker_for_shutdown::<
            crate::services::comments_provider_runtime::CommentsTcpListenerTask,
        >(runtime_ctx)
            && !await_runtime_worker_shutdown_with_timeout(
                "Comments TCP listener",
                Some(listener_task.task),
                listener_task.shutdown_timeout,
            )
            .await
        {
            failures.record("Comments TCP listener");
        }
        runtime_ctx
            .shared_remove::<crate::services::comments_provider_runtime::CommentsTcpListenerHandle>(
            );
    };
    #[cfg(not(feature = "mod-comments"))]
    let comments_tcp_drain = std::future::ready(());

    #[cfg(feature = "mod-comments")]
    let comments_schedule_audit_handoff_drain = async {
        if let Some(worker) = take_direct_worker_for_shutdown::<
            crate::services::comments_provider_runtime::CommentsTcpDelegationScheduleAuditHandoffWorkerHandle,
        >(runtime_ctx)
            && !await_runtime_worker_shutdown(
                "Comments schedule audit handoff",
                worker.take_task(),
            )
            .await
        {
            failures.record("Comments schedule audit handoff");
        }
    };
    #[cfg(not(feature = "mod-comments"))]
    let comments_schedule_audit_handoff_drain = std::future::ready(());

    #[cfg(feature = "mod-commerce")]
    let paid_order_label_drain = async {
        if let Some(worker) =
            crate::services::module_event_dispatcher::take_dispatcher_started_worker_for_shutdown::<
                crate::services::paid_order_label_worker::PaidOrderCreateLabelWorkerHandle,
            >(runtime_ctx)
            && !await_module_worker_shutdown("Paid-order label", worker.into_task()).await
        {
            failures.record("Paid-order label");
        }
    };
    #[cfg(not(feature = "mod-commerce"))]
    let paid_order_label_drain = std::future::ready(());

    #[cfg(feature = "commerce-marketplace-financial")]
    let marketplace_financial_drain = async {
        if let Some(worker) =
            crate::services::module_event_dispatcher::take_dispatcher_started_worker_for_shutdown::<
                crate::services::marketplace_financial_worker::MarketplaceFinancialWorkerHandle,
            >(runtime_ctx)
            && !await_module_worker_shutdown("Marketplace financial", worker.into_task()).await
        {
            failures.record("Marketplace financial");
        }
    };
    #[cfg(not(feature = "commerce-marketplace-financial"))]
    let marketplace_financial_drain = std::future::ready(());

    #[cfg(feature = "mod-payment")]
    let payment_provider_drain = async {
        if let Some(worker) =
            crate::services::module_event_dispatcher::take_dispatcher_started_worker_for_shutdown::<
                crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
            >(runtime_ctx)
            && !await_module_worker_shutdown("Payment provider event", worker.into_task()).await
        {
            failures.record("Payment provider event");
        }
    };
    #[cfg(not(feature = "mod-payment"))]
    let payment_provider_drain = std::future::ready(());

    #[cfg(feature = "mod-product")]
    let product_media_drain = async {
        if let Some(worker) =
            crate::services::module_event_dispatcher::take_dispatcher_started_worker_for_shutdown::<
                crate::services::product_media_release_worker::ProductMediaReleaseWorkerHandle,
            >(runtime_ctx)
            && !await_module_worker_shutdown("Product media release", worker.into_task()).await
        {
            failures.record("Product media release");
        }
    };
    #[cfg(not(feature = "mod-product"))]
    let product_media_drain = std::future::ready(());

    let channel_cache_invalidation_drain = async {
        let tasks = crate::services::channel_cache_invalidation::take_listener_tasks_for_shutdown(
            runtime_ctx,
        )
        .await;
        if !await_cancelled_runtime_workers("Channel cache invalidation", tasks, timeout_duration)
            .await
        {
            failures.record("Channel cache invalidation");
        }
    };

    let rbac_cache_invalidation_drain = async {
        let tasks =
            crate::services::rbac_cache_invalidation::take_listener_tasks_for_shutdown(runtime_ctx)
                .await;
        if !await_cancelled_runtime_workers("RBAC cache invalidation", tasks, timeout_duration)
            .await
        {
            failures.record("RBAC cache invalidation");
        }
    };

    let rbac_generation_watchdog_drain = async {
        if let Some(task) =
            crate::services::rbac_invalidation_generation::take_watchdog_task_for_shutdown(
                runtime_ctx,
            )
            .await
            && !await_cancelled_runtime_workers(
                "RBAC invalidation generation watchdog",
                vec![task],
                timeout_duration,
            )
            .await
        {
            failures.record("RBAC invalidation generation watchdog");
        }
    };

    let event_forwarder_drain = async {
        if let Some(task) =
            crate::services::event_bus::take_forwarder_task_for_shutdown(runtime_ctx)
            && !await_runtime_worker_shutdown_with_timeout(
                "Event forwarder",
                Some(task),
                Duration::from_secs(30),
            )
            .await
        {
            failures.record("Event forwarder");
        }
    };

    let cache_redis_status_drain = async {
        let tasks =
            crate::services::cache_redis_status_monitor::take_tasks_for_shutdown(runtime_ctx).await;
        if !await_cancelled_runtime_workers("Cache Redis status monitor", tasks, timeout_duration)
            .await
        {
            failures.record("Cache Redis status monitor");
        }
    };

    let field_definition_cache_invalidation_drain = async {
        if let Some(task) =
            crate::services::field_definition_cache::take_invalidation_task_for_shutdown(
                runtime_ctx,
            )
            && !await_cancelled_runtime_workers(
                "Field definition cache invalidation",
                vec![task],
                timeout_duration,
            )
            .await
        {
            failures.record("Field definition cache invalidation");
        }
    };

    let field_definition_cache_reconciliation_drain = async {
        if let Some(task) =
            crate::services::field_definition_cache::take_task_for_shutdown(runtime_ctx)
            && !await_cancelled_runtime_workers(
                "Field definition cache reconciliation",
                vec![task],
                timeout_duration,
            )
            .await
        {
            failures.record("Field definition cache reconciliation");
        }
    };

    #[cfg(feature = "mod-seo")]
    let seo_redirect_cache_reconciliation_drain = async {
        if let Some(task) =
            crate::services::seo_redirect_cache_reconciliation::take_task_for_shutdown(runtime_ctx)
            && !await_cancelled_runtime_workers(
                "SEO redirect cache reconciliation",
                vec![task],
                timeout_duration,
            )
            .await
        {
            failures.record("SEO redirect cache reconciliation");
        }
    };
    #[cfg(not(feature = "mod-seo"))]
    let seo_redirect_cache_reconciliation_drain = std::future::ready(());

    let tenant_locale_generation_drain = async {
        let tasks = crate::services::tenant_locale_generation::take_listener_tasks_for_shutdown(
            runtime_ctx,
        )
        .await;
        if !await_cancelled_runtime_workers(
            "Tenant locale generation listener",
            tasks,
            timeout_duration,
        )
        .await
        {
            failures.record("Tenant locale generation listener");
        }
    };

    let tenant_cache_generation_drain = async {
        let tasks =
            crate::services::tenant_cache_generation::take_listener_tasks_for_shutdown(runtime_ctx)
                .await;
        if !await_cancelled_runtime_workers(
            "Tenant cache generation listener",
            tasks,
            timeout_duration,
        )
        .await
        {
            failures.record("Tenant cache generation listener");
        }
    };

    let event_dlq_duplicate_alert_drain = async {
        if let Some(mut worker) = runtime_ctx
            .shared_take::<crate::services::event_dlq_duplicate_alert_observer::EventDlqDuplicateAlertObserverHandle>()
            && !await_runtime_worker_shutdown(
                "Event DLQ duplicate alert observer",
                worker.take_task(),
            )
            .await
        {
            failures.record("Event DLQ duplicate alert observer");
        }
    };

    let event_dlq_duplicate_alert_observability_drain = async {
        if let Some(mut worker) = runtime_ctx
            .shared_take::<crate::services::event_dlq_duplicate_alert_observability::EventDlqDuplicateAlertObservabilityHandle>()
            && !await_runtime_worker_shutdown(
                "Event DLQ duplicate alert observability",
                worker.take_task(),
            )
            .await
        {
            failures.record("Event DLQ duplicate alert observability");
        }
    };

    let product_channel_reconciliation_drain = async {
        if let Some(worker) = take_direct_worker_for_shutdown::<
            crate::services::search_product_channel_reconciliation::ProductChannelProjectionWorkerHandle,
        >(runtime_ctx)
            && !await_runtime_worker_shutdown(
                "Product channel projection reconciliation",
                Some(worker.into_task()),
            )
            .await
        {
            failures.record("Product channel projection reconciliation");
        }
    };

    #[cfg(feature = "mod-product")]
    let product_index_refresh_drain = async {
        #[cfg(feature = "mod-product")]
        if let Some(worker) = take_direct_worker_for_shutdown::<
            crate::services::product_index_refresh_worker::ProductIndexRefreshWorkerHandle,
        >(runtime_ctx)
        {
            drain_fallible_event_worker(runtime_ctx, "Product index refresh", worker.into_task())
                .await;
        }
    };
    #[cfg(not(feature = "mod-product"))]
    let product_index_refresh_drain = std::future::ready(());

    #[cfg(feature = "mod-social_graph")]
    let social_graph_index_drain = async {
        #[cfg(feature = "mod-social_graph")]
        if let Some(worker) = take_direct_worker_for_shutdown::<
            crate::services::social_graph_index_worker::SocialGraphIndexWorkerHandle,
        >(runtime_ctx)
        {
            drain_fallible_event_worker(
                runtime_ctx,
                "Social Graph Index consumer",
                worker.into_task(),
            )
            .await;
        }
    };
    #[cfg(not(feature = "mod-social_graph"))]
    let social_graph_index_drain = std::future::ready(());

    #[cfg(feature = "mod-social_graph")]
    let social_graph_position_observer_drain = async {
        #[cfg(feature = "mod-social_graph")]
        if let Some(worker) = runtime_ctx
            .shared_take::<crate::services::social_graph_index_position_observer::SocialGraphIndexPositionObserverHandle>()
            && !await_runtime_worker_shutdown(
                "Social Graph Index position observer",
                Some(worker.into_task()),
            )
            .await
        {
            failures.record("Social Graph Index position observer");
        }
    };
    #[cfg(not(feature = "mod-social_graph"))]
    let social_graph_position_observer_drain = std::future::ready(());

    #[cfg(feature = "mod-social_graph")]
    let social_graph_poison_observer_drain = async {
        #[cfg(feature = "mod-social_graph")]
        if let Some(worker) = runtime_ctx
            .shared_take::<crate::services::social_graph_index_poison_observer::SocialGraphIndexPoisonObserverHandle>()
            && !await_runtime_worker_shutdown(
                "Social Graph Index poison observer",
                Some(worker.into_task()),
            )
            .await
        {
            failures.record("Social Graph Index poison observer");
        }
    };
    #[cfg(not(feature = "mod-social_graph"))]
    let social_graph_poison_observer_drain = std::future::ready(());

    #[cfg(feature = "mod-notifications")]
    let notification_outbox_drain = async {
        if let Some(worker) = take_direct_worker_for_shutdown::<crate::services::notification_outbox_intake_worker::NotificationOutboxIntakeWorkerHandle>(runtime_ctx)
            && !await_module_worker_shutdown("Notification outbox intake", worker.into_task()).await
        {
            failures.record("Notification outbox intake");
        }
    };
    #[cfg(not(feature = "mod-notifications"))]
    let notification_outbox_drain = std::future::ready(());

    #[cfg(feature = "mod-notifications")]
    let notification_candidate_drain = async {
        if let Some(worker) = take_direct_worker_for_shutdown::<
            crate::services::notification_candidate_worker::NotificationCandidateWorkerHandle,
        >(runtime_ctx)
            && !await_module_worker_shutdown("Notification candidate", worker.into_task()).await
        {
            failures.record("Notification candidate");
        }
    };
    #[cfg(not(feature = "mod-notifications"))]
    let notification_candidate_drain = std::future::ready(());

    #[cfg(feature = "mod-notifications")]
    let notification_fanout_drain = async {
        if let Some(worker) = take_direct_worker_for_shutdown::<
            crate::services::notification_fanout_worker::NotificationFanoutWorkerHandle,
        >(runtime_ctx)
            && !await_module_worker_shutdown("Notification fanout", worker.into_task()).await
        {
            failures.record("Notification fanout");
        }
    };
    #[cfg(not(feature = "mod-notifications"))]
    let notification_fanout_drain = std::future::ready(());

    #[cfg(feature = "mod-forum")]
    let forum_search_drain = async {
        if let Some(worker) = take_direct_worker_for_shutdown::<
            crate::services::forum_search_inbox_worker::ForumSearchInboxWorkerHandle,
        >(runtime_ctx)
            && !await_module_worker_shutdown("Forum search inbox", worker.into_task()).await
        {
            failures.record("Forum search inbox");
        }
    };
    #[cfg(not(feature = "mod-forum"))]
    let forum_search_drain = std::future::ready(());

    #[cfg(feature = "mod-forum")]
    let forum_search_contract_consumer_drain = async {
        if let Some(worker) = take_direct_worker_for_shutdown::<
            crate::services::forum_search_inbox_worker::ForumSearchContractConsumerWorkerHandle,
        >(runtime_ctx)
        {
            drain_fallible_event_worker(
                runtime_ctx,
                "Forum Search contract consumer",
                worker.into_task(),
            )
            .await;
        }
    };
    #[cfg(not(feature = "mod-forum"))]
    let forum_search_contract_consumer_drain = std::future::ready(());

    tokio::join!(
        storage_health_probe_drain,
        rate_limit_cleanup_drain,
        relay_drain,
        iggy_module_delivery_drain,
        iggy_journal_publisher_drain,
        retention_drain,
        owner_receipt_retention_drain,
        auth_retention_drain,
        auth_email_drain,
        auth_recovery_email_drain,
        installer_job_drain,
        reaper_drain,
        seo_drain,
        module_work_drain,
        workflow_drain,
        watchdog_drain,
        module_artifact_maintenance_drain,
        comments_tcp_drain,
        comments_schedule_audit_handoff_drain,
        channel_cache_invalidation_drain,
        rbac_cache_invalidation_drain,
        rbac_generation_watchdog_drain,
        cache_redis_status_drain,
        field_definition_cache_invalidation_drain,
        field_definition_cache_reconciliation_drain,
        seo_redirect_cache_reconciliation_drain,
        tenant_locale_generation_drain,
        tenant_cache_generation_drain,
        event_dlq_duplicate_alert_drain,
        event_dlq_duplicate_alert_observability_drain,
        product_channel_reconciliation_drain,
        product_index_refresh_drain,
        social_graph_index_drain,
        social_graph_position_observer_drain,
        social_graph_poison_observer_drain,
        paid_order_label_drain,
        marketplace_financial_drain,
        payment_provider_drain,
        product_media_drain,
        notification_outbox_drain,
        notification_candidate_drain,
        notification_fanout_drain,
        forum_search_drain,
        forum_search_contract_consumer_drain,
    );

    // Keep the dispatcher subscribed until all upstream producers, including
    // the Outbox relay's current durable pass, have finished. Stopping the
    // dispatcher in the parallel join could make an otherwise acknowledged
    // relay delivery fail after shutdown requested a graceful drain.
    module_event_dispatcher_drain.await;

    // The event forwarder is the last producer-side drain: dispatcher
    // handlers may enqueue final events while they finish, so only after
    // their join may the forwarder observe an empty queue and exit.
    event_forwarder_drain.await;
    if let Some(event_runtime) = runtime_ctx
        .shared_get::<std::sync::Arc<crate::services::event_transport_factory::EventRuntime>>()
        && event_runtime.iggy_consumer_runtime.is_some()
    {
        match tokio::time::timeout(timeout_duration, event_runtime.shutdown_iggy()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                failures.record("Iggy connector");
                tracing::warn!(%error, "Iggy connector shutdown failed");
            }
            Err(_) => {
                failures.record("Iggy connector");
                tracing::warn!("Iggy connector shutdown timed out");
            }
        }
    }
    // Value caches must remain available to admitted workers until their drain
    // has been attempted. Retire the handles only at the terminal boundary;
    // invalidation and coordination capabilities retain their separate owners.
    if let Some(cache) = runtime_ctx.shared_get::<rustok_cache::CacheService>() {
        cache.retire_value_backends();
        match tokio::time::timeout(timeout_duration, cache.wait_for_retired_value_backends()).await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                failures.record("Cache value backend drain");
                tracing::warn!(%error, "Cache value backend drain failed");
            }
            Err(_) => {
                failures.record("Cache value backend drain");
                tracing::warn!("Cache value backend drain timed out");
            }
        }
    }
    attempt.finished = true;
    failures.result()
}

/// Guard a task handle so cancellation of the shutdown future always requests
/// abort. A handle that remains unresponsive after the bounded abort grace is
/// released so the host shutdown path does not wait on it indefinitely.
struct ShutdownJoinHandle<T = ()>(Option<JoinHandle<T>>);

impl<T> ShutdownJoinHandle<T> {
    fn new(task: JoinHandle<T>) -> Self {
        Self(Some(task))
    }

    fn handle_mut(&mut self) -> &mut JoinHandle<T> {
        // INVARIANT: handle_mut is invoked only while the task is armed before disarm/completion.
        self.0.as_mut().expect("shutdown task handle is present")
    }

    fn abort(&self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }

    fn disarm(&mut self) {
        self.0.take();
    }
}

impl<T> Drop for ShutdownJoinHandle<T> {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}

/// Drain runtime-owned tasks after broadcasting stop. A graceful timeout
/// broadcasts abort and then joins only for a separate bounded grace period.
fn await_runtime_worker_shutdown(
    worker: &'static str,
    task: Option<JoinHandle<()>>,
) -> impl std::future::Future<Output = bool> {
    await_runtime_worker_shutdown_tasks(worker, task.into_iter().collect())
}

fn await_runtime_worker_shutdown_tasks(
    worker: &'static str,
    tasks: Vec<JoinHandle<()>>,
) -> impl std::future::Future<Output = bool> {
    await_runtime_worker_shutdown_tasks_with_timeout(worker, tasks, Duration::from_secs(5))
}

fn await_runtime_worker_shutdown_with_timeout(
    worker: &'static str,
    task: Option<JoinHandle<()>>,
    timeout_duration: Duration,
) -> impl std::future::Future<Output = bool> {
    await_runtime_worker_shutdown_tasks_with_timeout(
        worker,
        task.into_iter().collect(),
        timeout_duration,
    )
}

const RUNTIME_WORKER_ABORT_JOIN_GRACE: Duration = Duration::from_secs(1);

async fn join_shutdown_handle_until(
    worker: &'static str,
    mut task: ShutdownJoinHandle,
    deadline: tokio::time::Instant,
) {
    match tokio::time::timeout_at(deadline, task.handle_mut()).await {
        Ok(Ok(())) => task.disarm(),
        Ok(Err(error)) if error.is_cancelled() => task.disarm(),
        Ok(Err(error)) => {
            task.disarm();
            tracing::warn!(worker, ?error, "Worker exited with error after abort");
        }
        Err(_) => {
            tracing::warn!(
                worker,
                "Worker did not stop after abort grace; releasing its join handle to keep shutdown bounded"
            );
        }
    }
}

async fn abort_and_join_shutdown_handle_with_timeout(
    worker: &'static str,
    task: ShutdownJoinHandle,
    abort_join_grace: Duration,
) {
    task.abort();
    join_shutdown_handle_until(worker, task, tokio::time::Instant::now() + abort_join_grace).await;
}

fn await_runtime_worker_shutdown_until(
    worker: &'static str,
    task: JoinHandle<()>,
    deadline: tokio::time::Instant,
) -> impl std::future::Future<Output = bool> {
    let mut task = ShutdownJoinHandle::new(task);
    async move {
        match tokio::time::timeout_at(deadline, task.handle_mut()).await {
            Ok(Ok(())) => {
                task.disarm();
                true
            }
            Ok(Err(error)) => {
                task.disarm();
                tracing::warn!(worker, ?error, "Runtime worker exited with error");
                false
            }
            Err(_) => {
                tracing::warn!(worker, "Runtime worker shutdown timed out; aborting");
                abort_and_join_shutdown_handle_with_timeout(
                    worker,
                    task,
                    RUNTIME_WORKER_ABORT_JOIN_GRACE,
                )
                .await;
                false
            }
        }
    }
}

fn await_runtime_worker_shutdown_tasks_with_timeout(
    worker: &'static str,
    tasks: Vec<JoinHandle<()>>,
    timeout_duration: Duration,
) -> impl std::future::Future<Output = bool> {
    drain_runtime_worker_tasks(worker, tasks, timeout_duration, false)
}

/// Read-only listeners are deliberately cancelled instead of cooperatively
/// drained; a successful cancellation join is normal for these tasks only.
fn await_cancelled_runtime_workers(
    worker: &'static str,
    tasks: Vec<JoinHandle<()>>,
    timeout_duration: Duration,
) -> impl std::future::Future<Output = bool> {
    for task in &tasks {
        task.abort();
    }
    drain_runtime_worker_tasks(worker, tasks, timeout_duration, true)
}

fn drain_runtime_worker_tasks(
    worker: &'static str,
    tasks: Vec<JoinHandle<()>>,
    timeout_duration: Duration,
    cancellation_expected: bool,
) -> impl std::future::Future<Output = bool> {
    let tasks: Vec<ShutdownJoinHandle> = tasks.into_iter().map(ShutdownJoinHandle::new).collect();
    async move {
        let deadline = tokio::time::Instant::now() + timeout_duration;
        let mut remaining = tasks.into_iter();
        let mut completed = true;
        while let Some(mut task) = remaining.next() {
            match tokio::time::timeout_at(deadline, task.handle_mut()).await {
                Ok(Ok(())) => task.disarm(),
                Ok(Err(error)) if cancellation_expected && error.is_cancelled() => task.disarm(),
                Ok(Err(error)) => {
                    task.disarm();
                    completed = false;
                    tracing::warn!(worker, ?error, "Runtime worker exited with error");
                }
                Err(_) => {
                    tracing::warn!(
                        worker,
                        "Runtime worker shutdown timed out; aborting remaining tasks"
                    );
                    // Broadcast cancellation to the entire remaining group
                    // before waiting for any task's cleanup. A task's Drop
                    // may depend on resources owned by another group member.
                    let remaining: Vec<_> = std::iter::once(task).chain(remaining).collect();
                    for task in &remaining {
                        task.abort();
                    }
                    let abort_join_deadline =
                        tokio::time::Instant::now() + RUNTIME_WORKER_ABORT_JOIN_GRACE;
                    for task in remaining {
                        join_shutdown_handle_until(worker, task, abort_join_deadline).await;
                    }
                    return false;
                }
            }
        }
        if completed {
            tracing::info!(worker, "Runtime worker task drain completed");
        }
        completed
    }
}

/// Drain module-owned workers after broadcasting the shutdown signal. The
/// timeout mirrors host worker drains; durable recovery state survives a
/// process exit even if a provider or database call is still blocked.
fn await_module_worker_shutdown(
    worker: &'static str,
    task: JoinHandle<()>,
) -> impl std::future::Future<Output = bool> {
    await_module_worker_shutdown_with_timeout(worker, task, Duration::from_secs(5))
}

fn await_module_worker_shutdown_with_timeout(
    worker: &'static str,
    task: JoinHandle<()>,
    timeout_duration: Duration,
) -> impl std::future::Future<Output = bool> {
    let mut task = ShutdownJoinHandle::new(task);
    async move {
        match tokio::time::timeout(timeout_duration, task.handle_mut()).await {
            Ok(Ok(())) => {
                task.disarm();
                tracing::info!(worker, "Module worker stopped gracefully");
                true
            }
            Ok(Err(error)) => {
                task.disarm();
                tracing::warn!(worker, ?error, "Module worker exited with error");
                false
            }
            Err(_) => {
                tracing::warn!(worker, "Module worker shutdown timed out; aborting");
                abort_and_join_shutdown_handle_with_timeout(
                    worker,
                    task,
                    RUNTIME_WORKER_ABORT_JOIN_GRACE,
                )
                .await;
                false
            }
        }
    }
}

fn spawn_relay_worker_handle(
    relay_config: RelayRuntimeConfig,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> OutboxRelayWorkerHandle {
    let instance_id = OUTBOX_RELAY_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        worker = "outbox_relay",
        instance_id,
        "Starting runtime worker"
    );
    OutboxRelayWorkerHandle {
        instance_id,
        _handle: spawn_outbox_relay_worker(relay_config, stop_rx),
    }
}

fn spawn_outbox_retention_handle(
    retention_config: OutboxRetentionRuntimeConfig,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> OutboxRetentionWorkerHandle {
    let instance_id = OUTBOX_RETENTION_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        worker = "outbox_retention",
        instance_id,
        "Starting runtime worker"
    );
    OutboxRetentionWorkerHandle {
        instance_id,
        _handle: spawn_outbox_retention_worker(retention_config, stop_rx),
    }
}

fn spawn_auth_retention_handle(
    db: sea_orm::DatabaseConnection,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> AuthRetentionWorkerHandle {
    let instance_id = AUTH_RETENTION_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        worker = "auth_retention",
        instance_id,
        "Starting runtime worker"
    );
    AuthRetentionWorkerHandle {
        instance_id,
        _handle: tokio::spawn(auth_retention_loop(db, stop_rx)),
    }
}

fn auth_retention_removed_artifacts(
    purge: &crate::services::auth_retention::AuthRetentionPurge,
) -> bool {
    purge.sessions > 0
        || purge.invite_consumptions > 0
        || purge.invites > 0
        || purge.email_change_requests > 0
        || purge.recovery_email_intents > 0
        || purge.recovery_email_cancelled > 0
        || purge.oauth_tokens > 0
        || purge.oauth_authorization_codes > 0
}

const AUTH_RETENTION_SUCCESS_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const AUTH_RETENTION_FAILURE_RETRY_INTERVAL: Duration = Duration::from_secs(15 * 60);

fn auth_retention_next_delay(failed: bool) -> Duration {
    if failed {
        AUTH_RETENTION_FAILURE_RETRY_INTERVAL
    } else {
        AUTH_RETENTION_SUCCESS_INTERVAL
    }
}

async fn auth_retention_loop(
    db: sea_orm::DatabaseConnection,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    // Successful cleanup runs daily, but an unavailable database is retried
    // sooner so a short outage cannot suspend auth artifact retention for a day.
    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!("Auth retention worker received shutdown signal, exiting");
            return;
        }

        let failed = match crate::services::auth_retention::purge_expired_auth_artifacts(&db).await
        {
            Ok(purge) if auth_retention_removed_artifacts(&purge) => {
                tracing::info!(
                    sessions = purge.sessions,
                    invite_consumptions = purge.invite_consumptions,
                    invites = purge.invites,
                    email_change_requests = purge.email_change_requests,
                    recovery_email_intents = purge.recovery_email_intents,
                    recovery_email_cancelled = purge.recovery_email_cancelled,
                    oauth_tokens = purge.oauth_tokens,
                    oauth_authorization_codes = purge.oauth_authorization_codes,
                    "Purged expired auth artifacts past retention"
                );
                false
            }
            Ok(_) => false,
            Err(_error) => {
                tracing::error!(
                    error_code = "auth_retention_purge_failed",
                    retry_delay_seconds = AUTH_RETENTION_FAILURE_RETRY_INTERVAL.as_secs(),
                    "Auth retention worker failed to purge expired artifacts; retrying before the next daily cycle"
                );
                true
            }
        };

        tokio::select! {
            _ = tokio::time::sleep(auth_retention_next_delay(failed)) => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    tracing::info!("Auth retention worker received shutdown signal, exiting");
                    return;
                }
            }
        }
    }
}

fn spawn_remote_executor_reaper_handle(
    runtime_ctx: ServerRuntimeContext,
    scan_interval_ms: u64,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> RemoteExecutorReaperHandle {
    let instance_id = REMOTE_EXECUTOR_REAPER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        worker = "remote_executor_reaper",
        instance_id,
        "Starting runtime worker"
    );
    RemoteExecutorReaperHandle {
        instance_id,
        _handle: tokio::spawn(remote_executor_reaper_loop(
            runtime_ctx,
            scan_interval_ms,
            stop_rx,
        )),
    }
}

#[cfg(feature = "mod-seo")]
fn spawn_seo_bulk_worker_handle(
    service: SeoApplicationServices,
    stop_rx: tokio::sync::watch::Receiver<bool>,
    authorization: SeoWorkerAuthorization,
    bulk_enabled: bool,
    sitemap_enabled: bool,
    index_repair_enabled: bool,
) -> SeoBulkWorkerHandle {
    let instance_id = SEO_BULK_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        worker = "seo",
        instance_id,
        bulk_enabled,
        sitemap_enabled,
        index_repair_enabled,
        "Starting runtime worker"
    );
    SeoBulkWorkerHandle {
        instance_id,
        _handle: tokio::spawn(seo_worker_loop(
            service,
            stop_rx,
            authorization,
            bulk_enabled,
            sitemap_enabled,
            index_repair_enabled,
        )),
    }
}

/// Runs the database-only reaper pass until it completes or host shutdown is
/// signalled. Each candidate is committed in its own transaction, so cancelling
/// the pass preserves completed requeues and leaves uncommitted expired leases
/// eligible for discovery on the next run.
async fn run_remote_executor_reaper_pass<F>(
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    pass: F,
) -> Option<F::Output>
where
    F: std::future::Future,
{
    if !may_admit_next_worker_operation(stop_rx) {
        return None;
    }
    tokio::select! {
        biased;
        _ = stop_rx.changed() => None,
        result = pass => Some(result),
    }
}

async fn remote_executor_reaper_loop(
    runtime_ctx: ServerRuntimeContext,
    scan_interval_ms: u64,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    let governance = ModuleControlPlane::new(runtime_ctx.db_clone()).publication();
    let poll_interval = Duration::from_millis(scan_interval_ms.max(1));

    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!("Remote executor reaper received shutdown signal, exiting");
            return;
        }

        let Some(result) = run_remote_executor_reaper_pass(
            &mut stop_rx,
            governance.requeue_expired_remote_validation_claims(),
        )
        .await
        else {
            tracing::info!(
                "Remote executor reaper stopped during an active pass; committed requeues remain durable"
            );
            return;
        };
        match result {
            Ok(requeued) if requeued > 0 => tracing::info!(
                requeued,
                "Remote executor reaper requeued expired validation stage claims"
            ),
            Ok(_) => {}
            Err(_error) => tracing::error!(
                error_code = "remote_executor_reaper_failed",
                "Remote executor reaper failed to process expired validation stage claims"
            ),
        }

        tokio::select! {
            _ = tokio::time::sleep(poll_interval) => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    tracing::info!("Remote executor reaper received shutdown signal, exiting");
                    return;
                }
            }
        }
    }
}

#[cfg(feature = "mod-seo")]
fn seo_worker_runtime_extensions(
    runtime_ctx: &ServerRuntimeContext,
) -> Result<std::sync::Arc<ModuleRuntimeExtensions>> {
    runtime_ctx
        .shared_get::<std::sync::Arc<ModuleRuntimeExtensions>>()
        .ok_or_else(|| {
            Error::Message(
                "ModuleRuntimeExtensions are unavailable for SEO worker startup".to_string(),
            )
        })
}

#[cfg(feature = "mod-seo")]
fn prepare_seo_worker_service(ctx: &ServerRuntimeContext) -> Result<SeoApplicationServices> {
    let extensions = seo_worker_runtime_extensions(ctx)?;
    SeoApplicationServices::from_runtime_extensions(
        ctx.db_clone(),
        transactional_event_bus_from_context(ctx),
        extensions.as_ref(),
    )
    .map_err(|_| Error::Message("SEO worker target registry initialization failed".into()))
}

#[cfg(feature = "mod-seo")]
async fn seo_worker_loop(
    service: SeoApplicationServices,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
    authorization: SeoWorkerAuthorization,
    bulk_enabled: bool,
    sitemap_enabled: bool,
    index_repair_enabled: bool,
) {
    let poll_interval = Duration::from_millis(SEO_BULK_WORKER_POLL_INTERVAL_MS);

    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!("SEO bulk worker received shutdown signal, exiting");
            return;
        }

        if bulk_enabled {
            match service.bulk().execute_next_bulk_job(&authorization).await {
                Ok(Some(job)) => tracing::info!(
                    job_id = %job.id,
                    operation = %job.operation_kind.as_str(),
                    status = %job.status.as_str(),
                    "Executed queued SEO bulk job"
                ),
                Ok(None) => {}
                Err(_error) => tracing::error!(
                    error_code = "seo_bulk_job_execution_failed",
                    "SEO bulk worker failed to execute queued job"
                ),
            }
        }

        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!("SEO bulk worker received shutdown signal, exiting");
            return;
        }

        if sitemap_enabled {
            match service
                .bulk()
                .execute_next_sitemap_job(&authorization)
                .await
            {
                Ok(Some(job)) => tracing::info!(
                    job_id = %job.id,
                    status = %job.status,
                    "Executed queued SEO sitemap job phase"
                ),
                Ok(None) => {}
                Err(_error) => tracing::error!(
                    error_code = "seo_sitemap_job_execution_failed",
                    "SEO sitemap worker failed to execute queued job"
                ),
            }
        }

        if !may_admit_next_worker_operation(&stop_rx) {
            tracing::info!("SEO bulk worker received shutdown signal, exiting");
            return;
        }

        if index_repair_enabled {
            match service
                .bulk()
                .execute_next_index_repair_job(&authorization)
                .await
            {
                Ok(Some(result)) => tracing::info!(
                    target_type = ?result.target_type,
                    replay_mode = %result.replay_mode.as_str(),
                    repaired_count = result.repaired_count,
                    replayed_count = result.replayed_count,
                    "Executed queued SEO index repair/replay job"
                ),
                Ok(None) => {}
                Err(_error) => tracing::error!(
                    error_code = "seo_index_repair_job_execution_failed",
                    "SEO index repair worker failed to execute queued job"
                ),
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(poll_interval) => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    tracing::info!("SEO bulk worker received shutdown signal, exiting");
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        OutboxRelayWorkerHandle, OutboxRetentionWorkerHandle, ServerBootstrapInitializationLock,
        connect_runtime_workers_with_runtime, shutdown_runtime_workers,
    };
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use rustok_core::events::{EventBus, MemoryTransport};
    use rustok_outbox::{OutboxRelay, OutboxRetention, OutboxTransport};
    use rustok_test_utils::setup_test_db;
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::{sync::Arc, time::Duration};

    use crate::services::event_transport_factory::{
        EventRuntime, OutboxRetentionRuntimeConfig, RelayRuntimeConfig,
    };

    #[test]
    fn auth_retention_failure_retries_without_waiting_a_full_day() {
        assert_eq!(
            super::auth_retention_next_delay(false),
            Duration::from_secs(86_400)
        );
        assert_eq!(
            super::auth_retention_next_delay(true),
            Duration::from_secs(900)
        );
        assert!(
            super::auth_retention_next_delay(true) < super::auth_retention_next_delay(false),
            "a transient storage failure must not use the daily success interval"
        );
    }

    #[tokio::test]
    async fn host_shutdown_waits_for_in_flight_auth_email_delivery() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
        drop(crate::services::email::spawn_auth_email_task(
            &ctx,
            "host_shutdown_email",
            move || async move {
                started_tx.send(()).expect("signal started");
                finish_rx.await.expect("finish email");
                Ok(())
            },
        ));
        started_rx.await.expect("task started");

        let shutdown_ctx = ctx.clone();
        let shutdown = tokio::spawn(async move {
            shutdown_runtime_workers(&shutdown_ctx)
                .await
                .expect("runtime drains cleanly");
        });
        let stop = super::StopHandle::ensure(&ctx);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !stop.is_stopping() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("shutdown signalled");
        assert!(
            !shutdown.is_finished(),
            "host should await the pending email"
        );

        finish_tx.send(()).expect("release send");
        shutdown.await.expect("shutdown finishes after email");
    }

    #[tokio::test]
    async fn event_worker_close_failure_is_retained_by_runtime_drain() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        super::drain_fallible_event_worker(
            &ctx,
            "event cursor",
            tokio::spawn(async { Err(rustok_core::Error::External("close failed".into())) }),
        )
        .await;
        assert!(
            super::RuntimeShutdownFailures::ensure(&ctx)
                .result()
                .is_err()
        );

        super::drain_fallible_event_worker(&ctx, "event cursor", tokio::spawn(async { Ok(()) }))
            .await;
        assert!(
            super::RuntimeShutdownFailures::ensure(&ctx)
                .result()
                .is_err()
        );
    }

    #[test]
    fn direct_worker_shutdown_snapshot_waits_for_in_flight_registration() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let registration = super::DirectWorkerRegistrationLock::ensure(&ctx);
        let guard = registration
            .0
            .lock()
            .expect("hold direct worker registration gate");
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (taken_tx, taken_rx) = std::sync::mpsc::channel();
        let shutdown_ctx = ctx.clone();
        let take = std::thread::spawn(move || {
            ready_tx.send(()).expect("taking thread ready");
            let result = super::take_direct_worker_for_shutdown::<u64>(&shutdown_ctx);
            taken_tx.send(result).expect("report shutdown snapshot");
        });

        ready_rx.recv().expect("shutdown taker entered thread");
        assert!(
            taken_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "shutdown must wait while a direct starter owns publication"
        );
        // A direct starter that entered before stop may publish; the shutdown
        // taker must then capture and remove that handle, not detach it.
        ctx.shared_insert(42_u64);
        drop(guard);

        assert_eq!(
            taken_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("shutdown acquires the gate"),
            Some(42)
        );
        take.join().expect("shutdown thread joins");
        assert!(!ctx.shared_contains::<u64>());
    }

    #[cfg(feature = "mod-comments")]
    #[tokio::test]
    async fn comments_direct_worker_handles_wait_for_publication_before_shutdown_take() {
        use crate::services::comments_provider_runtime::{
            CommentsTcpDelegationScheduleAuditHandoffWorkerHandle, CommentsTcpListenerTask,
        };

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let registration = super::DirectWorkerRegistrationLock::ensure(&ctx);
        let guard = registration
            .0
            .lock()
            .expect("hold Comments final registration window");
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (taken_tx, taken_rx) = std::sync::mpsc::channel();
        let shutdown_ctx = ctx.clone();
        let taker = std::thread::spawn(move || {
            ready_tx.send(()).expect("shutdown taker begins");
            let listener =
                super::take_direct_worker_for_shutdown::<CommentsTcpListenerTask>(&shutdown_ctx);
            let handoff = super::take_direct_worker_for_shutdown::<
                CommentsTcpDelegationScheduleAuditHandoffWorkerHandle,
            >(&shutdown_ctx);
            taken_tx
                .send((listener, handoff))
                .expect("report both captured tasks");
        });

        ready_rx.recv().expect("shutdown taker thread started");
        assert!(
            taken_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "shutdown cannot take a Comments handle before publication finishes"
        );

        ctx.shared_insert(CommentsTcpListenerTask {
            task: tokio::spawn(std::future::pending()),
            shutdown_timeout: Duration::from_secs(1),
        });
        ctx.shared_insert(
            CommentsTcpDelegationScheduleAuditHandoffWorkerHandle::for_test(tokio::spawn(
                std::future::pending(),
            )),
        );
        drop(guard);

        let (listener, handoff) = taken_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("shutdown acquires both Comments task handles");
        taker.join().expect("shutdown taker thread completes");
        let listener = listener.expect("listener handle must be visible to shutdown");
        listener.task.abort();
        drop(listener.task.await);
        let handoff = handoff.expect("handoff handle must be visible to shutdown");
        let handoff_task = handoff.take_task().expect("handoff task is retained");
        handoff_task.abort();
        drop(handoff_task.await);
        assert!(!ctx.shared_contains::<CommentsTcpListenerTask>());
        assert!(!ctx.shared_contains::<CommentsTcpDelegationScheduleAuditHandoffWorkerHandle>());
    }

    #[tokio::test]
    async fn shutdown_waits_for_server_bootstrap_before_draining_workers() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let initialization = ServerBootstrapInitializationLock::ensure(&ctx);
        let guard = initialization.lock().await;
        let (finished_tx, mut finished_rx) = tokio::sync::oneshot::channel();
        let shutdown_ctx = ctx.clone();
        let shutdown = tokio::spawn(async move {
            shutdown_runtime_workers(&shutdown_ctx)
                .await
                .expect("runtime drains cleanly");
            finished_tx.send(()).expect("notify shutdown finished");
        });

        tokio::task::yield_now().await;
        assert!(
            finished_rx.try_recv().is_err(),
            "shutdown must not take its worker snapshot during bootstrap"
        );

        drop(guard);
        tokio::time::timeout(Duration::from_secs(5), finished_rx)
            .await
            .expect("shutdown should continue after bootstrap releases its lock")
            .expect("shutdown completion signal");
        shutdown.await.expect("shutdown task joins");
    }

    #[tokio::test]
    async fn shutdown_drains_handles_published_by_an_in_flight_direct_worker_initializer() {
        // Direct calls to connect_runtime_workers_with_runtime use this lock
        // without taking the router bootstrap lock. Simulate one such caller
        // that already passed its stop check but has not yet published a handle.
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let initialization = super::ModuleArtifactMaintenanceInitializationLock::ensure(&ctx);
        let guard = initialization.0.lock().await;

        let shutdown_ctx = ctx.clone();
        let shutdown = tokio::spawn(async move {
            shutdown_runtime_workers(&shutdown_ctx)
                .await
                .expect("runtime drains cleanly");
        });
        let stop = super::StopHandle::ensure(&ctx);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !stop.is_stopping() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("shutdown must broadcast the stop signal");

        assert!(
            !shutdown.is_finished(),
            "shutdown cannot snapshot handles until direct startup releases its lock"
        );

        // The old implementation could take its snapshot here, then lose this
        // newly registered handle forever. Use a trivially stoppable task so
        // the test does not spend the full five-second forced-abort deadline.
        let (task_finished_tx, task_finished_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            task_finished_tx
                .send(())
                .expect("notify late auth task finished");
        });
        ctx.shared_insert(super::AuthRetentionWorkerHandle {
            instance_id: 1,
            _handle: task,
        });
        drop(guard);

        tokio::time::timeout(Duration::from_secs(5), shutdown)
            .await
            .expect("shutdown should drain after initializer exits")
            .expect("shutdown task should complete");
        task_finished_rx.await.expect("late task should have run");
        assert!(
            !ctx.shared_contains::<super::AuthRetentionWorkerHandle>(),
            "late-registered handle must be removed and joined by the drain"
        );
    }

    #[tokio::test]
    async fn terminated_artifact_worker_is_retained_and_rejects_reconnect() {
        use crate::services::module_artifact_maintenance::ModuleArtifactMaintenanceHandle;

        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let task = tokio::spawn(async {
            panic!("test artifact worker failure");
        });
        let abort = task.abort_handle();
        tokio::time::timeout(Duration::from_secs(1), async {
            while !abort.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("test worker terminates");
        ctx.shared_insert(ModuleArtifactMaintenanceHandle {
            instance_id: 17,
            join_handle: task,
        });
        let error = connect_runtime_workers_with_runtime(ctx.clone())
            .await
            .expect_err("terminal durable worker requires runtime restart");
        assert!(
            error
                .to_string()
                .contains("Module artifact maintenance has terminated")
        );
        assert_eq!(
            ctx.shared_map::<ModuleArtifactMaintenanceHandle, _>(
                ModuleArtifactMaintenanceHandle::instance_id
            ),
            Some(17),
        );
        let snapshot = super::runtime_worker_snapshots(&ctx)
            .into_iter()
            .find(|worker| worker.name == "module_artifact_maintenance")
            .expect("required worker remains observable");
        assert!(snapshot.required);
        assert_eq!(snapshot.finished, Some(true));
        let error = super::shutdown_runtime_workers(&ctx)
            .await
            .expect_err("original panic remains available for shutdown accounting");
        assert!(error.to_string().contains("Module artifact maintenance"));
    }

    #[tokio::test]
    async fn background_worker_startup_fails_when_required_durable_storage_is_missing() {
        use crate::common::settings::RuntimeHostMode;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(db, settings);

        let error = connect_runtime_workers_with_runtime(ctx)
            .await
            .expect_err("worker host must not start without required durable storage");
        assert!(
            error
                .to_string()
                .contains("durable storage is not initialized")
        );
    }

    #[cfg(feature = "mod-workflow")]
    #[tokio::test]
    async fn workflow_cron_readiness_uses_the_bootstrap_requirement_marker() {
        use crate::common::settings::RuntimeHostMode;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        settings.runtime.background_workers.workflow_cron_enabled = true;
        let ctx = ServerRuntimeContext::new(db, settings);
        ctx.shared_insert(super::WorkflowCronSchedulerRequirement(false));

        let workflow = super::runtime_worker_snapshots(&ctx)
            .into_iter()
            .find(|worker| worker.name == "workflow_cron")
            .expect("workflow cron readiness snapshot must be registered");
        assert!(
            !workflow.required,
            "an intentionally disabled scheduler must not keep the worker host unready"
        );
    }

    #[cfg(feature = "mod-product")]
    #[test]
    fn elected_consumer_remains_required_without_a_handle() {
        use crate::services::product_index_refresh_worker::ProductIndexRefreshWorkerHandle;

        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let snapshot = || {
            super::runtime_worker_snapshots(&ctx)
                .into_iter()
                .find(|worker| worker.name == "product_index_refresh")
                .unwrap()
        };
        assert!(!snapshot().required);
        ctx.require_runtime_worker::<ProductIndexRefreshWorkerHandle>();
        ctx.clone()
            .require_runtime_worker::<ProductIndexRefreshWorkerHandle>();
        assert!(snapshot().required);
        assert_eq!(snapshot().finished, None);
        assert_eq!(
            super::RuntimeWorkerLifecycleState::from_worker_snapshot(
                snapshot().required,
                snapshot().finished,
                false,
            ),
            super::RuntimeWorkerLifecycleState::Starting,
        );
        assert!(!ctx.shared_contains::<ProductIndexRefreshWorkerHandle>());
        assert!(snapshot().required);
    }

    #[test]
    fn elected_auth_recovery_email_worker_remains_required_without_binding_or_handle() {
        use crate::common::settings::RuntimeHostMode;
        use crate::services::email::RecoveryEmailWorkerHandle;
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Full;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let snapshot = || {
            super::additional_runtime_worker_snapshots(&ctx)
                .into_iter()
                .find(|worker| worker.name == "auth_recovery_email_recovery")
                .unwrap()
        };
        assert!(!snapshot().required);
        ctx.require_runtime_worker::<RecoveryEmailWorkerHandle>();
        assert!(snapshot().required);
        assert_eq!(snapshot().finished, None);
    }

    #[tokio::test]
    async fn additional_workers_respect_host_modes_and_auth_retention_config() {
        use super::additional_runtime_worker_snapshots;
        use crate::common::settings::RuntimeHostMode;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for (mode, expected) in [
            (RuntimeHostMode::Full, true),
            (RuntimeHostMode::Worker, true),
            (RuntimeHostMode::Api, false),
            (RuntimeHostMode::AdminSsr, false),
            (RuntimeHostMode::StorefrontSsr, false),
            (RuntimeHostMode::RegistryOnly, false),
        ] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = mode;
            let ctx = ServerRuntimeContext::new(db.clone(), settings);
            let snapshots = additional_runtime_worker_snapshots(&ctx);
            for worker in &snapshots {
                let opt_in_consumer = matches!(
                    worker.name,
                    "product_index_refresh"
                        | "social_graph_index"
                        | "forum_search_inbox"
                        | "forum_search_contract_consumer"
                        | "notification_outbox_intake"
                        | "notification_fanout"
                        | "notification_candidate"
                        | "comments_tcp_listener"
                        | "comments_schedule_audit_handoff"
                        | "paid_order_create_label"
                        | "marketplace_financial_recovery"
                        | "auth_recovery_email_recovery"
                        | "event_forwarder"
                );
                let required = match worker.name {
                    "field_definition_cache_generation" => !matches!(
                        mode,
                        RuntimeHostMode::RegistryOnly | RuntimeHostMode::Worker
                    ),
                    "seo_redirect_cache_reconciliation" => !matches!(
                        mode,
                        RuntimeHostMode::RegistryOnly | RuntimeHostMode::Worker
                    ),
                    _ => expected && !opt_in_consumer,
                };
                assert_eq!(worker.required, required, "{}", worker.name);
                assert_eq!(worker.finished, None, "{}", worker.name);
            }
        }
        let mut settings = RustokSettings::default();
        settings.runtime.background_workers.auth_retention_enabled = false;
        let ctx = ServerRuntimeContext::new(db, settings);
        let auth = additional_runtime_worker_snapshots(&ctx)
            .into_iter()
            .find(|worker| worker.name == "auth_retention")
            .unwrap();
        assert!(!auth.required);
    }

    #[tokio::test]
    async fn shutdown_aborts_and_joins_rate_limit_cleanup_tasks() {
        use crate::middleware::rate_limit::RateLimitCleanupTaskRegistry;

        struct NotifyDrop(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for NotifyDrop {
            fn drop(&mut self) {
                if let Some(sender) = self.0.take()
                    && sender.send(()).is_err()
                {}
            }
        }

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel();
        let notify_drop = NotifyDrop(Some(stopped_tx));
        let registry = RateLimitCleanupTaskRegistry::default();
        registry
            .with_open(|tasks| {
                tasks.push(tokio::spawn(async move {
                    let _notify_drop = notify_drop;
                    std::future::pending::<()>().await;
                }));
                Ok(())
            })
            .expect("register cleanup task");
        ctx.shared_insert(registry.clone());

        super::shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime drains cleanly");

        stopped_rx
            .await
            .expect("cleanup worker must be dropped by shutdown");
        assert!(
            registry
                .with_open::<()>(|_| panic!("closed registry admitted work"))
                .is_err()
        );
        let retained = ctx.shared_get::<RateLimitCleanupTaskRegistry>().unwrap();
        assert!(
            retained
                .with_open::<()>(|_| panic!("shutdown replaced registry"))
                .is_err()
        );
        assert!(retained.close_and_take_tasks().is_empty());
    }

    #[tokio::test]
    async fn shutdown_before_rate_limit_initialization_leaves_a_closed_registry() {
        use crate::middleware::rate_limit::RateLimitCleanupTaskRegistry;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        assert!(!ctx.shared_contains::<RateLimitCleanupTaskRegistry>());

        super::shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime drains cleanly");

        let registry = ctx.shared_get_or_insert_with(RateLimitCleanupTaskRegistry::default);
        assert!(
            registry
                .with_open::<()>(|_| panic!("late startup admitted work"))
                .is_err()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn runtime_worker_group_aborts_all_members_before_joining_cleanup() {
        struct WaitForPeerDrop {
            peer: std::sync::mpsc::Receiver<()>,
            observed: Option<tokio::sync::oneshot::Sender<bool>>,
        }
        impl Drop for WaitForPeerDrop {
            fn drop(&mut self) {
                // Bounded even on regression: the old drain would not abort
                // the peer until this cleanup returned.
                let peer_stopped = self.peer.recv_timeout(Duration::from_secs(3)).is_ok();
                if let Some(observed) = self.observed.take()
                    && observed.send(peer_stopped).is_err()
                {}
            }
        }
        struct SignalPeerDrop(Option<std::sync::mpsc::Sender<()>>);
        impl Drop for SignalPeerDrop {
            fn drop(&mut self) {
                if let Some(sender) = self.0.take()
                    && sender.send(()).is_err()
                {}
            }
        }

        let (peer_tx, peer_rx) = std::sync::mpsc::channel();
        let (observed_tx, observed_rx) = tokio::sync::oneshot::channel();
        let (first_started_tx, first_started_rx) = tokio::sync::oneshot::channel();
        let first = tokio::spawn(async move {
            let _cleanup = WaitForPeerDrop {
                peer: peer_rx,
                observed: Some(observed_tx),
            };
            first_started_tx.send(()).expect("first task started");
            std::future::pending::<()>().await;
        });
        let (peer_started_tx, peer_started_rx) = tokio::sync::oneshot::channel();
        let peer = tokio::spawn(async move {
            let _cleanup = SignalPeerDrop(Some(peer_tx));
            peer_started_tx.send(()).expect("peer task started");
            std::future::pending::<()>().await;
        });
        first_started_rx.await.expect("first cleanup installed");
        peer_started_rx.await.expect("peer cleanup installed");

        super::await_runtime_worker_shutdown_tasks_with_timeout(
            "test worker group",
            vec![first, peer],
            Duration::from_millis(1),
        )
        .await;

        assert!(
            observed_rx.await.expect("first cleanup finished"),
            "all remaining tasks must be cancelled before the first join"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn runtime_worker_abort_join_grace_bounds_non_cancellable_blocking_task() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        let task = tokio::task::spawn_blocking(move || {
            started_tx.send(()).expect("blocking worker started");
            std::thread::sleep(Duration::from_millis(250));
            if finished_tx.send(()).is_err() {}
        });
        started_rx
            .await
            .expect("blocking worker must start before abort");

        super::abort_and_join_shutdown_handle_with_timeout(
            "test non-cancellable worker",
            super::ShutdownJoinHandle::new(task),
            Duration::from_millis(10),
        )
        .await;

        assert!(
            tokio::time::timeout(Duration::from_millis(20), finished_rx)
                .await
                .is_err(),
            "shutdown must release an unresponsive join handle after the abort grace"
        );
    }

    #[tokio::test]
    async fn runtime_worker_drain_aborts_and_joins_after_timeout() {
        struct NotifyDrop(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for NotifyDrop {
            fn drop(&mut self) {
                if let Some(sender) = self.0.take()
                    && sender.send(()).is_err()
                {}
            }
        }

        let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _notify_drop = NotifyDrop(Some(stopped_tx));
            started_tx.send(()).expect("notify runtime worker started");
            std::future::pending::<()>().await;
        });
        started_rx.await.expect("worker must start before timeout");

        super::await_runtime_worker_shutdown_with_timeout(
            "test runtime worker",
            Some(task),
            Duration::from_millis(1),
        )
        .await;

        stopped_rx
            .await
            .expect("timed-out worker must be aborted and joined");
    }

    #[cfg(feature = "mod-comments")]
    #[tokio::test]
    async fn shutdown_joins_comments_tcp_listener_after_broadcasting_stop() {
        use crate::services::comments_provider_runtime::{
            CommentsTcpListenerHandle, CommentsTcpListenerTask,
        };

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let mut stop = super::StopHandle::ensure(&ctx).subscribe();
        let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            if stop.changed().await.is_ok() && *stop.borrow() && stopped_tx.send(()).is_err() {}
        });
        ctx.shared_insert(CommentsTcpListenerHandle {
            instance_id: 1,
            local_addr: std::net::SocketAddr::from(([127, 0, 0, 1], 9000)),
        });
        ctx.shared_insert(CommentsTcpListenerTask {
            task,
            shutdown_timeout: Duration::from_secs(6),
        });

        super::shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime drains cleanly");

        stopped_rx.await.expect("listener must receive shutdown");
        assert!(!ctx.shared_contains::<CommentsTcpListenerHandle>());
        assert!(!ctx.shared_contains::<CommentsTcpListenerTask>());
    }

    #[tokio::test]
    async fn shutdown_aborts_supervisors_even_when_clone_handles_exist() {
        use crate::services::event_bus::EventForwarderHandle;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());

        let (forwarder, _abort_handles) = EventForwarderHandle::for_shutdown_test();
        let clone = forwarder.clone();
        ctx.shared_insert(forwarder);

        assert!(clone.is_running());
        super::shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime drains cleanly");

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!clone.is_running());
        assert!(!ctx.shared_contains::<EventForwarderHandle>());
    }

    #[tokio::test]
    async fn stop_handle_broadcasts_graceful_shutdown_signal() {
        let (stop_handle, mut initial_rx) = super::StopHandle::new();
        let mut subscribed_rx = stop_handle.subscribe();

        assert!(!*initial_rx.borrow());
        assert!(!*subscribed_rx.borrow());

        stop_handle.stop().await;

        initial_rx
            .changed()
            .await
            .expect("initial receiver should observe stop signal");
        subscribed_rx
            .changed()
            .await
            .expect("subscribed receiver should observe stop signal");
        assert!(*initial_rx.borrow());
        assert!(*subscribed_rx.borrow());
    }

    #[tokio::test]
    async fn started_event_worker_remains_owned_when_later_startup_is_cancelled() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let stop = super::StopHandle::ensure(&ctx);
        let mut stopped = stop.subscribe();
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        let worker = OutboxRelayWorkerHandle {
            instance_id: 1,
            _handle: tokio::spawn(async move {
                stopped.wait_for(|requested| *requested).await.unwrap();
                let _ = finished_tx.send(());
            }),
        };
        let mut startup = Box::pin(async {
            assert!(super::register_started_event_worker(&ctx, &stop, worker).is_ok());
            std::future::pending::<()>().await;
        });
        assert!(futures_util::poll!(&mut startup).is_pending());
        drop(startup);
        assert!(ctx.shared_contains::<OutboxRelayWorkerHandle>());

        super::shutdown_runtime_workers(&ctx).await.unwrap();
        finished_rx.await.unwrap();
        assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
    }

    #[tokio::test]
    async fn stopped_event_worker_registration_returns_handle_for_cleanup() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let stop = super::StopHandle::ensure(&ctx);
        stop.stop().await;
        let worker = OutboxRelayWorkerHandle {
            instance_id: 1,
            _handle: tokio::spawn(async {}),
        };
        let Err(worker) = super::register_started_event_worker(&ctx, &stop, worker) else {
            panic!("stopped runtime must not accept a worker");
        };
        assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
        worker.join().await.unwrap();
    }

    #[tokio::test]
    async fn iggy_consumer_admission_is_independent_of_outbox_relay() {
        use crate::common::settings::{EventDeliveryProfile, RuntimeHostMode};

        for relay_running in [false, true] {
            let db = sea_orm::DatabaseConnection::default();
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = RuntimeHostMode::Worker;
            let ctx = ServerRuntimeContext::new(db.clone(), settings);
            let stop = super::StopHandle::ensure(&ctx);
            let local = Arc::new(MemoryTransport::new());
            let relay_config = Some(RelayRuntimeConfig {
                interval: Duration::from_secs(60),
                relay: OutboxRelay::new(db, local.clone()),
            });
            ctx.shared_insert(Arc::new(EventRuntime {
                delivery_profile: EventDeliveryProfile::OutboxIggy,
                iggy_mode: Some(rustok_iggy::IggyMode::External),
                iggy_consumer_runtime: None,
                transport: local.clone(),
                listener_bus: local.event_bus(),
                relay_config,
                outbox_retention: None,
                owner_receipt_retention: None,
                channel_capacity: 128,
                relay_fallback_active: false,
            }));
            if relay_running {
                let mut stopped = stop.subscribe();
                ctx.shared_insert(OutboxRelayWorkerHandle {
                    instance_id: 1,
                    _handle: tokio::spawn(async move {
                        stopped
                            .wait_for(|requested| *requested)
                            .await
                            .expect("test stop signal");
                    }),
                });
            }

            let snapshots = super::runtime_worker_snapshots(&ctx);
            let iggy = snapshots
                .iter()
                .find(|worker| worker.name == "iggy_module_delivery")
                .unwrap();
            assert!(iggy.required);
            assert_eq!(iggy.finished, None);
            let outbox = snapshots
                .iter()
                .find(|worker| worker.name == "outbox_relay")
                .unwrap();
            assert!(outbox.required);
            assert_eq!(outbox.finished, relay_running.then_some(false));

            let error = super::start_event_delivery_workers(&ctx, &stop)
                .await
                .expect_err("missing Iggy consumer setup must fail startup");
            assert!(
                error
                    .to_string()
                    .contains("Iggy module delivery is missing")
            );
            stop.stop().await;
            if let Some(worker) = ctx.shared_take::<OutboxRelayWorkerHandle>() {
                worker.join().await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn event_worker_start_rejects_relay_configuration_that_conflicts_with_profile() {
        use crate::common::settings::{EventDeliveryProfile, RuntimeHostMode};

        for (profile, configure_relay) in [
            (EventDeliveryProfile::Outbox, false),
            (EventDeliveryProfile::OutboxIggy, false),
            (EventDeliveryProfile::Iggy, true),
        ] {
            let db = sea_orm::DatabaseConnection::default();
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = RuntimeHostMode::Worker;
            let ctx = ServerRuntimeContext::new(db.clone(), settings);
            let stop = super::StopHandle::ensure(&ctx);
            let local = Arc::new(MemoryTransport::new());
            let relay_config = configure_relay.then(|| RelayRuntimeConfig {
                interval: Duration::from_secs(60),
                relay: OutboxRelay::new(db, local.clone()),
            });
            ctx.shared_insert(Arc::new(EventRuntime {
                delivery_profile: profile,
                iggy_mode: None,
                iggy_consumer_runtime: None,
                transport: local.clone(),
                listener_bus: local.event_bus(),
                relay_config,
                outbox_retention: None,
                owner_receipt_retention: None,
                channel_capacity: 128,
                relay_fallback_active: false,
            }));

            let snapshot = super::runtime_worker_snapshots(&ctx)
                .into_iter()
                .find(|worker| worker.name == "outbox_relay")
                .expect("relay worker inventory");
            assert_eq!(snapshot.required, profile.requires_outbox_relay());
            assert_eq!(snapshot.finished, None);
            let error = super::start_event_delivery_workers(&ctx, &stop)
                .await
                .expect_err("mismatched relay configuration must fail before startup");
            assert!(
                error
                    .to_string()
                    .contains("Outbox relay configuration does not match")
            );
            assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
            assert!(!ctx.shared_contains::<super::IggyModuleDeliveryWorkerHandle>());
            assert!(!ctx.shared_contains::<super::IggyJournalPublisherHandle>());
        }
    }

    #[tokio::test]
    async fn connect_runtime_workers_is_idempotent_for_outbox_relay_handle() {
        let db = setup_test_db().await;
        // The retention worker prunes against `sys_events`, so the schema it
        // reads exists before the worker starts (a missing table would make every
        // run log a failure instead of proving the worker is wired).
        rustok_outbox::SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("outbox schema for the retention worker");
        let relay_config = RelayRuntimeConfig {
            interval: Duration::from_secs(60),
            relay: OutboxRelay::new(db.clone(), Arc::new(MemoryTransport::new())),
        };
        let runtime = Arc::new(EventRuntime {
            delivery_profile: crate::common::settings::EventDeliveryProfile::Outbox,
            iggy_mode: None,
            iggy_consumer_runtime: None,
            transport: Arc::new(OutboxTransport::new(db.clone())),
            listener_bus: EventBus::new(),
            relay_config: Some(relay_config),
            // Both outbox workers are resolved from the runtime, so enabling
            // retention here also proves the second handle is started once.
            outbox_retention: Some(OutboxRetentionRuntimeConfig {
                interval: Duration::from_secs(60),
                retention: OutboxRetention::new(db.clone()),
            }),
            owner_receipt_retention: None,
            channel_capacity: 128,
            relay_fallback_active: false,
        });
        let mut settings = RustokSettings::default();
        settings.runtime.background_workers.seo_bulk_enabled = false;
        settings.runtime.background_workers.seo_sitemap_enabled = false;
        settings.runtime.background_workers.seo_index_repair_enabled = false;
        let runtime_ctx = ServerRuntimeContext::new(db, settings);
        runtime_ctx.shared_insert(runtime);
        runtime_ctx.shared_insert(rustok_storage::StorageRuntime::in_memory());

        connect_runtime_workers_with_runtime(runtime_ctx.clone())
            .await
            .expect("first worker connect should succeed");
        let first_instance_id = runtime_ctx
            .shared_map::<OutboxRelayWorkerHandle, _>(OutboxRelayWorkerHandle::instance_id)
            .expect("relay handle should be stored");

        connect_runtime_workers_with_runtime(runtime_ctx.clone())
            .await
            .expect("second worker connect should be idempotent");
        let second_instance_id = runtime_ctx
            .shared_map::<OutboxRelayWorkerHandle, _>(OutboxRelayWorkerHandle::instance_id)
            .expect("relay handle should still be stored");

        assert_eq!(first_instance_id, second_instance_id);

        let first_retention_instance_id = runtime_ctx
            .shared_map::<OutboxRetentionWorkerHandle, _>(OutboxRetentionWorkerHandle::instance_id)
            .expect("retention handle should be stored");

        connect_runtime_workers_with_runtime(runtime_ctx.clone())
            .await
            .expect("third worker connect should be idempotent");
        let second_retention_instance_id = runtime_ctx
            .shared_map::<OutboxRetentionWorkerHandle, _>(OutboxRetentionWorkerHandle::instance_id)
            .expect("retention handle should still be stored");

        assert_eq!(
            first_retention_instance_id, second_retention_instance_id,
            "the retention worker must not be started twice"
        );

        let snapshots = super::runtime_worker_snapshots(&runtime_ctx);
        for name in ["outbox_relay", "outbox_retention"] {
            let snapshot = snapshots
                .iter()
                .find(|snapshot| snapshot.name == name)
                .expect("started Outbox worker must be visible to readiness");
            assert!(snapshot.required, "{name} must be required after startup");
            assert_eq!(snapshot.finished, Some(false), "{name} should be live");
        }

        // Gracefully shut down and drain background workers to avoid hanging tests
        super::shutdown_runtime_workers(&runtime_ctx)
            .await
            .expect("runtime drains cleanly");
    }

    #[test]
    fn runtime_worker_lifecycle_state_computes_correct_transitions_and_metrics() {
        use super::RuntimeWorkerLifecycleState;

        // When stop_requested is true, state is always Stopping
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(true, None, true),
            RuntimeWorkerLifecycleState::Stopping
        );
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(true, Some(false), true),
            RuntimeWorkerLifecycleState::Stopping
        );
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(false, Some(true), true),
            RuntimeWorkerLifecycleState::Stopping
        );

        // Required worker transitions
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(true, None, false),
            RuntimeWorkerLifecycleState::Starting
        );
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(true, Some(false), false),
            RuntimeWorkerLifecycleState::Ready
        );
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(true, Some(true), false),
            RuntimeWorkerLifecycleState::Failed
        );

        // Non-required worker transitions
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(false, None, false),
            RuntimeWorkerLifecycleState::Ready
        );
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(false, Some(false), false),
            RuntimeWorkerLifecycleState::Ready
        );
        assert_eq!(
            RuntimeWorkerLifecycleState::from_worker_snapshot(false, Some(true), false),
            RuntimeWorkerLifecycleState::Degraded
        );

        // String and metric representation
        assert_eq!(RuntimeWorkerLifecycleState::Starting.as_str(), "starting");
        assert_eq!(RuntimeWorkerLifecycleState::Starting.metric_value(), 1);

        assert_eq!(RuntimeWorkerLifecycleState::Ready.as_str(), "ready");
        assert_eq!(RuntimeWorkerLifecycleState::Ready.metric_value(), 2);

        assert_eq!(RuntimeWorkerLifecycleState::Degraded.as_str(), "degraded");
        assert_eq!(RuntimeWorkerLifecycleState::Degraded.metric_value(), 3);

        assert_eq!(RuntimeWorkerLifecycleState::Stopping.as_str(), "stopping");
        assert_eq!(RuntimeWorkerLifecycleState::Stopping.metric_value(), 4);

        assert_eq!(RuntimeWorkerLifecycleState::Failed.as_str(), "failed");
        assert_eq!(RuntimeWorkerLifecycleState::Failed.metric_value(), 5);
    }

    #[tokio::test]
    async fn stop_handle_send_replace_works_without_active_receivers_and_is_idempotent() {
        let (stop_handle, initial_rx) = super::StopHandle::new();
        // Drop the initial receiver to simulate 0 active listeners
        drop(initial_rx);

        assert!(!stop_handle.is_stopping());

        // Stop should store true even without active receivers
        stop_handle.stop().await;
        assert!(stop_handle.is_stopping());

        // Subscribing after stop immediately sees true
        let late_rx = stop_handle.subscribe();
        assert!(*late_rx.borrow());

        // Repeated stop is idempotent
        stop_handle.stop().await;
        assert!(stop_handle.is_stopping());
    }

    #[tokio::test]
    async fn waiting_direct_worker_startup_exits_on_stop_without_acquiring_lock() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let initialization = super::ModuleArtifactMaintenanceInitializationLock::ensure(&ctx);
        let _held = initialization.0.lock().await;
        let mut startup = Box::pin(connect_runtime_workers_with_runtime(ctx.clone()));
        assert!(futures_util::poll!(&mut startup).is_pending());

        super::StopHandle::ensure(&ctx).stop().await;
        tokio::time::timeout(Duration::from_secs(1), startup)
            .await
            .expect("shutdown interrupts queued worker startup")
            .expect("stopped worker startup is a no-op");
        assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
    }

    #[tokio::test]
    async fn connect_runtime_workers_skips_startup_if_already_stopping() {
        let db = setup_test_db().await;
        let runtime_ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let stop_handle = super::StopHandle::ensure(&runtime_ctx);
        stop_handle.stop().await;

        // connect_runtime_workers should notice is_stopping() and return Ok without starting workers
        let res = connect_runtime_workers_with_runtime(runtime_ctx.clone()).await;
        assert!(res.is_ok());
        assert!(!runtime_ctx.shared_contains::<OutboxRelayWorkerHandle>());
    }

    #[test]
    fn auth_retention_reports_individual_artifact_cleanup() {
        let email_change_only = crate::services::auth_retention::AuthRetentionPurge {
            email_change_requests: 2,
            ..Default::default()
        };
        assert!(super::auth_retention_removed_artifacts(&email_change_only));
        let oauth_only = crate::services::auth_retention::AuthRetentionPurge {
            oauth_tokens: 3,
            ..Default::default()
        };
        assert!(super::auth_retention_removed_artifacts(&oauth_only));
        let code_only = crate::services::auth_retention::AuthRetentionPurge {
            oauth_authorization_codes: 2,
            ..Default::default()
        };
        assert!(super::auth_retention_removed_artifacts(&code_only));
        assert!(!super::auth_retention_removed_artifacts(
            &crate::services::auth_retention::AuthRetentionPurge::default()
        ));
    }

    #[tokio::test]
    async fn cancelled_shutdown_drain_aborts_its_owned_task() {
        struct NotifyDrop(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for NotifyDrop {
            fn drop(&mut self) {
                if let Some(sender) = self.0.take()
                    && sender.send(()).is_err()
                {}
            }
        }

        let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _notify_drop = NotifyDrop(Some(stopped_tx));
            started_tx.send(()).expect("notify drain worker started");
            std::future::pending::<()>().await;
        });
        started_rx.await.expect("worker must start");

        let mut drain = Box::pin(super::await_runtime_worker_shutdown(
            "cancelled test worker",
            Some(task),
        ));
        tokio::select! {
            _ = &mut drain => panic!("pending worker unexpectedly completed"),
            _ = tokio::time::sleep(Duration::from_millis(1)) => {}
        }
        drop(drain);

        stopped_rx
            .await
            .expect("dropping the drain must abort the owned worker");
    }

    #[tokio::test]
    async fn module_worker_join_finishes_after_watched_shutdown() {
        let (stop, mut rx) = super::StopHandle::new();
        let complete = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed = complete.clone();
        let handle = tokio::spawn(async move {
            rx.changed().await.expect("shutdown broadcast");
            assert!(*rx.borrow());
            observed.store(true, std::sync::atomic::Ordering::SeqCst);
        });

        stop.stop().await;
        super::await_module_worker_shutdown("shutdown-regression", handle).await;
        assert!(complete.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn module_worker_drain_aborts_and_joins_after_timeout() {
        struct NotifyDrop(Option<tokio::sync::oneshot::Sender<()>>);
        impl Drop for NotifyDrop {
            fn drop(&mut self) {
                if let Some(sender) = self.0.take()
                    && sender.send(()).is_err()
                {}
            }
        }

        let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _notify_drop = NotifyDrop(Some(stopped_tx));
            started_tx.send(()).expect("notify module worker started");
            std::future::pending::<()>().await;
        });
        started_rx.await.expect("module worker must start");

        super::await_module_worker_shutdown_with_timeout(
            "test module worker",
            task,
            Duration::from_millis(1),
        )
        .await;

        stopped_rx
            .await
            .expect("timed-out module worker must be aborted and joined");
    }

    #[cfg(feature = "mod-payment")]
    #[tokio::test]
    async fn shutdown_drains_payment_provider_event_recovery_worker() {
        let db = setup_test_db().await;
        let runtime_ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let stop = super::StopHandle::ensure(&runtime_ctx);
        let worker =
            crate::services::payment_provider_event_worker::spawn_payment_provider_event_worker(
                runtime_ctx.clone(),
                stop.subscribe(),
            );
        assert!(worker.instance_id() > 0);
        runtime_ctx.shared_insert(worker);
        assert!(runtime_ctx.shared_contains::<
            crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
        >());

        tokio::time::timeout(
            Duration::from_secs(5),
            super::shutdown_runtime_workers(&runtime_ctx),
        )
        .await
        .expect("payment recovery task must drain on shutdown")
        .expect("payment recovery shutdown succeeds");
        assert!(stop.is_stopping());
        assert!(!runtime_ctx.shared_contains::<
            crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
        >());
    }

    #[tokio::test]
    async fn shutdown_aborts_invalidation_and_event_supervisors_even_with_live_clones() {
        use crate::common::settings::RuntimeHostMode;
        use crate::services::channel_cache_invalidation::ChannelCacheInvalidationListenerHandle;
        use crate::services::event_bus::EventForwarderHandle;
        use crate::services::rbac_cache_invalidation::RbacCacheInvalidationListenerHandle;
        use crate::services::rbac_invalidation_generation::RbacInvalidationGenerationWatchdogHandle;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(db, settings);
        let (channel, mut tasks) = ChannelCacheInvalidationListenerHandle::for_shutdown_test();
        let (rbac, other) = RbacCacheInvalidationListenerHandle::for_shutdown_test();
        tasks.extend(other);
        let (watchdog, other) = RbacInvalidationGenerationWatchdogHandle::for_shutdown_test();
        tasks.extend(other);
        let (forwarder, other) = EventForwarderHandle::for_shutdown_test();
        tasks.extend(other);
        // Retain clones to prove shutdown does not rely on the last Arc being dropped.
        ctx.shared_insert(channel.clone());
        ctx.shared_insert(rbac.clone());
        ctx.shared_insert(watchdog.clone());
        ctx.shared_insert(forwarder.clone());
        let forwarder_snapshot = super::additional_runtime_worker_snapshots(&ctx)
            .into_iter()
            .find(|snapshot| snapshot.name == "event_forwarder")
            .expect("started event forwarder must be visible to readiness");
        assert!(forwarder_snapshot.required);
        assert_eq!(forwarder_snapshot.finished, Some(false));
        assert!(tasks.iter().all(|task| !task.is_finished()));

        super::shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime drains cleanly");
        tokio::time::timeout(Duration::from_secs(2), async {
            while tasks.iter().any(|task| !task.is_finished()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("all supervisor tasks must be aborted");
        assert!(!channel.is_running());
        assert!(!rbac.is_running());
        assert!(!watchdog.is_running());
        assert!(!forwarder.is_running());
        assert!(!ctx.shared_contains::<ChannelCacheInvalidationListenerHandle>());
        assert!(!ctx.shared_contains::<RbacCacheInvalidationListenerHandle>());
        assert!(!ctx.shared_contains::<RbacInvalidationGenerationWatchdogHandle>());
        assert!(!ctx.shared_contains::<EventForwarderHandle>());
    }

    #[cfg(feature = "mod-comments")]
    #[tokio::test]
    async fn comments_listener_and_audit_handoff_workers_are_required_when_started() {
        use super::runtime_worker_snapshots;
        use crate::common::settings::RuntimeHostMode;
        use crate::services::comments_provider_runtime::{
            CommentsTcpDelegationScheduleAuditHandoffWorkerHandle, CommentsTcpListenerTask,
        };

        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Full;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let stop = super::StopHandle::ensure(&ctx);

        ctx.require_runtime_worker::<CommentsTcpListenerTask>();
        ctx.require_runtime_worker::<CommentsTcpDelegationScheduleAuditHandoffWorkerHandle>();
        let mut listener_stop = stop.subscribe();
        let listener_task = tokio::spawn(async move {
            drop(listener_stop.changed().await);
        });
        ctx.shared_insert(CommentsTcpListenerTask {
            task: listener_task,
            shutdown_timeout: Duration::from_secs(6),
        });

        let mut handoff_stop = stop.subscribe();
        let handoff_task = tokio::spawn(async move {
            drop(handoff_stop.changed().await);
        });
        ctx.shared_insert(
            CommentsTcpDelegationScheduleAuditHandoffWorkerHandle::for_test(handoff_task),
        );

        let snapshots = runtime_worker_snapshots(&ctx);
        for name in ["comments_tcp_listener", "comments_schedule_audit_handoff"] {
            let snapshot = snapshots
                .iter()
                .find(|snapshot| snapshot.name == name)
                .expect("started Comments worker must be visible to readiness");
            assert!(snapshot.required, "{name} must be required after startup");
            assert_eq!(snapshot.finished, Some(false), "{name} should be live");
        }

        super::shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime drains cleanly");
        assert!(!ctx.shared_contains::<CommentsTcpListenerTask>());
        assert!(!ctx.shared_contains::<CommentsTcpDelegationScheduleAuditHandoffWorkerHandle>());
        for name in ["comments_tcp_listener", "comments_schedule_audit_handoff"] {
            let snapshot = runtime_worker_snapshots(&ctx)
                .into_iter()
                .find(|snapshot| snapshot.name == name)
                .expect("elected worker must remain visible after handle removal");
            assert!(snapshot.required);
            assert_eq!(snapshot.finished, None);
        }
    }

    #[tokio::test]
    async fn shutdown_drains_outbox_relay_before_stopping_module_dispatcher() {
        use crate::services::module_event_dispatcher::ModuleEventDispatcherHandle;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        ctx.shared_insert(ModuleEventDispatcherHandle::for_test());

        let mut stop_rx = super::StopHandle::ensure(&ctx).subscribe();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<()>();
        let in_flight_relay = tokio::spawn(async move {
            stop_rx.changed().await.expect("shutdown signalled");
            started_tx.send(()).expect("relay started draining");
            finish_rx.await.expect("complete acknowledged delivery");
        });
        ctx.shared_insert(OutboxRelayWorkerHandle {
            instance_id: 1,
            _handle: in_flight_relay,
        });

        let shutdown_ctx = ctx.clone();
        let shutdown = tokio::spawn(async move {
            shutdown_runtime_workers(&shutdown_ctx)
                .await
                .expect("runtime drains cleanly");
        });
        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .expect("relay receives shutdown")
            .expect("relay begins its in-flight drain");
        assert!(
            ctx.shared_contains::<ModuleEventDispatcherHandle>(),
            "the dispatcher must remain registered until the relay completes"
        );
        finish_tx.send(()).expect("release relay");
        tokio::time::timeout(Duration::from_secs(3), shutdown)
            .await
            .expect("shutdown finishes after relay")
            .expect("shutdown task joins");

        assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
        assert!(!ctx.shared_contains::<ModuleEventDispatcherHandle>());
    }

    #[tokio::test]
    async fn concurrent_shutdown_preserves_producer_drain_order_after_bootstrap_timeout() {
        use crate::services::module_event_dispatcher::ModuleEventDispatcherHandle;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        ctx.shared_insert(ModuleEventDispatcherHandle::for_test());
        let bootstrap = ServerBootstrapInitializationLock::ensure(&ctx);
        let bootstrap_guard = bootstrap.lock().await;

        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        assert!(super::spawn_installer_job_task(&ctx, async move {
            release_rx.await.expect("complete accepted producer work");
        }));
        let registry = ctx
            .shared_get::<Arc<super::InstallerJobTaskRegistry>>()
            .expect("installer task registry is published");

        let first_ctx = ctx.clone();
        let barrier_timeout = Duration::from_millis(10);
        let first = tokio::spawn(async move {
            super::shutdown_runtime_workers_with_startup_barrier(&first_ctx, barrier_timeout)
                .await
                .expect_err("held bootstrap barrier makes shutdown incomplete")
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if registry
                    .state
                    .lock()
                    .expect("installer registry lock")
                    .closed
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("first shutdown must reach producer drain despite held bootstrap lock");

        let mut second = Box::pin(super::shutdown_runtime_workers_with_startup_barrier(
            &ctx,
            barrier_timeout,
        ));
        assert!(
            tokio::time::timeout(Duration::from_millis(250), second.as_mut())
                .await
                .is_err(),
            "second shutdown must wait for the first drain, not bypass its producer stage"
        );
        assert!(
            ctx.shared_contains::<ModuleEventDispatcherHandle>(),
            "dispatcher must remain registered while accepted installer work is pending"
        );

        release_tx.send(()).expect("release producer");
        let first_error = tokio::time::timeout(Duration::from_secs(3), first)
            .await
            .expect("first shutdown finishes")
            .expect("first shutdown task joins");
        assert!(first_error.to_string().contains("server bootstrap barrier"));
        drop(bootstrap_guard);
        let second_error = tokio::time::timeout(Duration::from_secs(3), second)
            .await
            .expect("second shutdown finishes after the first")
            .expect_err("a second drain must preserve the first failure");
        assert!(
            second_error
                .to_string()
                .contains("server bootstrap barrier")
        );
        assert!(!ctx.shared_contains::<ModuleEventDispatcherHandle>());
    }

    #[tokio::test]
    async fn clean_shutdown_is_not_restarted_by_a_later_waiter() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        super::shutdown_runtime_workers(&ctx)
            .await
            .expect("first shutdown completes cleanly");

        let bootstrap = ServerBootstrapInitializationLock::ensure(&ctx);
        let _held = bootstrap.lock().await;
        super::shutdown_runtime_workers_with_startup_barrier(&ctx, Duration::ZERO)
            .await
            .expect("a completed shutdown must not re-enter startup barriers");
    }

    #[tokio::test]
    async fn shutdown_failure_remains_visible_after_repeated_drain() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let worker = tokio::spawn(async { panic!("test worker failure") });
        ctx.shared_insert(super::ModuleWorkSchedulerHandle::new(worker));
        let error = super::shutdown_runtime_workers(&ctx)
            .await
            .expect_err("worker panic must fail shutdown");
        assert!(error.to_string().contains("Module work scheduler"));
        let repeated = super::shutdown_runtime_workers(&ctx)
            .await
            .expect_err("draining an empty registry must not erase the failure");
        assert!(repeated.to_string().contains("Module work scheduler"));
    }

    #[tokio::test]
    async fn cancelling_shutdown_waiter_preserves_owned_producer_and_drain_order() {
        use crate::services::module_event_dispatcher::ModuleEventDispatcherHandle;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        ctx.shared_insert(ModuleEventDispatcherHandle::for_test());
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        assert!(super::spawn_installer_job_task(&ctx, async move {
            release_rx.await.expect("release accepted producer");
            finished_tx.send(()).expect("producer completion observed");
        }));
        let registry = ctx
            .shared_get::<Arc<super::InstallerJobTaskRegistry>>()
            .expect("installer registry");
        let first_ctx = ctx.clone();
        let first = tokio::spawn(async move { super::shutdown_runtime_workers(&first_ctx).await });
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if registry.state.lock().expect("registry mutex").closed {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("drain owns accepted producer");

        first.abort();
        assert!(first.await.expect_err("waiter cancelled").is_cancelled());
        let mut second = Box::pin(super::shutdown_runtime_workers(&ctx));
        assert!(
            tokio::time::timeout(Duration::from_millis(20), second.as_mut())
                .await
                .is_err(),
            "another waiter must not bypass the owned producer drain"
        );
        assert!(ctx.shared_contains::<ModuleEventDispatcherHandle>());
        drop(second);

        // No shutdown caller is awaiting the task here. It must still own
        // the accepted producer and continue through downstream stages.
        release_tx.send(()).expect("producer was not aborted");
        tokio::time::timeout(Duration::from_secs(2), finished_rx)
            .await
            .expect("producer finishes without a waiter")
            .expect("producer completion signal");
        tokio::time::timeout(Duration::from_secs(2), async {
            while ctx.shared_contains::<ModuleEventDispatcherHandle>() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owned drain continues to dispatcher without a waiter");
        tokio::time::timeout(
            Duration::from_secs(3),
            super::shutdown_runtime_workers(&ctx),
        )
        .await
        .expect("later waiter joins owned drain")
        .expect("waiter cancellation is not a worker failure");
    }

    #[tokio::test]
    async fn cancelling_actual_runtime_drain_preserves_failure_evidence() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let bootstrap = ServerBootstrapInitializationLock::ensure(&ctx);
        let guard = bootstrap.lock().await;
        let mut waiter = Box::pin(super::shutdown_runtime_workers(&ctx));
        assert!(
            tokio::time::timeout(Duration::from_millis(10), waiter.as_mut())
                .await
                .is_err()
        );
        drop(waiter);
        let owner = super::RuntimeShutdownDrain::ensure(&ctx);
        {
            let state = owner.0.lock().await;
            let super::RuntimeShutdownState::Draining(task) = &*state else {
                panic!("expected an owned drain");
            };
            task.abort();
        }
        let error = super::shutdown_runtime_workers(&ctx)
            .await
            .expect_err("actual drain cancellation is a failure");
        assert!(error.to_string().contains("runtime drain task failed"));
        drop(guard);
        let repeated = super::shutdown_runtime_workers(&ctx)
            .await
            .expect_err("repeated drain retains cancellation evidence");
        assert!(repeated.to_string().contains("runtime drain task failed"));
    }

    #[tokio::test]
    async fn explicitly_cancelled_listener_is_not_a_shutdown_failure() {
        let task = tokio::spawn(std::future::pending::<()>());
        assert!(
            super::await_cancelled_runtime_workers(
                "test listener",
                vec![task],
                Duration::from_secs(1),
            )
            .await
        );
    }

    #[tokio::test]
    async fn shutdown_runtime_workers_concurrently_drains_module_work_handle() {
        let db = setup_test_db().await;
        let runtime_ctx = ServerRuntimeContext::new(db, RustokSettings::default());

        let stop = super::StopHandle::ensure(&runtime_ctx).subscribe();
        let join_handle = tokio::spawn(async move {
            let mut stop = stop;
            drop(stop.changed().await);
        });

        let worker_handle = super::ModuleWorkSchedulerHandle::new(join_handle);
        assert!(!worker_handle.is_finished());
        assert!(worker_handle.instance_id() > 0);

        runtime_ctx.shared_insert(worker_handle);
        assert!(runtime_ctx.shared_contains::<super::ModuleWorkSchedulerHandle>());

        super::shutdown_runtime_workers(&runtime_ctx)
            .await
            .expect("runtime drains cleanly");

        assert!(!runtime_ctx.shared_contains::<super::ModuleWorkSchedulerHandle>());
        assert!(super::StopHandle::ensure(&runtime_ctx).is_stopping());
    }
}

#[cfg(test)]
mod installer_job_task_registry_tests {
    use super::{InstallerJobTaskRegistry, drain_installer_job_tasks, spawn_installer_job_task};
    use std::time::Duration;

    #[tokio::test]
    async fn installer_job_tasks_are_drained_and_admission_closes() {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite database");
        let ctx = super::ServerRuntimeContext::new(
            db,
            crate::common::settings::RustokSettings::default(),
        );
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();

        assert!(spawn_installer_job_task(&ctx, async move {
            started_tx.send(()).expect("notify installer task started");
            drop(release_rx.await);
        }));
        started_rx.await.expect("installer task started");

        let drain_ctx = ctx.clone();
        let drain = tokio::spawn(async move {
            drain_installer_job_tasks(&drain_ctx).await;
        });
        tokio::task::yield_now().await;
        assert!(
            !drain.is_finished(),
            "shutdown must join accepted installer work"
        );

        release_tx.send(()).expect("release installer task");
        tokio::time::timeout(Duration::from_secs(2), drain)
            .await
            .expect("installer drain completes")
            .expect("installer drain task joins");

        assert!(
            !spawn_installer_job_task(&ctx, async {}),
            "shutdown must permanently close installer task admission"
        );
    }

    #[tokio::test]
    async fn concurrent_installer_drains_wait_for_the_same_accepted_work() {
        let registry = InstallerJobTaskRegistry::default();
        let (stop, _receiver) = super::StopHandle::new();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        assert!(registry.spawn(&stop, async move {
            release_rx.await.expect("release accepted work");
        }));

        let mut first = Box::pin(registry.drain());
        assert!(
            tokio::time::timeout(Duration::from_millis(10), first.as_mut())
                .await
                .is_err()
        );
        assert!(registry.state.lock().unwrap().closed);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), registry.drain())
                .await
                .is_err(),
            "a second drain must not report success while accepted work is running"
        );

        release_tx.send(()).unwrap();
        assert!(first.await);
        assert!(registry.drain().await);
    }

    #[tokio::test]
    async fn cancelled_actual_installer_drain_cannot_report_later_clean_shutdown() {
        let registry = InstallerJobTaskRegistry::default();
        let (stop, _receiver) = super::StopHandle::new();
        assert!(registry.spawn(&stop, std::future::pending::<()>()));
        let mut drain = Box::pin(registry.drain());
        assert!(
            tokio::time::timeout(Duration::from_millis(10), drain.as_mut())
                .await
                .is_err()
        );
        assert!(registry.state.lock().unwrap().closed);

        drop(drain);
        assert!(!registry.drain().await);
        assert!(!registry.spawn(&stop, async {}));
    }

    #[tokio::test]
    async fn stuck_installer_job_tasks_are_aborted_after_the_grace_timeout() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let registry = InstallerJobTaskRegistry::default();
        let (stop, _receiver) = super::StopHandle::new();
        let dropped = Arc::new(AtomicBool::new(false));
        let task_dropped = Arc::clone(&dropped);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();

        assert!(registry.spawn(&stop, async move {
            let _drop_flag = DropFlag(task_dropped);
            started_tx.send(()).expect("notify installer task started");
            std::future::pending::<()>().await;
        }));
        started_rx.await.expect("installer task started");

        assert!(
            !registry
                .drain_with_timeout(Duration::from_millis(5), Duration::from_secs(1))
                .await
        );
        assert!(!registry.drain().await, "forced drain remains a failure");

        assert!(
            dropped.load(Ordering::SeqCst),
            "aborting the timed-out JoinSet must drop the in-flight task"
        );
        assert!(
            !registry.spawn(&stop, async {}),
            "drained registry stays closed"
        );
    }
}

#[cfg(all(test, feature = "mod-seo"))]
mod seo_worker_runtime_extension_tests {
    use super::seo_worker_runtime_extensions;
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use rustok_core::ModuleRuntimeExtensions;
    use sea_orm::DatabaseConnection;
    use std::sync::Arc;

    #[test]
    fn seo_worker_startup_rejects_missing_module_runtime_extensions() {
        let runtime = ServerRuntimeContext::new(DatabaseConnection::default(), Default::default());

        assert!(seo_worker_runtime_extensions(&runtime).is_err());
    }

    #[tokio::test]
    async fn seo_worker_missing_target_registry_fails_before_any_worker_spawn() {
        let mut settings = crate::common::settings::RustokSettings::default();
        settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Worker;
        settings.runtime.background_workers.seo_bulk_enabled = true;
        let ctx = ServerRuntimeContext::new(DatabaseConnection::default(), settings);
        ctx.shared_insert(Arc::new(ModuleRuntimeExtensions::default()));
        ctx.shared_insert(rustok_storage::StorageRuntime::in_memory());

        let error = super::connect_runtime_workers_with_runtime(ctx.clone())
            .await
            .expect_err("an empty extension registry is not valid SEO composition");
        assert!(
            error
                .to_string()
                .contains("SEO worker target registry initialization failed")
        );
        assert!(!ctx.shared_contains::<super::SeoBulkWorkerHandle>());
        assert!(!ctx.shared_contains::<super::AuthRetentionWorkerHandle>());
        assert!(!ctx.shared_contains::<super::OutboxRelayWorkerHandle>());
        assert!(!ctx.shared_contains::<crate::services::module_artifact_maintenance::ModuleArtifactMaintenanceHandle>());
    }

    #[test]
    fn seo_worker_startup_uses_the_registered_module_runtime_extensions() {
        let runtime = ServerRuntimeContext::new(DatabaseConnection::default(), Default::default());
        let expected = Arc::new(ModuleRuntimeExtensions::default());
        runtime.shared_insert(Arc::clone(&expected));

        let actual =
            seo_worker_runtime_extensions(&runtime).expect("registered module runtime extensions");

        assert!(Arc::ptr_eq(&actual, &expected));
    }
}

#[cfg(test)]
mod remote_executor_reaper_shutdown_tests {
    use super::*;

    #[tokio::test]
    async fn stop_cancels_an_in_flight_reaper_pass() {
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let pass = async move {
                started_tx.send(()).expect("notify reaper pass started");
                std::future::pending::<usize>().await
            };
            run_remote_executor_reaper_pass(&mut stop_rx, pass).await
        });

        started_rx.await.expect("reaper pass started");
        stop_tx.send(true).expect("send stop signal");
        assert!(task.await.expect("join reaper task").is_none());
    }

    #[tokio::test]
    async fn completed_reaper_pass_returns_its_result() {
        let (_stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        assert_eq!(
            run_remote_executor_reaper_pass(&mut stop_rx, async { 7_usize }).await,
            Some(7)
        );
    }
}
