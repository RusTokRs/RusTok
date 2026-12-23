//! Host adapter that binds the RBAC owner's module-availability contract to
//! the platform module registry and the tenant's effective module policy.
//!
//! Ownership (which module declares which permission) is derived once from
//! the compiled module registry and RBAC legacy resource reservations. It is
//! shared through the runtime context; the enabled set is resolved per tenant. RBAC control-plane reads use a live
//! owner policy observation; other callers explicitly choose their read path.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rustok_core::ModuleRegistry;
use rustok_modules::{ModuleControlPlane, SharedModuleEffectivePolicyReader};
use rustok_rbac::{PermissionAvailability, graphql::RbacModuleAvailabilityError};

use super::effective_module_policy::{
    EffectiveModulePolicyService, ModulePolicyAuthorityRevision, ServerEffectiveModulePolicyReader,
};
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
    Ok(PermissionAvailability::complete_composed_ownership(
        ownership,
    ))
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

/// Credential and recipient authorization must observe the serving owner,
/// not a locally valid TTL entry that may predate a remote module disable.
pub(super) async fn resolve_authoritative_permission_availability(
    db: &sea_orm::DatabaseConnection,
    registry: &ModuleRegistry,
    ownership: &Arc<BTreeMap<String, String>>,
    tenant_id: uuid::Uuid,
) -> Result<PermissionAvailability> {
    let authority = RequestModulePolicyAuthority::resolve(
        db,
        registry.clone(),
        Arc::clone(ownership),
        tenant_id,
        false,
    )
    .await?;
    Ok(authority.availability)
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

/// Advisory invitation reads must use the same explicitly composed
/// registry as issuance, without bootstrapping composition or taking locks.
pub(crate) async fn observe_invite_module_policy(
    db: &sea_orm::DatabaseConnection,
    registry: Option<&ModuleRegistry>,
    tenant_id: uuid::Uuid,
) -> Result<Option<Arc<RequestModulePolicyAuthority>>> {
    let Some(registry) = registry else {
        return Ok(None);
    };
    let ownership = Arc::new(build_permission_ownership(db, registry)?);
    RequestModulePolicyAuthority::resolve(db, registry.clone(), ownership, tenant_id, false)
        .await
        .map(Arc::new)
        .map(Some)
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

/// Shared GraphQL and native provider for the RBAC control-plane reads.
struct ServerRbacModuleAvailabilityProvider {
    policy_reader: SharedModuleEffectivePolicyReader,
    ownership: Result<Arc<BTreeMap<String, String>>, RbacModuleAvailabilityError>,
}

impl ServerRbacModuleAvailabilityProvider {
    fn new(ctx: &ServerRuntimeContext, registry: ModuleRegistry) -> Self {
        // Capture the immutable registry and its permission owners, not the
        // parent runtime that publishes this provider.
        let ownership = permission_ownership(ctx, &registry).map_err(|error| {
            tracing::error!(%error, "RBAC permission ownership is unavailable");
            RbacModuleAvailabilityError
        });
        Self {
            policy_reader: ServerEffectiveModulePolicyReader::shared(ctx.db_clone(), registry),
            ownership,
        }
    }
}

#[async_trait::async_trait]
impl rustok_rbac::graphql::RbacModuleAvailabilityProvider for ServerRbacModuleAvailabilityProvider {
    async fn permission_availability(
        &self,
        tenant_id: &uuid::Uuid,
    ) -> Result<PermissionAvailability, RbacModuleAvailabilityError> {
        let ownership = self.ownership.as_ref().map_err(|error| *error)?;
        let policy = self
            .policy_reader
            .0
            .resolve(*tenant_id)
            .await
            .map_err(|_| RbacModuleAvailabilityError)?;
        Ok(PermissionAvailability::new(
            ownership.as_ref().clone(),
            policy.enabled_module_slugs().into_iter().collect(),
        ))
    }
}

pub fn rbac_module_availability_handle(
    ctx: &ServerRuntimeContext,
) -> Option<rustok_rbac::graphql::RbacModuleAvailabilityHandle> {
    let registry = ctx.shared_get::<ModuleRegistry>()?;
    Some(rustok_rbac::graphql::RbacModuleAvailabilityHandle(
        Arc::new(ServerRbacModuleAvailabilityProvider::new(ctx, registry)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    async fn missing_composed_ownership_rejects_the_snapshot() {
        assert_composed_provider_unavailable(Err(RbacModuleAvailabilityError)).await;
    }

    #[tokio::test]
    async fn failed_tenant_policy_read_rejects_the_snapshot() {
        assert_composed_provider_unavailable(Ok(Arc::new(BTreeMap::new()))).await;
    }

    async fn assert_composed_provider_unavailable(
        ownership: Result<Arc<BTreeMap<String, String>>, RbacModuleAvailabilityError>,
    ) {
        use rustok_rbac::graphql::RbacModuleAvailabilityProvider;

        let provider = ServerRbacModuleAvailabilityProvider {
            policy_reader: ServerEffectiveModulePolicyReader::shared(
                sea_orm::DatabaseConnection::default(),
                ModuleRegistry::new(),
            ),
            ownership,
        };
        assert_eq!(
            provider
                .permission_availability(&uuid::Uuid::new_v4())
                .await,
            Err(RbacModuleAvailabilityError)
        );
    }
}
