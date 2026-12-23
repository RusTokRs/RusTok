use std::{
    any::{Any, TypeId},
    collections::{HashMap, hash_map::Entry},
    marker::PhantomData,
    sync::{Arc, RwLock, Weak},
};

use axum::extract::FromRef;
use rustok_core::ModuleRuntimeExtensions;
use sea_orm::DatabaseConnection;

use crate::auth::AuthConfig;
use crate::common::settings::RustokSettings;

#[derive(Clone, Default)]
struct ServerSharedValues {
    values: Arc<RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>>,
}

impl ServerSharedValues {
    fn read_lock(
        &self,
    ) -> std::sync::RwLockReadGuard<'_, HashMap<TypeId, Arc<dyn Any + Send + Sync>>> {
        self.values
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write_lock(
        &self,
    ) -> std::sync::RwLockWriteGuard<'_, HashMap<TypeId, Arc<dyn Any + Send + Sync>>> {
        self.values
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn get<T>(&self) -> Option<T>
    where
        T: 'static + Send + Sync + Clone,
    {
        self.read_lock()
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
            .cloned()
    }

    fn insert<T>(&self, value: T)
    where
        T: 'static + Send + Sync,
    {
        // Publish the replacement atomically, but destroy the displaced
        // service only after the registry write guard has been released.
        // Its destructor may consult the runtime or acquire another lock.
        self.insert_erased(Arc::new(value));
    }

    fn insert_erased(&self, value: Arc<dyn Any + Send + Sync>) {
        // Use the concrete value's TypeId, never a caller-supplied key.
        let type_id = value.as_ref().type_id();
        let previous = self.write_lock().insert(type_id, value);
        drop(previous);
    }

    fn insert_if_absent<T>(&self, value: T) -> bool
    where
        T: 'static + Send + Sync,
    {
        let mut values = self.write_lock();
        match values.entry(TypeId::of::<T>()) {
            Entry::Vacant(entry) => {
                entry.insert(Arc::new(value));
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    fn get_or_insert_with<T>(&self, make: impl FnOnce() -> T) -> T
    where
        T: 'static + Send + Sync + Clone,
    {
        let mut values = self.write_lock();
        match values.entry(TypeId::of::<T>()) {
            Entry::Occupied(entry) => entry
                .get()
                .downcast_ref::<T>()
                // INVARIANT: Entry is keyed by TypeId::of::<T>(), so downcast to T cannot fail.
                .expect("typed shared runtime value must match its TypeId key")
                .clone(),
            Entry::Vacant(entry) => {
                let value = make();
                entry.insert(Arc::new(value.clone()));
                value
            }
        }
    }

    fn take<T>(&self) -> Option<T>
    where
        T: 'static + Send + Sync,
    {
        let mut lock = self.write_lock();
        let value = lock.remove(&TypeId::of::<T>())?;
        let typed = match Arc::downcast::<T>(value) {
            Ok(typed) => typed,
            Err(value) => {
                lock.insert(TypeId::of::<T>(), value);
                return None;
            }
        };
        match Arc::try_unwrap(typed) {
            Ok(inner) => Some(inner),
            Err(arc) => {
                // If another thread holds a strong reference, restore to map to prevent silent loss
                lock.insert(TypeId::of::<T>(), arc);
                None
            }
        }
    }

    fn remove<T>(&self) -> bool
    where
        T: 'static + Send + Sync,
    {
        // As with replacement, never execute a service destructor while
        // holding the registry lock.
        let removed = self.write_lock().remove(&TypeId::of::<T>());
        removed.is_some()
    }

    fn contains<T>(&self) -> bool
    where
        T: 'static + Send + Sync,
    {
        self.read_lock().contains_key(&TypeId::of::<T>())
    }
}

#[derive(Clone)]
pub struct ServerRuntimeContext {
    inner: Arc<ServerRuntimeContextInner>,
}

struct ServerRuntimeContextInner {
    db: DatabaseConnection,
    settings: Arc<RustokSettings>,
    shared_values: ServerSharedValues,
}

/// Auth adapters can be used standalone or published inside a runtime's
/// own extension registry. In the latter case the parent must not be
/// retained by its children. Resolve a strong reference for each operation.
#[derive(Clone)]
pub(crate) struct ServerRuntimeContextLink(RuntimeContextOwnership);

#[derive(Clone)]
enum RuntimeContextOwnership {
    Standalone(ServerRuntimeContext),
    Attached(Weak<ServerRuntimeContextInner>),
}

impl ServerRuntimeContextLink {
    pub(crate) fn standalone(ctx: ServerRuntimeContext) -> Self {
        Self(RuntimeContextOwnership::Standalone(ctx))
    }

    pub(crate) fn attached(ctx: &ServerRuntimeContext) -> Self {
        Self(RuntimeContextOwnership::Attached(Arc::downgrade(
            &ctx.inner,
        )))
    }

    pub(crate) fn resolve(&self) -> crate::error::Result<ServerRuntimeContext> {
        match &self.0 {
            RuntimeContextOwnership::Standalone(ctx) => Ok(ctx.clone()),
            RuntimeContextOwnership::Attached(inner) => inner
                .upgrade()
                .map(|inner| ServerRuntimeContext { inner })
                .ok_or_else(|| {
                    crate::error::Error::Message("Owning server runtime is unavailable".into())
                }),
        }
    }
}

/// The raw host document contains additional adapter configuration (such as
/// CORS origins) not represented by the effective RustokSettings type.
/// Bind it once per runtime rather than allowing router recomposition to
/// substitute a different document.
#[derive(Clone)]
struct RouterSettingsSnapshot(Arc<serde_json::Value>);

/// A composition decision is independent of task ownership. Once elected,
/// a durable worker remains required for this runtime generation even if
/// startup fails, its task exits, or shutdown takes its handle.
struct RequiredRuntimeWorker<T>(PhantomData<fn() -> T>);

/// A single-process worker startup claim. It is held across all fallible
/// preparation (including async database bootstrap), and released automatically
/// if the startup future is cancelled or returns an error. Once a handle is
/// published the reservation stays in the context for that runtime lifetime.
///
/// This is only an in-process owner fence; multi-replica work deduplication is
/// the durable worker owner's responsibility.
pub(crate) struct ServerRuntimeStartReservation<'a, T: 'static + Send + Sync> {
    ctx: &'a ServerRuntimeContext,
    claimed: bool,
    _type: PhantomData<T>,
}

impl<'a, T: 'static + Send + Sync> ServerRuntimeStartReservation<'a, T> {
    pub(crate) fn try_claim(ctx: &'a ServerRuntimeContext, marker: T) -> Option<Self> {
        // Build the cleanup guard only for a successful atomic claim.
        // Eager construction on failure would drop the losing temporary
        // guard and erroneously remove the winner's reservation.
        ctx.shared_insert_if_absent(marker).then(|| Self {
            ctx,
            claimed: true,
            _type: PhantomData,
        })
    }

    pub(crate) fn commit(mut self) {
        self.claimed = false;
    }
}

impl<T: 'static + Send + Sync> Drop for ServerRuntimeStartReservation<'_, T> {
    fn drop(&mut self) {
        if self.claimed {
            self.ctx.shared_remove::<T>();
        }
    }
}

/// A retained JoinHandle is not evidence of a live durable worker. Never
/// acknowledge a repeated bootstrap after the task exited: its owner may have
/// stopped at an unacknowledged delivery or left work awaiting recovery.
/// Keep the handle for shutdown accounting; process restart is required to
/// reconstruct this runtime's worker graph safely.
pub(crate) fn published_worker_running<T>(
    ctx: &ServerRuntimeContext,
    worker_name: &'static str,
    is_finished: impl FnOnce(&T) -> bool,
) -> crate::error::Result<bool>
where
    T: 'static + Send + Sync,
{
    // Repeated bootstraps must not report success for a still-live handle
    // after shutdown has already signaled it to drain. Every worker using
    // this guard observes the same process-local stop fence.
    if ctx
        .shared_get::<crate::services::stop_handle::StopHandle>()
        .is_some_and(|stop| stop.is_stopping())
    {
        return Err(crate::error::Error::Message(format!(
            "{worker_name} cannot claim startup success during server shutdown"
        )));
    }
    match ctx.shared_map::<T, _>(is_finished) {
        Some(true) => Err(crate::error::Error::Message(format!(
            "{worker_name} has terminated; restart the runtime before claiming startup success"
        ))),
        Some(false) => Ok(true),
        None => Ok(false),
    }
}

impl ServerRuntimeContext {
    pub fn new(db: DatabaseConnection, settings: RustokSettings) -> Self {
        Self {
            inner: Arc::new(ServerRuntimeContextInner {
                db,
                settings: Arc::new(settings),
                shared_values: ServerSharedValues::default(),
            }),
        }
    }

    pub fn db(&self) -> &DatabaseConnection {
        &self.inner.db
    }

    pub fn db_clone(&self) -> DatabaseConnection {
        self.inner.db.clone()
    }

    pub fn settings(&self) -> &RustokSettings {
        &self.inner.settings
    }

    pub(crate) fn settings_arc(&self) -> Arc<RustokSettings> {
        Arc::clone(&self.inner.settings)
    }

    pub(crate) fn same_runtime(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Keep the legacy explicit settings argument as a consistency assertion,
    /// never as a second configuration authority. The effective settings are
    /// already normalized by the owner; do not reparse environment variables.
    pub(crate) fn require_matching_settings(
        &self,
        supplied: &RustokSettings,
    ) -> crate::error::Result<()> {
        if std::ptr::eq(self.settings(), supplied) {
            return Ok(());
        }
        // Compare serialized settings in memory only. They may include
        // credentials: do not log values or serialization diagnostics.
        let encode = |settings: &RustokSettings| {
            serde_json::to_value(settings).map_err(|_| {
                crate::error::Error::Message("Unable to compare runtime bootstrap settings".into())
            })
        };
        if encode(self.settings())? != encode(supplied)? {
            return Err(crate::error::Error::BadRequest(
                "Router bootstrap settings do not match the runtime context".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn bind_router_settings_snapshot(
        &self,
        supplied: serde_json::Value,
    ) -> crate::error::Result<Arc<serde_json::Value>> {
        let snapshot =
            self.shared_get_or_insert_with(|| RouterSettingsSnapshot(Arc::new(supplied.clone())));
        if snapshot.0.as_ref() != &supplied {
            return Err(crate::error::Error::BadRequest(
                "Router settings snapshot does not match the runtime context".into(),
            ));
        }
        Ok(snapshot.0)
    }

    /// The module registry is the validated deployment selection, not a list of
    /// crates that happen to be linked into the binary.
    fn require_selected_owner(
        &self,
        module_slug: &str,
        operation: &str,
    ) -> crate::error::Result<rustok_core::ModuleRegistry> {
        use crate::error::Error;
        let registry = self
            .shared_get::<rustok_core::ModuleRegistry>()
            .ok_or_else(|| Error::Message("module registry is unavailable".into()))?;
        if !registry.contains(module_slug) {
            return Err(Error::BadRequest(format!(
                "{operation} requires the selected {module_slug} module"
            )));
        }
        Ok(registry)
    }

    /// Explicit external configuration is not permission to connect on behalf
    /// of an absent owner, even if its crate happens to be compiled.
    pub(crate) fn require_remote_provider_owner(
        &self,
        module_slug: &str,
        provider: &str,
        transport_compiled: bool,
        build_requirement: &str,
    ) -> crate::error::Result<rustok_core::ModuleRegistry> {
        if !transport_compiled {
            return Err(crate::error::Error::BadRequest(format!(
                "{provider} requires a build with {build_requirement}"
            )));
        }
        self.require_selected_owner(module_slug, provider)
    }

    /// Explicitly enabled owner workers must not create broker subscriptions,
    /// retention obligations, or process historical rows without that owner.
    #[cfg(any(
        test,
        feature = "mod-forum",
        feature = "mod-notifications",
        feature = "mod-product",
        feature = "mod-social_graph"
    ))]
    pub(crate) fn require_worker_owner(
        &self,
        module_slug: &str,
        worker: &str,
    ) -> crate::error::Result<rustok_core::ModuleRegistry> {
        self.require_selected_owner(module_slug, worker)
    }

    pub(crate) fn require_runtime_worker<T: 'static>(&self) {
        self.shared_insert_if_absent(RequiredRuntimeWorker::<T>(PhantomData));
    }

    pub(crate) fn runtime_worker_required<T: 'static>(&self) -> bool {
        self.shared_contains::<RequiredRuntimeWorker<T>>()
    }

    pub fn shared_get<T>(&self) -> Option<T>
    where
        T: 'static + Send + Sync + Clone,
    {
        self.inner.shared_values.get::<T>()
    }

    /// Atomically resolve a shared runtime singleton without a check-then-insert race.
    pub(crate) fn shared_get_or_insert_with<T>(&self, make: impl FnOnce() -> T) -> T
    where
        T: 'static + Send + Sync + Clone,
    {
        self.inner.shared_values.get_or_insert_with(make)
    }

    /// Atomically resolve or insert a shared runtime singleton value.
    pub fn shared_get_or_insert<T>(&self, value: T) -> T
    where
        T: 'static + Send + Sync + Clone,
    {
        self.inner.shared_values.get_or_insert_with(move || value)
    }

    pub fn shared_insert<T>(&self, value: T)
    where
        T: 'static + Send + Sync,
    {
        self.inner.shared_values.insert(value);
    }

    /// Register a typed resource prepared by an owner behind its public
    /// runtime contract. The caller must hold the host publication fence.
    pub(crate) fn shared_insert_event_resource(
        &self,
        value: rustok_events_module::RuntimeResource,
    ) {
        self.inner.shared_values.insert_erased(value);
    }

    /// Atomically insert a typed runtime value only when no value of that type exists.
    ///
    /// Returns `true` to the caller that reserved the lifecycle and `false` to concurrent callers
    /// that observed an existing owner. This avoids check-then-insert races around spawned tasks.
    pub fn shared_insert_if_absent<T>(&self, value: T) -> bool
    where
        T: 'static + Send + Sync,
    {
        self.inner.shared_values.insert_if_absent(value)
    }

    pub fn shared_take<T>(&self) -> Option<T>
    where
        T: 'static + Send + Sync,
    {
        self.inner.shared_values.take::<T>()
    }

    /// Unconditionally removes a shared typed value from the context, returning whether it was present.
    pub fn shared_remove<T>(&self) -> bool
    where
        T: 'static + Send + Sync,
    {
        self.inner.shared_values.remove::<T>()
    }

    pub fn shared_contains<T>(&self) -> bool
    where
        T: 'static + Send + Sync,
    {
        self.inner.shared_values.contains::<T>()
    }

    pub fn shared_map<T, R>(&self, map: impl FnOnce(&T) -> R) -> Option<R>
    where
        T: 'static + Send + Sync,
    {
        self.inner
            .shared_values
            .read_lock()
            .get(&TypeId::of::<T>())
            .and_then(|value| value.downcast_ref::<T>())
            .map(map)
    }

    pub fn effective_policy_cache(&self) -> rustok_modules::ModuleEffectivePolicyCache {
        self.inner
            .shared_values
            .get_or_insert_with(rustok_modules::ModuleEffectivePolicyCache::new)
    }

    pub fn module_runtime_extensions(&self) -> Arc<ModuleRuntimeExtensions> {
        // INVARIANT: ModuleRuntimeExtensions is registered in ServerRuntimeContext during bootstrap_app_runtime before any request handlers execute.
        self.shared_get::<Arc<ModuleRuntimeExtensions>>()
            .expect("ModuleRuntimeExtensions not initialized; bootstrap_app_runtime must run first")
    }
}

pub fn module_runtime_extensions_from_ctx(
    ctx: &ServerRuntimeContext,
) -> Arc<ModuleRuntimeExtensions> {
    ctx.module_runtime_extensions()
}

#[derive(Clone)]
pub struct ServerAuthRuntime {
    runtime_ctx: ServerRuntimeContext,
    auth_config: Option<AuthConfig>,
}

impl ServerAuthRuntime {
    pub fn new(runtime_ctx: ServerRuntimeContext, auth_config: AuthConfig) -> Self {
        Self {
            runtime_ctx,
            auth_config: Some(auth_config),
        }
    }

    pub fn without_auth(runtime_ctx: ServerRuntimeContext) -> Self {
        Self {
            runtime_ctx,
            auth_config: None,
        }
    }

    pub fn runtime_ctx(&self) -> &ServerRuntimeContext {
        &self.runtime_ctx
    }

    pub fn auth_config(&self) -> Option<&AuthConfig> {
        self.auth_config.as_ref()
    }

    pub fn require_auth_config(&self) -> Result<&AuthConfig, crate::error::Error> {
        self.auth_config.as_ref().ok_or_else(|| {
            crate::error::Error::Message("Auth runtime configuration is missing".to_string())
        })
    }
}

impl FromRef<ServerAuthRuntime> for ServerRuntimeContext {
    fn from_ref(input: &ServerAuthRuntime) -> Self {
        input.runtime_ctx.clone()
    }
}

impl FromRef<ServerAuthRuntime> for DatabaseConnection {
    fn from_ref(input: &ServerAuthRuntime) -> Self {
        input.runtime_ctx.db_clone()
    }
}

impl FromRef<ServerRuntimeContext> for DatabaseConnection {
    fn from_ref(input: &ServerRuntimeContext) -> Self {
        input.db_clone()
    }
}

impl FromRef<ServerRuntimeContext> for Arc<RustokSettings> {
    fn from_ref(input: &ServerRuntimeContext) -> Self {
        input.settings_arc()
    }
}

impl FromRef<ServerAuthRuntime> for Arc<RustokSettings> {
    fn from_ref(input: &ServerAuthRuntime) -> Self {
        input.runtime_ctx.settings_arc()
    }
}

#[cfg(test)]
mod tests {
    use super::{ServerRuntimeContext, ServerSharedValues};
    use crate::common::settings::RustokSettings;
    use sea_orm::DatabaseConnection;

    #[test]
    fn attached_runtime_link_preserves_identity_without_owning_registry() {
        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let link = super::ServerRuntimeContextLink::attached(&ctx);
        let marker = std::sync::Arc::new(());
        let weak = std::sync::Arc::downgrade(&marker);
        ctx.shared_insert(marker);
        ctx.shared_insert(link.clone());

        let operation = link.resolve().unwrap();
        assert!(operation.same_runtime(&ctx));
        drop(ctx);
        assert!(
            weak.upgrade().is_some(),
            "in-flight operation owns the runtime"
        );
        drop(operation);
        assert!(weak.upgrade().is_none());
        assert!(
            link.resolve().is_err(),
            "expired parent must not be reconstructed"
        );
    }

    #[test]
    fn configured_worker_requires_its_selected_owner() {
        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        assert!(ctx.require_worker_owner("search", "test worker").is_err());
        ctx.shared_insert(rustok_core::ModuleRegistry::new());
        let error = ctx
            .require_worker_owner("search", "test worker")
            .err()
            .unwrap();
        assert!(
            error
                .to_string()
                .contains("requires the selected search module")
        );
        assert!(!ctx.runtime_worker_required::<bool>());
        ctx.shared_insert(rustok_core::ModuleRegistry::new().register(rustok_search::SearchModule));
        assert!(ctx.require_worker_owner("search", "test worker").is_ok());
        assert!(ctx.require_worker_owner("forum", "test worker").is_err());
    }

    #[test]
    fn worker_published_but_finished_is_not_successful_bootstrap() {
        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let inspect =
            || super::published_worker_running::<bool>(&ctx, "sample worker", |finished| *finished);
        assert!(!inspect().expect("missing handle permits bootstrap"));

        ctx.shared_insert(false);
        assert!(inspect().expect("running handle is idempotently reusable"));

        ctx.shared_insert(true);
        let error = inspect().expect_err("exited worker cannot be reported as healthy");
        assert!(format!("{error}").contains("sample worker has terminated"));
        // The published handle stays owned until shutdown drains the task.
        assert!(ctx.shared_contains::<bool>());
    }

    #[tokio::test]
    async fn published_worker_is_not_reported_ready_after_stop() {
        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        ctx.shared_insert(false);
        let stop = crate::services::stop_handle::StopHandle::ensure(&ctx);
        stop.stop().await;
        let error =
            super::published_worker_running::<bool>(&ctx, "sample worker", |finished| *finished)
                .expect_err("shutdown must fence repeated worker bootstrap");
        assert!(format!("{error}").contains("during server shutdown"));
        assert!(
            ctx.shared_contains::<bool>(),
            "shutdown still owns the handle"
        );
    }

    #[test]
    fn shared_take_returns_and_removes_the_typed_value() {
        let values = ServerSharedValues::default();
        values.insert(String::from("tenant-listener"));

        assert_eq!(values.take::<String>().as_deref(), Some("tenant-listener"));
        assert!(!values.contains::<String>());
        assert!(values.take::<String>().is_none());
    }

    #[test]
    fn shared_take_does_not_disturb_other_types() {
        let values = ServerSharedValues::default();
        values.insert(String::from("listener"));
        values.insert(42_u64);

        assert_eq!(values.take::<String>().as_deref(), Some("listener"));
        assert_eq!(values.get::<u64>(), Some(42));
    }

    #[test]
    fn start_reservation_rolls_back_and_preserves_committed_ownership() {
        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        {
            let claimed = super::ServerRuntimeStartReservation::try_claim(&ctx, 5_usize)
                .expect("first bootstrap owns reservation");
            assert!(
                super::ServerRuntimeStartReservation::try_claim(&ctx, 6_usize).is_none(),
                "second starter must not replace an in-flight owner"
            );
            assert_eq!(ctx.shared_get::<usize>(), Some(5));
            drop(claimed);
        }
        assert!(
            !ctx.shared_contains::<usize>(),
            "failed startup must release claim"
        );
        super::ServerRuntimeStartReservation::try_claim(&ctx, 7_usize)
            .expect("retry after failed startup")
            .commit();
        assert_eq!(ctx.shared_get::<usize>(), Some(7));
        assert!(
            super::ServerRuntimeStartReservation::try_claim(&ctx, 8_usize).is_none(),
            "committed startup keeps ownership reserved"
        );
    }

    #[test]
    fn concurrent_worker_start_reservations_have_one_local_owner() {
        use std::sync::{
            Arc, Barrier,
            atomic::{AtomicUsize, Ordering},
        };

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        const STARTERS: usize = 12;
        let enter = Arc::new(Barrier::new(STARTERS));
        let leave = Arc::new(Barrier::new(STARTERS));
        let winners = Arc::new(AtomicUsize::new(0));

        std::thread::scope(|scope| {
            for _ in 0..STARTERS {
                let ctx = ctx.clone();
                let enter = enter.clone();
                let leave = leave.clone();
                let winners = winners.clone();
                scope.spawn(move || {
                    enter.wait();
                    let claim = super::ServerRuntimeStartReservation::try_claim(&ctx, 1_u16);
                    if claim.is_some() {
                        winners.fetch_add(1, Ordering::Relaxed);
                    }
                    // Keep the unique claim alive until every competing
                    // starter has attempted the same atomic reservation.
                    leave.wait();
                    if let Some(claim) = claim {
                        claim.commit();
                    }
                });
            }
        });
        assert_eq!(winners.load(Ordering::Relaxed), 1);
        assert!(ctx.shared_contains::<u16>());
    }

    #[test]
    fn cancelled_async_start_releases_reservation_before_retry() {
        use std::future::Future;
        use std::task::{Context, Waker};

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let pending_bootstrap = async {
            let _reservation = super::ServerRuntimeStartReservation::try_claim(&ctx, 1_u32)
                .expect("startup claims marker");
            std::future::pending::<()>().await;
        };
        let mut pending_bootstrap = Box::pin(pending_bootstrap);
        let mut task = Context::from_waker(Waker::noop());
        assert!(Future::poll(pending_bootstrap.as_mut(), &mut task).is_pending());
        assert!(ctx.shared_contains::<u32>(), "async startup holds marker");
        // Cancellation is a drop of the in-flight future, not an Err
        // returned from its body. The marker must still be released.
        drop(pending_bootstrap);
        assert!(!ctx.shared_contains::<u32>());
        super::ServerRuntimeStartReservation::try_claim(&ctx, 2_u32)
            .expect("retry can claim after cancellation")
            .commit();
    }

    #[test]
    fn shared_insert_if_absent_has_one_owner_and_preserves_the_first_value() {
        let values = ServerSharedValues::default();

        assert!(values.insert_if_absent(String::from("first")));
        assert!(!values.insert_if_absent(String::from("second")));
        assert_eq!(values.get::<String>().as_deref(), Some("first"));
    }

    #[test]
    fn shared_take_restores_value_if_strong_reference_is_held() {
        use std::any::TypeId;

        let values = ServerSharedValues::default();
        values.insert(vec![1, 2, 3]);

        // Retain an extra reference to the internal Arc
        let outer_clone = values
            .read_lock()
            .get(&TypeId::of::<Vec<i32>>())
            .unwrap()
            .clone();

        // Strong count is 2 (values map + outer_clone), unwrapping fails and restores to map
        assert!(values.take::<Vec<i32>>().is_none());
        assert!(values.contains::<Vec<i32>>());

        drop(outer_clone);
        // Strong count is now 1, unwrapping succeeds and removes from map
        let unwrapped = values.take::<Vec<i32>>();
        assert_eq!(unwrapped.as_deref(), Some(&[1, 2, 3][..]));
        assert!(!values.contains::<Vec<i32>>());
    }

    #[test]
    fn shared_remove_unconditionally_clears_the_type() {
        let values = ServerSharedValues::default();
        values.insert(String::from("temporary"));
        assert!(values.contains::<String>());
        assert!(values.remove::<String>());
        assert!(!values.contains::<String>());
        assert!(!values.remove::<String>());
    }

    #[test]
    fn shared_replacement_and_removal_drop_values_outside_the_registry_lock() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        struct DropProbe {
            values: ServerSharedValues,
            drops: Arc<AtomicUsize>,
        }

        impl Drop for DropProbe {
            fn drop(&mut self) {
                // A nonblocking write acquisition detects the regression
                // without deadlocking the test process.
                assert!(
                    self.values.values.try_write().is_ok(),
                    "service destructor must run outside the registry lock"
                );
                self.drops.fetch_add(1, Ordering::Relaxed);
            }
        }

        let values = ServerSharedValues::default();
        let drops = Arc::new(AtomicUsize::new(0));
        let probe = || DropProbe {
            values: values.clone(),
            drops: drops.clone(),
        };
        values.insert(probe());
        values.insert(probe());
        assert_eq!(drops.load(Ordering::Relaxed), 1);
        assert!(values.contains::<DropProbe>());

        assert!(values.remove::<DropProbe>());
        assert_eq!(drops.load(Ordering::Relaxed), 2);
        assert!(!values.contains::<DropProbe>());
    }

    #[test]
    fn shared_get_or_insert_returns_existing_or_inserts_new() {
        let values = ServerSharedValues::default();
        assert_eq!(values.get_or_insert_with(|| 100_u32), 100);
        assert_eq!(values.get_or_insert_with(|| 200_u32), 100);
    }

    #[test]
    fn require_auth_config_behavior() {
        use super::{ServerAuthRuntime, ServerRuntimeContext};
        use crate::common::settings::RustokSettings;
        use sea_orm::DatabaseConnection;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let unauth = ServerAuthRuntime::without_auth(ctx.clone());
        assert!(unauth.require_auth_config().is_err());

        let authed = ServerAuthRuntime::new(
            ctx,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        );
        assert!(authed.require_auth_config().is_ok());
    }

    #[test]
    fn runtime_settings_identity_and_snapshot_are_stable_across_clones() {
        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let clone = ctx.clone();
        let other =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        assert!(ctx.same_runtime(&clone));
        assert!(!ctx.same_runtime(&other));
        assert!(std::sync::Arc::ptr_eq(
            &ctx.settings_arc(),
            &clone.settings_arc()
        ));

        let raw =
            serde_json::json!({"rustok": {"cors": {"allowed_origins": ["https://first.example"]}}});
        let first = ctx.bind_router_settings_snapshot(raw.clone()).unwrap();
        let repeated = clone.bind_router_settings_snapshot(raw).unwrap();
        assert!(std::sync::Arc::ptr_eq(&first, &repeated));
        let changed =
            serde_json::json!({"rustok": {"cors": {"allowed_origins": ["https://other.example"]}}});
        assert!(
            clone
                .bind_router_settings_snapshot(changed.clone())
                .is_err()
        );
        assert!(other.bind_router_settings_snapshot(changed).is_ok());
    }

    #[test]
    fn mismatching_effective_settings_are_rejected_without_exposing_values() {
        let settings = RustokSettings::default();
        let ctx = ServerRuntimeContext::new(DatabaseConnection::default(), settings.clone());
        assert!(ctx.require_matching_settings(&settings).is_ok());
        let mut changed = settings.clone();
        changed.runtime.host_mode = crate::common::settings::RuntimeHostMode::RegistryOnly;
        assert!(ctx.require_matching_settings(&changed).is_err());
        let mut changed = settings;
        changed.email.smtp.password = "sensitive-bootstrap-test-secret".into();
        let error = ctx
            .require_matching_settings(&changed)
            .unwrap_err()
            .to_string();
        assert!(error.contains("do not match"));
        assert!(!error.contains("sensitive-bootstrap-test-secret"));
    }

    #[test]
    fn from_ref_extracts_arc_rustok_settings() {
        use super::{ServerAuthRuntime, ServerRuntimeContext};
        use crate::common::settings::RustokSettings;
        use axum::extract::FromRef;
        use sea_orm::DatabaseConnection;
        use std::sync::Arc;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let auth_rt = ServerAuthRuntime::without_auth(ctx.clone());

        let settings_from_ctx: Arc<RustokSettings> = FromRef::from_ref(&ctx);
        let settings_from_auth: Arc<RustokSettings> = FromRef::from_ref(&auth_rt);
        assert_eq!(
            settings_from_ctx.runtime.host_mode,
            settings_from_auth.runtime.host_mode
        );
    }

    #[test]
    fn server_auth_runtime_without_auth() {
        use super::{ServerAuthRuntime, ServerRuntimeContext};
        use crate::common::settings::RustokSettings;
        use axum::extract::FromRef;
        use sea_orm::DatabaseConnection;

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let auth_rt = ServerAuthRuntime::without_auth(ctx.clone());
        assert!(auth_rt.auth_config().is_none());

        let extracted_ctx: ServerRuntimeContext = FromRef::from_ref(&auth_rt);
        assert_eq!(
            extracted_ctx.settings().runtime.host_mode,
            ctx.settings().runtime.host_mode
        );

        let _: DatabaseConnection = FromRef::from_ref(&auth_rt);
        let _: DatabaseConnection = FromRef::from_ref(&ctx);
    }
}
