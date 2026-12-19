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
        let authority = self.authority.0.read(tenant, user, true).await?;
        if !has_effective_permission(&authority.permissions, &required) {
            return Err(deny());
        }
        let role = authority
            .role_slug
            .as_deref()
            .and_then(|slug| slug.parse::<UserRole>().ok())
            .unwrap_or(UserRole::Customer);
        let scope = SecurityContext::from_permissions(
            role,
            Some(user),
            admitted_permissions.iter().copied(),
        )
        .get_scope(required.resource, required.action);
        if scope != PermissionScope::All {
            return Err(deny());
        }
        self.status.read_order_status(context, request).await
    }
}
