use std::sync::Arc;

use rustok_ai::order_status_reader::{AiOrderStatusReader, AiOrderStatusSnapshot};
use rustok_api::{
    HostRuntimeContext, Permission, PortActorKind, PortContext, PortError,
    has_effective_permission, module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_core::{PermissionScope, SecurityContext, UserRole};
use rustok_order::{InProcessOrderStatusReader, OrderStatusRequest};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

pub(crate) fn embedded_reader(
    context: &HostRuntimeContext,
) -> Option<Arc<dyn AiOrderStatusReader>> {
    let policy = context.shared_get::<SharedModuleEffectivePolicyReader>()?;
    let db = context.db_clone();
    let owner = InProcessOrderStatusReader::new(db.clone());
    Some(Arc::new(EmbeddedOrderStatusReader { policy, owner, db }))
}

struct EmbeddedOrderStatusReader {
    policy: SharedModuleEffectivePolicyReader,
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
        for slug in ["ai", "order", "ai_order_connector"] {
            if !policy
                .decisions
                .iter()
                .any(|entry| entry.module_slug == slug && entry.enabled)
            {
                return Err(PortError::unavailable(
                    "ai_order.connector_disabled",
                    "AI order status is not enabled for this tenant",
                ));
            }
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
