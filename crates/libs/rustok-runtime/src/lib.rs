//! # RusToK Runtime
//!
//! Host runtime foundation helpers for RusToK server, CLI, and module adapters.
//!
//! Provides the neutral import surface for host runtime composition, typed shared-handle
//! lookup, instance layout verification, role materialization, and module payload caching
//! without coupling to framework-specific runtime contexts.
//!
//! ## Entry points
//!
//! - [`RuntimeComposition`]: Host-neutral database, settings, and typed-handle composition.
//! - [`InstanceLayout`], [`InstancePlacement`]: Portable filesystem layout contract and path isolation.
//! - [`materialize_role`]: Digest-addressed node-local static-role filesystem materialization.
//! - [`materialize_module_payload`], [`record_prepared_module`]: Content-addressed module payload cache.

use sea_orm::DatabaseConnection;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::RwLock;

mod deployment;
mod layout;
mod managed_startup;
mod module_cache;
#[cfg(any(unix, windows))]
pub mod native_process;
mod update_control;
mod worker_stop;
pub use update_control::{
    MANAGED_UPDATE_WORKER_FRAME_MAX, ManagedUpdateServingAdmission, ManagedUpdateTrafficAdmission,
    ManagedUpdateWorkerAdmission, NativeUpdateLaunchHandoff, NativeUpdateWorkerHandoff,
};
#[cfg(windows)]
mod windows_listener;
#[cfg(windows)]
pub use windows_listener::bind_exclusive_listener;

pub use managed_startup::{ManagedCoreStartupFailure, ManagedCoreStartupStage};
pub use worker_stop::{may_admit_next_worker_operation, wait_for_worker_retry_or_stop};

#[cfg(test)]
mod contract_tests;

#[cfg(any(target_os = "linux", windows))]
pub use deployment::NativeStartupProbe;
pub use deployment::NativeStartupProbeError;
pub use deployment::{
    MAX_DEPLOYMENT_ARTIFACT_BYTES, NATIVE_STARTUP_PROBE_COMMAND, NativeArtifactStage,
    NativeRoleProbeSnapshot, NativeStartupProbeResponse, RoleMaterializationError,
    RoleMaterializationReceipt, RoleMaterializationRequest, VerifiedNativeArtifactStage,
    materialize_role, snapshot_native_role_for_probe, snapshot_staged_native_role_for_probe,
    verified_native_cache_entry, verify_materialized_role, verify_native_artifact_digest,
    verify_open_native_artifact,
};

pub use layout::{
    INSTANCE_LAYOUT_REVISION, InstanceLayout, InstanceLayoutError, InstanceLayoutMarker,
    InstanceLayoutPreparation, InstancePlacement, bind_instance_placement, inspect_instance_layout,
    prepare_instance_layout,
};
pub use module_cache::{
    ModulePayloadCacheError, ModulePayloadMaterializationReceipt, PreparedModuleCacheReceipt,
    materialize_module_payload, record_prepared_module,
};
pub use rustok_api::{
    HostRuntimeContext, ModuleWorkError, ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome,
    ModuleWorkSource,
};

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RuntimeHandleError {
    #[error("host runtime context is missing")]
    MissingHostContext,
    #[error("required host runtime handle is missing: {handle}")]
    MissingSharedHandle { handle: &'static str },
    #[error("invalid instance-relative path `{path}`")]
    InvalidInstanceRelativePath { path: String },
}

pub type RuntimeHandleResult<T> = Result<T, RuntimeHandleError>;

#[derive(Debug, Error)]
pub enum RuntimeCompositionError {
    #[error("failed to connect CLI runtime database: {0}")]
    Database(#[from] sea_orm::DbErr),
    #[error("invalid RUSTOK_SETTINGS_JSON: {0}")]
    InvalidSettings(#[from] serde_json::Error),
    #[error("invalid RUSTOK_INSTANCE_ROOT: {0}")]
    InvalidInstanceRoot(String),
}

#[derive(Clone, Debug)]
pub struct RuntimeComposition {
    host: Option<HostRuntimeContext>,
    settings: serde_json::Value,
    instance_root: PathBuf,
}

impl RuntimeComposition {
    pub async fn from_environment() -> Result<Self, RuntimeCompositionError> {
        let settings = match std::env::var("RUSTOK_SETTINGS_JSON") {
            Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)?,
            _ => serde_json::Value::Object(serde_json::Map::new()),
        };

        let database_url = std::env::var("RUSTOK_DATABASE_URL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                std::env::var("DATABASE_URL")
                    .ok()
                    .filter(|value| !value.trim().is_empty())
            });

        let instance_root = resolve_instance_root_from_environment()?;
        let host = match database_url {
            Some(database_url) => Some(HostRuntimeContext::new(
                sea_orm::Database::connect(database_url).await?,
            )),
            None => None,
        };
        Ok(Self {
            host,
            settings,
            instance_root,
        })
    }

    pub fn without_database(settings: serde_json::Value) -> Self {
        Self {
            host: None,
            settings,
            instance_root: default_instance_root(),
        }
    }

    pub fn from_host(host: HostRuntimeContext, settings: serde_json::Value) -> Self {
        Self {
            host: Some(host),
            settings,
            instance_root: default_instance_root(),
        }
    }

    pub fn from_database(db: DatabaseConnection, settings: serde_json::Value) -> Self {
        Self::from_host(HostRuntimeContext::new(db), settings)
    }

    /// Enrich an existing host without losing settings or instance placement.
    /// Metadata-only runtimes remain database-free.
    pub fn map_host(mut self, map: impl FnOnce(HostRuntimeContext) -> HostRuntimeContext) -> Self {
        self.host = self.host.map(map);
        self
    }

    pub fn host(&self) -> Option<&HostRuntimeContext> {
        self.host.as_ref()
    }

    pub fn require_host(&self) -> RuntimeHandleResult<&HostRuntimeContext> {
        self.host
            .as_ref()
            .ok_or(RuntimeHandleError::MissingHostContext)
    }

    pub fn settings(&self) -> &serde_json::Value {
        &self.settings
    }

    pub fn instance_root(&self) -> &Path {
        &self.instance_root
    }

    /// Resolves the canonical physical-tree vocabulary for this runtime.
    ///
    /// Runtime composition does not claim or mutate the root. Installer or an
    /// operations supervisor performs ownership preparation separately.
    pub fn instance_layout(&self) -> Result<InstanceLayout, RuntimeCompositionError> {
        inspect_instance_layout(
            self.instance_root.display().to_string(),
            &self.instance_root,
        )
        .map_err(|error| RuntimeCompositionError::InvalidInstanceRoot(error.to_string()))
    }

    pub fn instance_path(&self, relative: impl AsRef<Path>) -> RuntimeHandleResult<PathBuf> {
        let relative = relative.as_ref();
        self.instance_layout()
            .map_err(|_| RuntimeHandleError::InvalidInstanceRelativePath {
                path: relative.display().to_string(),
            })?
            .resolve_relative(relative)
            .map_err(|_| RuntimeHandleError::InvalidInstanceRelativePath {
                path: relative.display().to_string(),
            })
    }
}

pub fn resolve_instance_root_from_environment() -> Result<PathBuf, RuntimeCompositionError> {
    let configured = std::env::var("RUSTOK_INSTANCE_ROOT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| ".".to_string());
    let invocation_dir = std::env::current_dir()
        .map_err(|error| RuntimeCompositionError::InvalidInstanceRoot(error.to_string()))?;
    InstanceLayout::resolve(InstancePlacement::new(configured), invocation_dir)
        .map(|layout| layout.root().to_path_buf())
        .map_err(|error| RuntimeCompositionError::InvalidInstanceRoot(error.to_string()))
}

/// Worker permit on the private stdin pipe of a signed first-install Core.
pub const MANAGED_CORE_UPDATE_COMMAND: &str = "native-managed-update";
pub const MANAGED_CORE_RECOVERY_COMMAND: &str = "native-managed-recovery";
pub const MANAGED_CORE_UPDATE_LAUNCH_FILE_ENV: &str = "RUSTOK_CORE_UPDATE_LAUNCH_FILE";
pub const MANAGED_CORE_UPDATE_SIGNER_ENV: &str = "RUSTOK_CORE_UPDATE_SUPERVISOR_PUBLIC_KEY";
pub const MANAGED_CORE_UPDATE_ROLLOUT_ENV: &str = "RUSTOK_CORE_UPDATE_ROLLOUT_ID";
pub const MANAGED_CORE_UPDATE_DISPATCH_ENV: &str = "RUSTOK_CORE_UPDATE_DISPATCH_KEY";
pub const MANAGED_CORE_UPDATE_OPS_ENV: &str = "RUSTOK_CORE_UPDATE_OPERATIONS_RELEASE_ID";
pub const MANAGED_CORE_UPDATE_EVIDENCE_ENV: &str = "RUSTOK_CORE_UPDATE_EVIDENCE_DIGEST";
pub const MANAGED_CORE_ADMIT_WORKERS: u8 = b'W';
/// Business HTTP permit on the same pipe, accepted after the worker permit.
pub const MANAGED_CORE_ADMIT_TRAFFIC: u8 = b'T';

/// Resolves the canonical layout and reuses the durable marker identity when
/// the selected instance root has already been prepared.
pub fn resolve_instance_layout_from_environment() -> Result<InstanceLayout, RuntimeCompositionError>
{
    let root = resolve_instance_root_from_environment()?;
    inspect_instance_layout(root.display().to_string(), &root)
        .map_err(|error| RuntimeCompositionError::InvalidInstanceRoot(error.to_string()))
}

fn default_instance_root() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn db_clone(runtime: &HostRuntimeContext) -> DatabaseConnection {
    runtime.db_clone()
}

pub fn require_shared<T>(
    runtime: &HostRuntimeContext,
    handle: &'static str,
) -> RuntimeHandleResult<T>
where
    T: 'static + Send + Sync + Clone,
{
    runtime
        .shared_get::<T>()
        .ok_or(RuntimeHandleError::MissingSharedHandle { handle })
}

#[derive(Clone)]
struct RegisteredModuleWork {
    source: Arc<dyn ModuleWorkSource>,
    handler: Arc<dyn ModuleWorkHandler>,
}

impl std::fmt::Debug for RegisteredModuleWork {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisteredModuleWork")
            .field("worker_slug", &self.handler.worker_slug())
            .finish()
    }
}

/// A module-owned bounded poll of a durable schedule/recovery service.
///
/// The runtime owns the cadence, stop signal and supervision. The owner
/// retains its durable claims and must drain admitted operations on stop.
/// Polls must not overlap on one host; independent hosts still need durable
/// fencing. Do not create a timer loop inside a poller.
#[async_trait::async_trait]
pub trait ModuleWorkPoller: Send + Sync {
    fn worker_slug(&self) -> &'static str;

    async fn poll(&self, stop: &tokio::sync::watch::Receiver<bool>) -> Result<(), ModuleWorkError>;

    async fn drain(&self);
}

/// Generic runtime scheduler for tenant-scoped durable module work.
///
/// Every worker slug owns its source/handler pair. This permits independent
/// modules to publish separate durable queues without a host-side switch or a
/// shared source that understands another module's tables.
#[derive(Clone, Default)]
pub struct ModuleWorkScheduler {
    workers: Arc<RwLock<BTreeMap<String, RegisteredModuleWork>>>,
    pollers: Arc<RwLock<BTreeMap<String, Arc<dyn ModuleWorkPoller>>>>,
    disabled_workers: Arc<BTreeSet<String>>,
}

impl std::fmt::Debug for ModuleWorkScheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let workers = self.workers.try_read();
        let slugs: Vec<String> = match &workers {
            Ok(guard) => guard.keys().cloned().collect(),
            Err(_) => vec!["<locked>".to_string()],
        };
        f.debug_struct("ModuleWorkScheduler")
            .field("workers", &slugs)
            .finish()
    }
}

#[async_trait::async_trait]
pub trait ModuleWorkRegistration: Send + Sync {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError>;
}

#[derive(Clone, Default)]
pub struct ModuleWorkRegistrations {
    entries: Arc<Vec<Arc<dyn ModuleWorkRegistration>>>,
}

impl std::fmt::Debug for ModuleWorkRegistrations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModuleWorkRegistrations")
            .field("count", &self.entries.len())
            .finish()
    }
}

impl ModuleWorkRegistrations {
    pub fn register(&mut self, entry: Arc<dyn ModuleWorkRegistration>) {
        Arc::make_mut(&mut self.entries).push(entry);
    }

    pub async fn register_all(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        for entry in self.entries.iter() {
            entry.register(host, scheduler).await?;
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl ModuleWorkScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Deployment-specific opt-outs are keyed by generic worker slug.
    /// Set them before registration; disabled owner initialization may be skipped.
    pub fn with_disabled_workers(mut self, workers: impl IntoIterator<Item = String>) -> Self {
        self.disabled_workers = Arc::new(workers.into_iter().collect());
        self
    }

    pub fn worker_enabled(&self, slug: &str) -> bool {
        !self.disabled_workers.contains(slug)
    }

    pub async fn is_empty(&self) -> bool {
        let workers = self.workers.read().await;
        workers.is_empty() && self.pollers.read().await.is_empty()
    }

    /// Registers one module-owned durable source with its matching handler.
    /// An empty slug or a duplicate worker slug is rejected before either side becomes visible.
    pub async fn register(
        &self,
        source: Arc<dyn ModuleWorkSource>,
        handler: Arc<dyn ModuleWorkHandler>,
    ) -> Result<(), ModuleWorkError> {
        let slug = handler.worker_slug().to_string();
        if slug.trim().is_empty() {
            return Err(ModuleWorkError::Handler(
                "worker slug cannot be empty or whitespace".to_string(),
            ));
        }
        if !self.worker_enabled(&slug) {
            return Ok(());
        }
        let mut workers = self.workers.write().await;
        if workers.contains_key(&slug) || self.pollers.read().await.contains_key(&slug) {
            return Err(ModuleWorkError::DuplicateHandler(slug));
        }
        workers.insert(slug, RegisteredModuleWork { source, handler });
        Ok(())
    }

    /// Register a bounded owner poll using the same worker slug namespace as
    /// source/handler jobs. Compose all registrations before running.
    pub async fn register_poller(
        &self,
        poller: Arc<dyn ModuleWorkPoller>,
    ) -> Result<(), ModuleWorkError> {
        let slug = poller.worker_slug().to_owned();
        if slug.trim().is_empty() {
            return Err(ModuleWorkError::Handler(
                "worker slug cannot be empty or whitespace".to_string(),
            ));
        }
        if !self.worker_enabled(&slug) {
            return Ok(());
        }
        // Hold both registry locks in the same order as register().
        let workers = self.workers.read().await;
        let mut pollers = self.pollers.write().await;
        if workers.contains_key(&slug) || pollers.contains_key(&slug) {
            return Err(ModuleWorkError::DuplicateHandler(slug));
        }
        pollers.insert(slug, poller);
        Ok(())
    }

    pub async fn run_once(&self) -> Result<usize, ModuleWorkError> {
        let (_keepalive, stop) = tokio::sync::watch::channel(false);
        let mut result = self.run_sources_once(&stop).await;
        let pollers = self.pollers.read().await.clone();
        for (slug, poller) in pollers {
            if let Err(error) = poller.poll(&stop).await {
                tracing::error!(worker = %slug, %error, "module schedule poll failed");
                if result.is_ok() {
                    result = Err(error);
                }
            }
        }
        result
    }

    async fn run_sources_once(
        &self,
        stop: &tokio::sync::watch::Receiver<bool>,
    ) -> Result<usize, ModuleWorkError> {
        let workers = self.workers.read().await.clone();
        let mut executed = 0;
        let mut first_error = None;
        for (slug, worker) in workers {
            if *stop.borrow() {
                break;
            }
            let item = match worker.source.claim(&slug).await {
                Ok(Some(item)) => item,
                Ok(None) => continue,
                Err(error) => {
                    tracing::error!(worker = %slug, %error, "module work claim failed");
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                    continue;
                }
            };
            let outcome = match worker.handler.execute(item.clone()).await {
                Ok(outcome) => outcome,
                Err(error) => ModuleWorkOutcome::Retryable {
                    message: error.to_string(),
                },
            };
            if let Err(error) = worker.source.complete(&item, outcome).await {
                tracing::error!(worker = %slug, %error, "module work completion failed");
                if first_error.is_none() {
                    first_error = Some(error);
                }
                continue;
            }
            executed += 1;
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(executed),
        }
    }

    /// Runs registered module work until the deployment-owned stop signal is
    /// raised. A stop prevents future claims; work already claimed by an
    /// adapter is allowed to finish its canonical completion path.
    pub async fn run_until_stopped(
        &self,
        mut stop: tokio::sync::watch::Receiver<bool>,
        poll_interval: Duration,
    ) {
        if *stop.borrow() {
            return;
        }
        let poll_interval = poll_interval.max(Duration::from_millis(1));
        let mut interval = tokio::time::interval(poll_interval);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        // One runtime cadence, independent supervised lanes. An owner whose
        // poll/claim is slow cannot postpone another owner's schedule.
        let pollers = self.pollers.read().await.clone();
        let (lane_stop, lane_stop_rx) = tokio::sync::watch::channel(false);
        let mut busy = BTreeSet::<Option<String>>::new();
        let mut work = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                biased;
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        break;
                    }
                }
                completed = work.join_next(), if !work.is_empty() => {
                    match completed {
                        Some(Ok(lane)) => { busy.remove(&lane); }
                        Some(Err(error)) => {
                            tracing::error!(%error, "module work lane terminated unexpectedly");
                            // Fail readiness rather than silently losing a
                            // worker. Drain other accepted work before exit.
                            break;
                        }
                        None => {}
                    }
                }
                _ = interval.tick() => {
                    if *stop.borrow() {
                        break;
                    }
                    if busy.insert(None) {
                        let scheduler = self.clone();
                        let stop = lane_stop_rx.clone();
                        work.spawn(async move {
                            if let Err(error) = scheduler.run_sources_once(&stop).await {
                                tracing::error!(%error, "module work scheduler iteration failed");
                            }
                            None
                        });
                    }
                    for (slug, poller) in &pollers {
                        if *stop.borrow() {
                            break;
                        }
                        let lane = Some(slug.clone());
                        if busy.insert(lane.clone()) {
                            let poller = poller.clone();
                            let stop = lane_stop_rx.clone();
                            work.spawn(async move {
                                if !*stop.borrow()
                                    && let Err(error) = poller.poll(&stop).await
                                {
                                    tracing::error!(worker = ?lane, %error, "module schedule poll failed");
                                }
                                lane
                            });
                        }
                    }
                }
            }
        }

        lane_stop.send_replace(true);
        // No new ticks. Complete every in-flight claim/poll, then let owners
        // drain effects that their last accepted poll may have started.
        while let Some(result) = work.join_next().await {
            if let Err(error) = result {
                tracing::error!(%error, "module work lane failed during shutdown");
            }
        }
        let mut drains = tokio::task::JoinSet::new();
        for (_, poller) in pollers {
            drains.spawn(async move { poller.drain().await });
        }
        while let Some(result) = drains.join_next().await {
            if let Err(error) = result {
                tracing::error!(%error, "module work owner drain failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use rustok_api::{ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome, ModuleWorkSource};
    use uuid::Uuid;

    use super::{ModuleWorkScheduler, RuntimeComposition, RuntimeHandleError};

    #[derive(Default)]
    struct TestSource {
        item: Mutex<Option<ModuleWorkItem>>,
        completed: Mutex<Vec<ModuleWorkOutcome>>,
    }

    #[async_trait]
    impl ModuleWorkSource for TestSource {
        async fn claim(
            &self,
            _worker_slug: &str,
        ) -> Result<Option<ModuleWorkItem>, rustok_api::ModuleWorkError> {
            Ok(self.item.lock().expect("test item mutex").take())
        }

        async fn complete(
            &self,
            _item: &ModuleWorkItem,
            outcome: ModuleWorkOutcome,
        ) -> Result<(), rustok_api::ModuleWorkError> {
            self.completed
                .lock()
                .expect("test outcome mutex")
                .push(outcome);
            Ok(())
        }
    }

    struct TestHandler(&'static str);

    #[async_trait]
    impl ModuleWorkHandler for TestHandler {
        fn worker_slug(&self) -> &'static str {
            self.0
        }

        async fn execute(
            &self,
            _item: ModuleWorkItem,
        ) -> Result<ModuleWorkOutcome, rustok_api::ModuleWorkError> {
            Ok(ModuleWorkOutcome::Completed)
        }
    }

    #[test]
    fn composition_keeps_host_neutral_settings_without_database() {
        let composition = RuntimeComposition::without_database(serde_json::json!({
            "environment": "test"
        }));

        assert_eq!(composition.settings()["environment"], "test");
        assert!(composition.host().is_none());
        assert!(matches!(
            composition.require_host(),
            Err(RuntimeHandleError::MissingHostContext)
        ));
        assert!(composition.instance_path("storage").unwrap().is_absolute());
        assert!(matches!(
            composition.instance_path("../another-instance"),
            Err(RuntimeHandleError::InvalidInstanceRelativePath { .. })
        ));
    }

    #[tokio::test]
    async fn scheduler_keeps_sources_isolated_by_worker_slug() {
        let first = Arc::new(TestSource {
            item: Mutex::new(Some(ModuleWorkItem {
                id: Uuid::new_v4(),
                tenant_id: Uuid::new_v4(),
                worker_slug: "first".to_string(),
                lease_token: "first-lease".to_string(),
                payload: serde_json::json!({}),
            })),
            ..Default::default()
        });
        let second = Arc::new(TestSource {
            item: Mutex::new(Some(ModuleWorkItem {
                id: Uuid::new_v4(),
                tenant_id: Uuid::new_v4(),
                worker_slug: "second".to_string(),
                lease_token: "second-lease".to_string(),
                payload: serde_json::json!({}),
            })),
            ..Default::default()
        });
        let scheduler = ModuleWorkScheduler::new();
        scheduler
            .register(first.clone(), Arc::new(TestHandler("first")))
            .await
            .expect("first worker registers");
        scheduler
            .register(second.clone(), Arc::new(TestHandler("second")))
            .await
            .expect("second worker registers");

        assert_eq!(scheduler.run_once().await.expect("scheduler runs"), 2);
        assert_eq!(first.completed.lock().expect("first outcomes").len(), 1);
        assert_eq!(second.completed.lock().expect("second outcomes").len(), 1);
    }

    #[tokio::test]
    async fn scheduler_runs_later_workers_after_a_source_error_and_reports_it() {
        struct BrokenSource;
        #[async_trait]
        impl ModuleWorkSource for BrokenSource {
            async fn claim(
                &self,
                _: &str,
            ) -> Result<Option<ModuleWorkItem>, rustok_api::ModuleWorkError> {
                Err(rustok_api::ModuleWorkError::Source("needs repair".into()))
            }
            async fn complete(
                &self,
                _: &ModuleWorkItem,
                _: ModuleWorkOutcome,
            ) -> Result<(), rustok_api::ModuleWorkError> {
                panic!("broken source cannot claim work")
            }
        }
        let healthy = Arc::new(TestSource {
            item: Mutex::new(Some(ModuleWorkItem {
                id: Uuid::new_v4(),
                tenant_id: Uuid::new_v4(),
                worker_slug: "second".into(),
                lease_token: "lease".into(),
                payload: serde_json::json!({}),
            })),
            ..Default::default()
        });
        let scheduler = ModuleWorkScheduler::new();
        scheduler
            .register(Arc::new(BrokenSource), Arc::new(TestHandler("first")))
            .await
            .unwrap();
        scheduler
            .register(healthy.clone(), Arc::new(TestHandler("second")))
            .await
            .unwrap();
        assert!(matches!(scheduler.run_once().await,
            Err(rustok_api::ModuleWorkError::Source(message)) if message == "needs repair"));
        assert_eq!(healthy.completed.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn scheduler_continues_after_completion_failure() {
        struct FailingCompletion(Mutex<Option<ModuleWorkItem>>);
        #[async_trait]
        impl ModuleWorkSource for FailingCompletion {
            async fn claim(
                &self,
                _: &str,
            ) -> Result<Option<ModuleWorkItem>, rustok_api::ModuleWorkError> {
                Ok(self.0.lock().unwrap().take())
            }
            async fn complete(
                &self,
                _: &ModuleWorkItem,
                _: ModuleWorkOutcome,
            ) -> Result<(), rustok_api::ModuleWorkError> {
                Err(rustok_api::ModuleWorkError::Source(
                    "completion failed".into(),
                ))
            }
        }
        let item = |slug: &str| ModuleWorkItem {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            worker_slug: slug.into(),
            lease_token: "lease".into(),
            payload: serde_json::json!({}),
        };
        let healthy = Arc::new(TestSource {
            item: Mutex::new(Some(item("second"))),
            ..Default::default()
        });
        let scheduler = ModuleWorkScheduler::new();
        scheduler
            .register(
                Arc::new(FailingCompletion(Mutex::new(Some(item("first"))))),
                Arc::new(TestHandler("first")),
            )
            .await
            .unwrap();
        scheduler
            .register(healthy.clone(), Arc::new(TestHandler("second")))
            .await
            .unwrap();
        assert!(matches!(scheduler.run_once().await,
            Err(rustok_api::ModuleWorkError::Source(message)) if message == "completion failed"));
        assert_eq!(healthy.completed.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn scheduler_stops_before_claiming_new_work() {
        let scheduler = ModuleWorkScheduler::new();
        let source = Arc::new(TestSource {
            item: Mutex::new(Some(ModuleWorkItem {
                id: Uuid::new_v4(),
                tenant_id: Uuid::new_v4(),
                worker_slug: "stopped".to_string(),
                lease_token: "stopped-lease".to_string(),
                payload: serde_json::json!({}),
            })),
            ..Default::default()
        });
        scheduler
            .register(source.clone(), Arc::new(TestHandler("stopped")))
            .await
            .expect("worker registers");
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        stop_tx.send(true).expect("scheduler receiver must exist");
        scheduler
            .run_until_stopped(stop_rx, std::time::Duration::from_millis(1))
            .await;
        assert!(source.item.lock().expect("queued item mutex").is_some());
    }

    struct TestPoller {
        slug: &'static str,
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
        drained: tokio::sync::Notify,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl TestPoller {
        fn new(slug: &'static str) -> Self {
            Self {
                slug,
                entered: Default::default(),
                release: Default::default(),
                drained: Default::default(),
                calls: Default::default(),
            }
        }
    }

    #[async_trait]
    impl super::ModuleWorkPoller for TestPoller {
        fn worker_slug(&self) -> &'static str {
            self.slug
        }

        async fn poll(
            &self,
            _stop: &tokio::sync::watch::Receiver<bool>,
        ) -> Result<(), rustok_api::ModuleWorkError> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.entered.notify_one();
            self.release.notified().await;
            Ok(())
        }

        async fn drain(&self) {
            self.drained.notify_one();
        }
    }

    #[tokio::test]
    async fn periodic_workers_share_runtime_cadence_without_blocking_or_overlapping() {
        use std::sync::atomic::Ordering;
        use std::time::Duration;
        let scheduler = ModuleWorkScheduler::new();
        let first = Arc::new(TestPoller::new("first"));
        let second = Arc::new(TestPoller::new("second"));
        scheduler.register_poller(first.clone()).await.unwrap();
        scheduler.register_poller(second.clone()).await.unwrap();
        assert!(matches!(
            scheduler
                .register(
                    Arc::new(TestSource::default()),
                    Arc::new(TestHandler("first"))
                )
                .await,
            Err(rustok_api::ModuleWorkError::DuplicateHandler(_))
        ));
        let (stop, rx) = tokio::sync::watch::channel(false);
        let handle = tokio::spawn(async move {
            scheduler
                .run_until_stopped(rx, Duration::from_millis(1))
                .await;
        });
        tokio::time::timeout(Duration::from_secs(1), async {
            first.entered.notified().await;
            second.entered.notified().await;
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(first.calls.load(Ordering::SeqCst), 1);
        assert_eq!(second.calls.load(Ordering::SeqCst), 1);
        stop.send(true).unwrap();
        tokio::task::yield_now().await;
        assert!(!handle.is_finished());
        first.release.notify_one();
        second.release.notify_one();
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .unwrap()
            .unwrap();
        first.drained.notified().await;
        second.drained.notified().await;
        assert_eq!(first.calls.load(Ordering::SeqCst), 1);
        assert_eq!(second.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn scheduler_rejects_duplicate_registration() {
        let scheduler = ModuleWorkScheduler::new();
        let source = Arc::new(TestSource::default());
        scheduler
            .register(source.clone(), Arc::new(TestHandler("unique-slug")))
            .await
            .expect("first registration succeeds");

        let err = scheduler
            .register(source, Arc::new(TestHandler("unique-slug")))
            .await
            .expect_err("duplicate registration must fail");
        assert!(
            matches!(err, rustok_api::ModuleWorkError::DuplicateHandler(slug) if slug == "unique-slug")
        );
    }

    #[tokio::test]
    async fn module_work_registrations_lifecycle_and_debug() {
        use super::ModuleWorkRegistration;

        struct TestReg;
        #[async_trait]
        impl ModuleWorkRegistration for TestReg {
            async fn register(
                &self,
                _host: &super::HostRuntimeContext,
                scheduler: &ModuleWorkScheduler,
            ) -> Result<(), rustok_api::ModuleWorkError> {
                scheduler
                    .register(
                        Arc::new(TestSource::default()),
                        Arc::new(TestHandler("from-reg")),
                    )
                    .await
            }
        }

        let mut regs = super::ModuleWorkRegistrations::default();
        assert!(regs.is_empty());
        assert_eq!(format!("{regs:?}"), "ModuleWorkRegistrations { count: 0 }");

        regs.register(Arc::new(TestReg));
        assert!(!regs.is_empty());
        assert_eq!(format!("{regs:?}"), "ModuleWorkRegistrations { count: 1 }");

        let scheduler = ModuleWorkScheduler::new();
        let scheduler_debug = format!("{scheduler:?}");
        assert!(scheduler_debug.contains("ModuleWorkScheduler"));
        assert!(scheduler_debug.contains("workers: []"));
    }

    #[test]
    fn runtime_composition_debug_format() {
        let composition = RuntimeComposition::without_database(serde_json::json!({"k": "v"}));
        let debug = format!("{composition:?}");
        assert!(debug.contains("RuntimeComposition"));
        assert!(debug.contains("settings"));
        assert!(debug.contains("instance_root"));
    }

    #[tokio::test]
    async fn scheduler_rejects_empty_worker_slug() {
        let scheduler = ModuleWorkScheduler::new();
        let source = Arc::new(TestSource::default());
        let err = scheduler
            .register(source.clone(), Arc::new(TestHandler("   ")))
            .await
            .expect_err("whitespace slug must be rejected");
        assert!(matches!(err, rustok_api::ModuleWorkError::Handler(_)));
    }

    #[tokio::test]
    async fn scheduler_handles_zero_poll_interval_without_panic() {
        let scheduler = ModuleWorkScheduler::new();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        stop_tx.send(true).expect("stop receiver");
        // Must not panic on Duration::ZERO
        scheduler
            .run_until_stopped(stop_rx, std::time::Duration::ZERO)
            .await;
    }
}
