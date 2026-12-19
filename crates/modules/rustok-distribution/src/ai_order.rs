use std::sync::Arc;

use rustok_ai::order_status_reader::{
    AiOrderStatusReader, AiOrderStatusSnapshot, ORDER_STATUS_DEFAULT,
    SharedAiOrderStatusReaderFactory, order_status_enabled,
};
use rustok_api::{
    HostRuntimeContext, Permission, PortActorKind, PortContext, PortError,
    SharedStaticModuleSettingsReader, has_effective_permission,
    module_policy::{SharedActiveModuleCompositionReader, SharedModuleEffectivePolicyReader},
};
use rustok_order::{
    OrderStatusRequest, TenantOrderStatusReadPort, tenant_order_status_reader_from_host,
};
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
    let composition = context.shared_get::<SharedActiveModuleCompositionReader>()?;
    let owner = tenant_order_status_reader_from_host(context)?;
    Some(Arc::new(EmbeddedOrderStatusReader {
        policy,
        settings,
        composition,
        owner,
    }))
}

struct EmbeddedOrderStatusReader {
    policy: SharedModuleEffectivePolicyReader,
    settings: SharedStaticModuleSettingsReader,
    composition: SharedActiveModuleCompositionReader,
    owner: Arc<dyn TenantOrderStatusReadPort>,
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
        Uuid::parse_str(&context.actor.id)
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
        let transition = || {
            PortError::unavailable(
                "ai_order.transition_required",
                "Unresolved AI Order integration settings",
            )
        };
        let composition = match self
            .composition
            .0
            .integration_profile("order", "ai_order_connector", ORDER_STATUS_DEFAULT)
            .await
        {
            Ok(profile) => profile,
            Err(error) if error.code == "modules.integration_defaults_invalid" => {
                if self
                    .settings
                    .0
                    .settings(tenant_id, "ai_order_connector")
                    .await?
                    .is_some()
                {
                    return Err(transition());
                }
                return Err(PortError::unavailable(
                    "ai_order.profile_invalid",
                    "Invalid AI Order status default",
                ));
            }
            Err(_) => {
                return Err(PortError::unavailable(
                    "ai_order.composition_unavailable",
                    "No serving composition",
                ));
            }
        };
        if !composition.ai_selected || !composition.owner_selected || composition.retired_selected {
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
            return Err(transition());
        }
        let inherited = composition.default_enabled.unwrap_or(false);
        let settings = self.settings.0.settings(tenant_id, "ai").await?;
        if !order_status_enabled(settings.as_ref().map(|row| &row.settings), inherited)? {
            return Err(PortError::unavailable(
                "ai_order.status_disabled",
                "Order status enrichment is disabled",
            ));
        }

        let status = self
            .owner
            .read_tenant_order_status(context, permissions, OrderStatusRequest { order_id })
            .await
            .map_err(|error| match error.code.as_str() {
                "order.tenant_status_permission_denied" => deny(),
                "rbac.persisted_role_unavailable" => PortError::unavailable(
                    "ai_order.scope_unavailable",
                    "Order read scope is unavailable",
                ),
                "rbac.persisted_grants_unavailable" => PortError::unavailable(
                    "ai_order.grants_unavailable",
                    "Order read permissions are unavailable",
                ),
                _ => error,
            })?;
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
