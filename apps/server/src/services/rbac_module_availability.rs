//! Host adapter that binds the RBAC owner's module-availability contract to
//! the platform module registry and the tenant's effective module policy.
//!
//! Ownership (which module declares which permission) is derived once from
//! the compiled module registry and shared through the runtime context; the
//! enabled set is resolved per tenant through the revision-bound effective
//! policy cache, so disabling a module takes effect without a restart.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rustok_core::ModuleRegistry;
use rustok_modules::ModuleControlPlane;
use rustok_rbac::PermissionAvailability;

use super::effective_module_policy::{EffectiveModulePolicyService, ModulePolicyAuthorityRevision};
use super::server_runtime_context::ServerRuntimeContext;
use crate::error::{Error, Result};

#[derive(Clone)]
pub struct RbacPermissionOwnership(pub Arc<BTreeMap<String, String>>);

fn build_permission_ownership(
    db: &sea_orm::DatabaseConnection,
    registry: &ModuleRegistry,
) -> Result<BTreeMap<String, String>> {
    // The definition catalog is an owner service: obtain it through the
    // control plane instead of constructing it in the host adapter.
    let catalog = ModuleControlPlane::new(db.clone())
        .catalog(registry)
        .map_err(|error| {
            Error::Message(format!("RBAC permission ownership catalog failed: {error}"))
        })?;
    let mut ownership: BTreeMap<String, String> = BTreeMap::new();
    for definition in catalog.definitions() {
        for permission in &definition.permissions {
            // First registration wins: ownership must be stable and must not
            // depend on registry iteration order.
            ownership
                .entry(permission.key.clone())
                .or_insert_with(|| definition.slug.clone());
        }
    }
    Ok(ownership)
}

pub(super) fn permission_ownership(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
) -> Result<Arc<BTreeMap<String, String>>> {
    if let Some(cached) = ctx.shared_get::<RbacPermissionOwnership>() {
        return Ok(cached.0);
    }
    let ownership = Arc::new(build_permission_ownership(ctx.db(), registry)?);
    ctx.shared_insert(RbacPermissionOwnership(ownership.clone()));
    Ok(ownership)
}

/// Resolve the availability snapshot for a tenant. Returns `Ok(None)` when
/// no module registry is composed into this runtime (all permissions are
/// platform-core in that case). Resolution failures are surfaced: callers on
/// the authorization path must fail closed rather than silently treating a
/// disabled module's permissions as active.
pub async fn permission_availability_for(
    ctx: &ServerRuntimeContext,
    tenant_id: uuid::Uuid,
) -> Result<Option<PermissionAvailability>> {
    let Some(registry) = ctx.shared_get::<ModuleRegistry>() else {
        return Ok(None);
    };
    let ownership = permission_ownership(ctx, &registry)?;
    resolve_permission_availability(
        ctx.db(),
        &registry,
        &ctx.effective_policy_cache(),
        &ownership,
        tenant_id,
    )
    .await
    .map(Some)
}

/// Immutable observation of the Modules owner's static policy. Registry
/// inputs are trusted host composition, not permission authority. Equality
/// compares the tenant-bound evidence, not the registry's pointer identity.
#[derive(Clone)]
pub(crate) struct RequestModulePolicyAuthority {
    registry: ModuleRegistry,
    ownership: Arc<BTreeMap<String, String>>,
    revision: ModulePolicyAuthorityRevision,
    identity: rustok_modules::EffectivePolicyCacheIdentity,
    availability: PermissionAvailability,
}

impl std::fmt::Debug for RequestModulePolicyAuthority {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RequestModulePolicyAuthority")
            .field("revision", &self.revision)
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl PartialEq for RequestModulePolicyAuthority {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision
            && self.identity == other.identity
            && self.availability == other.availability
    }
}

impl Eq for RequestModulePolicyAuthority {}

impl RequestModulePolicyAuthority {
    async fn resolve(
        db: &sea_orm::DatabaseConnection,
        registry: ModuleRegistry,
        ownership: Arc<BTreeMap<String, String>>,
        tenant_id: uuid::Uuid,
        initialize: bool,
    ) -> Result<Self> {
        let (revision, snapshot) = EffectiveModulePolicyService::resolve_authority_snapshot(
            db, &registry, tenant_id, initialize,
        )
        .await
        .map_err(|error| Error::Message(format!("module policy resolution failed: {error}")))?;
        let enabled = snapshot.policy.into_enabled_modules().into_iter().collect();
        let availability = PermissionAvailability::new((*ownership).clone(), enabled);
        Ok(Self {
            registry,
            ownership,
            revision,
            identity: snapshot.cache_identity,
            availability,
        })
    }

    pub(crate) fn availability(&self) -> &PermissionAvailability {
        &self.availability
    }

    pub(crate) fn covers(&self, permissions: &[rustok_api::Permission]) -> bool {
        permissions
            .iter()
            .all(|permission| self.availability.is_active(permission))
    }

    pub(crate) async fn is_current(
        &self,
        db: &sea_orm::DatabaseConnection,
        tenant_id: uuid::Uuid,
        permissions: &[rustok_api::Permission],
    ) -> Result<bool> {
        if self.identity.tenant_id() != tenant_id || !self.covers(permissions) {
            return Ok(false);
        }
        let live = Self::resolve(
            db,
            self.registry.clone(),
            Arc::clone(&self.ownership),
            tenant_id,
            false,
        )
        .await?;
        Ok(self == &live)
    }
}

/// Use the current owner policy, never the process-local TTL cache. Retain
/// the exact observation used to filter the admitted grants.
pub(crate) async fn authoritative_permission_availability_for(
    ctx: &ServerRuntimeContext,
    tenant_id: uuid::Uuid,
    initialize: bool,
) -> Result<Option<Arc<RequestModulePolicyAuthority>>> {
    let Some(registry) = ctx.shared_get::<ModuleRegistry>() else {
        return Ok(None);
    };
    let ownership = permission_ownership(ctx, &registry)?;
    RequestModulePolicyAuthority::resolve(ctx.db(), registry, ownership, tenant_id, initialize)
        .await
        .map(Arc::new)
        .map(Some)
}

pub(super) async fn resolve_permission_availability(
    db: &sea_orm::DatabaseConnection,
    registry: &ModuleRegistry,
    cache: &rustok_modules::ModuleEffectivePolicyCache,
    ownership: &BTreeMap<String, String>,
    tenant_id: uuid::Uuid,
) -> Result<PermissionAvailability> {
    let policy = EffectiveModulePolicyService::resolve_cached(db, registry, tenant_id, cache)
        .await
        .map_err(|error| Error::Message(format!("module policy resolution failed: {error}")))?;
    let enabled: BTreeSet<String> = policy.into_enabled_modules().into_iter().collect();
    Ok(PermissionAvailability::new(ownership.clone(), enabled))
}

/// Initialize composition before checking out the credential transaction.
pub(crate) async fn prepare_invite_module_policy(
    db: &sea_orm::DatabaseConnection,
    registry: Option<&ModuleRegistry>,
) -> Result<()> {
    if registry.is_some() {
        super::platform_composition::PlatformCompositionService::active_snapshot(db)
            .await
            .map_err(|error| Error::Message(format!("module composition unavailable: {error}")))?;
    }
    Ok(())
}

/// Caller holds SQLite's write fence or a PostgreSQL transaction. No cache
/// or additional pool checkout; locks remain held until commit.
pub(crate) async fn lock_invite_module_policy(
    db: &sea_orm::DatabaseConnection,
    tx: &sea_orm::DatabaseTransaction,
    registry: Option<&ModuleRegistry>,
    tenant_id: uuid::Uuid,
) -> Result<(String, Option<PermissionAvailability>)> {
    let Some(registry) = registry else {
        return Ok(("v1:uncomposed".to_string(), None));
    };
    let ownership = build_permission_ownership(db, registry)?;
    let (composition_revision, policy, state) =
        super::effective_module_policy::lock_static_module_policy_in_transaction(
            db, tx, registry, tenant_id,
        )
        .await?;
    let binding = format!(
        "v1:{}:{}:{}",
        composition_revision,
        state.current_sequence,
        policy.policy_revision()
    );
    let enabled = policy.into_enabled_modules().into_iter().collect();
    Ok((
        binding,
        Some(PermissionAvailability::new(ownership, enabled)),
    ))
}

/// GraphQL provider registered with the RBAC owner queries/mutations.
pub struct ServerRbacModuleAvailabilityProvider {
    db: sea_orm::DatabaseConnection,
    registry: Option<ModuleRegistry>,
    policy_cache: rustok_modules::ModuleEffectivePolicyCache,
    ownership: Option<Arc<BTreeMap<String, String>>>,
}

impl ServerRbacModuleAvailabilityProvider {
    pub fn new(ctx: ServerRuntimeContext) -> Self {
        // The host publishes this provider inside its own capability snapshot.
        // Capture the immutable registry and its permission owners, not the
        // parent runtime. Keep using the same revision-bound policy cache.
        let registry = ctx.shared_get::<ModuleRegistry>();
        let ownership = registry.as_ref().and_then(|registry| {
            match permission_ownership(&ctx, registry) {
                Ok(ownership) => Some(ownership),
                Err(error) => {
                    tracing::error!(
                        %error,
                        "RBAC permission ownership is unavailable; denying all permissions"
                    );
                    None
                }
            }
        });
        Self {
            db: ctx.db_clone(),
            registry,
            policy_cache: ctx.effective_policy_cache(),
            ownership,
        }
    }
}

#[async_trait::async_trait]
impl rustok_rbac::graphql::RbacModuleAvailabilityProvider for ServerRbacModuleAvailabilityProvider {
    async fn permission_availability(
        &self,
        tenant_id: &uuid::Uuid,
    ) -> Option<PermissionAvailability> {
        let registry = self.registry.as_ref()?;
        let Some(ownership) = self.ownership.as_ref() else {
            // An uncomposed host and a failed ownership catalog are different
            // states. Never return None for the latter.
            return Some(PermissionAvailability::all_disabled());
        };
        match resolve_permission_availability(
            &self.db,
            registry,
            &self.policy_cache,
            ownership,
            *tenant_id,
        )
        .await
        {
            Ok(snapshot) => Some(snapshot),
            Err(error) => {
                tracing::error!(
                    %error,
                    tenant_id = %tenant_id,
                    "RBAC module availability resolution failed; failing closed for module-owned permissions"
                );
                Some(fail_closed_availability(ownership))
            }
        }
    }
}

fn fail_closed_availability(ownership: &BTreeMap<String, String>) -> PermissionAvailability {
    PermissionAvailability::new(ownership.clone(), BTreeSet::new())
}

pub fn rbac_module_availability_handle(
    ctx: &ServerRuntimeContext,
) -> Option<rustok_rbac::graphql::RbacModuleAvailabilityHandle> {
    ctx.shared_get::<ModuleRegistry>()?;
    Some(rustok_rbac::graphql::RbacModuleAvailabilityHandle(
        Arc::new(ServerRbacModuleAvailabilityProvider::new(ctx.clone())),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::Permission;

    #[test]
    fn published_availability_provider_does_not_keep_runtime_alive() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        ctx.shared_insert(ModuleRegistry::new());
        let marker = Arc::new(());
        let weak = Arc::downgrade(&marker);
        ctx.shared_insert(marker);
        ctx.shared_insert(rbac_module_availability_handle(&ctx).unwrap());

        drop(ctx);
        assert!(weak.upgrade().is_none());
    }

    #[tokio::test]
    async fn missing_composed_ownership_denies_even_core_permissions() {
        use rustok_rbac::graphql::RbacModuleAvailabilityProvider;

        let provider = ServerRbacModuleAvailabilityProvider {
            db: sea_orm::DatabaseConnection::default(),
            registry: Some(ModuleRegistry::new()),
            policy_cache: rustok_modules::ModuleEffectivePolicyCache::new(),
            ownership: None,
        };
        let snapshot = provider
            .permission_availability(&uuid::Uuid::new_v4())
            .await
            .expect("composed registry must not be treated as absent");
        assert!(!snapshot.is_active(&Permission::USERS_MANAGE));
        assert!(!snapshot.is_active(&Permission::POSTS_MANAGE));
    }

    #[test]
    fn failed_availability_snapshot_keeps_module_permissions_dormant() {
        let ownership = RbacPermissionOwnership(Arc::new(BTreeMap::from([
            ("posts:manage".to_string(), "blog".to_string()),
            ("ai:providers:manage".to_string(), "ai".to_string()),
        ])));
        let snapshot = fail_closed_availability(&ownership.0);
        assert!(!snapshot.is_active(&Permission::POSTS_MANAGE));
        assert!(!snapshot.is_active(&Permission::AI_PROVIDERS_MANAGE));
        assert!(snapshot.is_active(&Permission::USERS_MANAGE));
        assert_eq!(
            snapshot.dormant_permissions(&[Permission::POSTS_MANAGE, Permission::USERS_MANAGE]),
            vec![Permission::POSTS_MANAGE]
        );
    }
}
