use std::sync::Arc;

use rustok_ai::order_status_reader::{
    AiOrderStatusReader, AiOrderStatusSnapshot, ORDER_STATUS_DEFAULT,
    SharedAiOrderStatusReaderFactory, order_status_enabled,
};
use rustok_api::{
    HostRuntimeContext, Permission, PortActorKind, PortContext, PortError,
    SharedStaticModuleSettingsReader, has_effective_permission,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_core::{PermissionScope, SecurityContext, UserRole};
use rustok_order::{InProcessOrderStatusReader, OrderStatusRequest};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

pub(crate) fn register(
    extensions: &mut rustok_core::ModuleRuntimeExtensions,
) -> rustok_core::Result<()> {
    if extensions.contains::<SharedAiOrderStatusReaderFactory>() {
        return Err(rustok_core::Error::Validation(
            "AI order status reader factory is already registered".into(),
        ));
    }
    extensions.insert(SharedAiOrderStatusReaderFactory(embedded_reader));
    Ok(())
}

fn embedded_reader(context: &HostRuntimeContext) -> Option<Arc<dyn AiOrderStatusReader>> {
    let policy = context.shared_get::<SharedModuleEffectivePolicyReader>()?;
    let settings = context.shared_get::<SharedStaticModuleSettingsReader>()?;
    let db = context.db_clone();
    let owner = InProcessOrderStatusReader::new(db.clone());
    Some(Arc::new(EmbeddedOrderStatusReader {
        policy,
        settings,
        owner,
        db,
    }))
}

struct EmbeddedOrderStatusReader {
    policy: SharedModuleEffectivePolicyReader,
    settings: SharedStaticModuleSettingsReader,
    owner: InProcessOrderStatusReader,
    db: DatabaseConnection,
}

#[async_trait::async_trait]
impl AiOrderStatusReader for EmbeddedOrderStatusReader {
    async fn read_order_status(
        &self,
        context: PortContext,
        permissions: &[Permission],
        order_id: Uuid,
    ) -> Result<AiOrderStatusSnapshot, PortError> {
        let deny = || {
            PortError::forbidden(
                "ai_order.status_permission_denied",
                "Tenant-wide Order read permission is required",
            )
        };
        let user_id = Uuid::parse_str(&context.actor.id)
            .ok()
            .filter(|id| !id.is_nil() && context.actor.kind == PortActorKind::User)
            .ok_or_else(deny)?;
        let required = Permission::ORDERS_READ;
        if !has_effective_permission(permissions, &required) {
            return Err(deny());
        }
        let tenant_id = Uuid::parse_str(context.tenant_id.trim())
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation("ai_order.invalid_tenant", "A valid tenant is required")
            })?;
        let policy = self.policy.0.resolve(tenant_id).await.map_err(|_| {
            PortError::unavailable(
                "ai_order.policy_unavailable",
                "Module policy is unavailable",
            )
        })?;
        for slug in ["ai", "order"] {
            if !policy
                .decisions
                .iter()
                .any(|entry| entry.module_slug == slug && entry.enabled)
            {
                return Err(PortError::unavailable(
                    "ai_order.owner_disabled",
                    "AI order status is not enabled for this tenant",
                ));
            }
        }

        // Only the admitted manifest may supply an inherited default. A
        // previously installed pair must first pass the maintenance cutover.
        let composition = rustok_modules::ModuleControlPlane::new(self.db.clone())
            .composition()
            .active_snapshot()
            .await
            .map_err(|_| {
                PortError::unavailable("ai_order.composition_unavailable", "No serving composition")
            })?;
        let manifest = &composition.manifest;
        if !manifest["modules"]["ai"].is_object()
            || !manifest["modules"]["order"].is_object()
            || manifest["modules"].get("ai_order_connector").is_some()
        {
            return Err(PortError::unavailable(
                "ai_order.composition_incompatible",
                "AI Order status requires an admitted owner-only composition",
            ));
        }
        // Block unresolved installations even if a later composition was
        // admitted without the old entry. Never derive intent from its row.
        if self
            .settings
            .0
            .settings(tenant_id, "ai_order_connector")
            .await?
            .is_some()
        {
            return Err(PortError::unavailable(
                "ai_order.transition_required",
                "Unresolved AI Order integration settings",
            ));
        }
        let defaults = &manifest["settings"]["integration_defaults"];
        if !defaults.is_null() && !defaults.is_object() {
            return Err(PortError::unavailable(
                "ai_order.profile_invalid",
                "Invalid integration defaults",
            ));
        }
        let inherited = match defaults.get(ORDER_STATUS_DEFAULT) {
            None => false,
            Some(value) => value.as_bool().ok_or_else(|| {
                PortError::unavailable(
                    "ai_order.profile_invalid",
                    "Invalid AI Order status default",
                )
            })?,
        };
        let settings = self.settings.0.settings(tenant_id, "ai").await?;
        if !order_status_enabled(settings.as_ref().map(|row| &row.settings), inherited)? {
            return Err(PortError::unavailable(
                "ai_order.status_disabled",
                "Order status enrichment is disabled",
            ));
        }

        // A customer's Orders:Read grant is own-row only. Resolve the persisted
        // role instead of inferring staff status from a list of permissions.
        let role = rustok_rbac::resolve_persisted_role_slug_on(&self.db, tenant_id, user_id)
            .await
            .map_err(|_| {
                PortError::unavailable(
                    "ai_order.scope_unavailable",
                    "Order read scope is unavailable",
                )
            })?
            .parse::<UserRole>()
            .unwrap_or(UserRole::Customer);
        let current = rustok_rbac::resolve_persisted_permissions_on(&self.db, &tenant_id, &user_id)
            .await
            .map_err(|_| {
                PortError::unavailable(
                    "ai_order.grants_unavailable",
                    "Order read permissions are unavailable",
                )
            })?;
        if !has_effective_permission(&current, &required) {
            return Err(deny());
        }
        let scope =
            SecurityContext::from_permissions(role, Some(user_id), permissions.iter().copied())
                .get_scope(required.resource, required.action);
        if scope != PermissionScope::All {
            return Err(deny());
        }

        let status = self
            .owner
            .read_order_status(context, OrderStatusRequest { order_id })
            .await?;
        Ok(AiOrderStatusSnapshot {
            order_id: status.order_id,
            status: status.status,
            paid: status.paid,
            shipped: status.shipped,
            delivered: status.delivered,
            total_amount: status.total_amount,
        })
    }
}
