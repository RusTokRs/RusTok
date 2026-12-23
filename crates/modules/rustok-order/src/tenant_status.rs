use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{
    HostRuntimeContext, Permission, PortActorKind, PortCallPolicy, PortContext, PortError,
    has_effective_permission, tenant_rbac::SharedPersistedUserAuthorityReader,
};
use rustok_core::{PermissionScope, SecurityContext, UserRole};
use rustok_order_ports::{
    OrderStatusRequest, OrderStatusSnapshot, SharedTenantOrderStatusReader,
    TenantOrderStatusReadPort,
};
use uuid::Uuid;

use crate::InProcessOrderStatusReader;

pub fn tenant_order_status_reader_from_host(
    host: &HostRuntimeContext,
) -> Option<Arc<dyn TenantOrderStatusReadPort>> {
    if let Some(reader) = host.shared_get::<SharedTenantOrderStatusReader>() {
        return Some(reader.0);
    }
    let authority = host.shared_get::<SharedPersistedUserAuthorityReader>()?;
    Some(Arc::new(EmbeddedTenantOrderStatusReader {
        authority,
        status: InProcessOrderStatusReader::new(host.db_clone()),
    }))
}

struct EmbeddedTenantOrderStatusReader {
    authority: SharedPersistedUserAuthorityReader,
    status: InProcessOrderStatusReader,
}

#[async_trait]
impl TenantOrderStatusReadPort for EmbeddedTenantOrderStatusReader {
    async fn read_tenant_order_status(
        &self,
        context: PortContext,
        admitted_permissions: &[Permission],
        request: OrderStatusRequest,
    ) -> Result<OrderStatusSnapshot, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let deny = || {
            PortError::forbidden(
                "order.tenant_status_permission_denied",
                "Tenant-wide Order read permission is required",
            )
        };
        let required = Permission::ORDERS_READ;
        if context.actor.kind != PortActorKind::User
            || !has_effective_permission(admitted_permissions, &required)
        {
            return Err(deny());
        }
        let user = Uuid::parse_str(&context.actor.id)
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(deny)?;
        let tenant = Uuid::parse_str(context.tenant_id.trim())
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| {
                PortError::validation("order.invalid_tenant", "A valid tenant is required")
            })?;
        // This port has a permission ceiling, not an authenticated original
        // user-role/row-scope snapshot. Never apply a newly acquired live
        // staff role to that ceiling, and never trust agent role labels.
        if !admitted_tenant_wide_order_scope(user, admitted_permissions) {
            return Err(deny());
        }
        self.require_current_tenant_scope(tenant, user).await?;
        let result = self.status.read_order_status(context, request).await;
        // The result is advisory and read-only, but revocation during the
        // order query must still discard the materialized projection.
        self.require_current_tenant_scope(tenant, user).await?;
        result
    }
}

impl EmbeddedTenantOrderStatusReader {
    async fn require_current_tenant_scope(
        &self,
        tenant: Uuid,
        user: Uuid,
    ) -> Result<(), PortError> {
        let authority = self.authority.0.read(tenant, user, true).await?;
        let role = authority
            .role_slug
            .as_deref()
            .and_then(|slug| slug.parse::<UserRole>().ok())
            .unwrap_or(UserRole::Customer);
        if !current_tenant_wide_order_scope(role, user, &authority.permissions) {
            return Err(PortError::forbidden(
                "order.tenant_status_permission_denied",
                "Tenant-wide Order read permission is required",
            ));
        }
        Ok(())
    }
}

fn admitted_tenant_wide_order_scope(user: Uuid, admitted: &[Permission]) -> bool {
    // Customer is the least-privileged role in the common policy engine.
    // Only an explicit staff capability (on Orders) can establish All
    // without independently authenticated role-scope evidence.
    current_tenant_wide_order_scope(UserRole::Customer, user, admitted)
}

fn current_tenant_wide_order_scope(role: UserRole, user: Uuid, permissions: &[Permission]) -> bool {
    let required = Permission::ORDERS_READ;
    SecurityContext::from_permissions(role, Some(user), permissions.iter().copied())
        .get_scope(required.resource, required.action)
        == PermissionScope::All
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn promotion_cannot_widen_an_admitted_own_scope() {
        let user = Uuid::new_v4();
        let own = [Permission::ORDERS_READ];
        let all = [Permission::new(
            Permission::ORDERS_READ.resource,
            rustok_api::Action::Manage,
        )];
        assert!(!admitted_tenant_wide_order_scope(user, &own));
        assert!(admitted_tenant_wide_order_scope(user, &all));
        assert!(!admitted_tenant_wide_order_scope(user, &[]));
        assert!(!admitted_tenant_wide_order_scope(
            user,
            &[Permission::PRODUCTS_MANAGE, Permission::ORDERS_READ]
        ));
        let moderate = Permission::new(
            Permission::ORDERS_READ.resource,
            rustok_api::Action::Moderate,
        );
        assert!(!admitted_tenant_wide_order_scope(user, &[moderate]));
        assert!(admitted_tenant_wide_order_scope(
            user,
            &[moderate, Permission::ORDERS_READ]
        ));
        assert!(current_tenant_wide_order_scope(
            UserRole::Manager,
            user,
            &own
        ));
        assert!(!current_tenant_wide_order_scope(
            UserRole::Customer,
            user,
            &own
        ));
        assert!(current_tenant_wide_order_scope(
            UserRole::Customer,
            user,
            &all
        ));
        assert!(!current_tenant_wide_order_scope(
            UserRole::Manager,
            user,
            &[]
        ));
        // Even when the persisted scope grows from Own to All, the original
        // read-only permission ceiling is unchanged and cannot authorize it.
        for live_role in [UserRole::Customer, UserRole::Manager, UserRole::SuperAdmin] {
            assert!(
                !(admitted_tenant_wide_order_scope(user, &own)
                    && current_tenant_wide_order_scope(live_role, user, &own))
            );
        }
    }
}
