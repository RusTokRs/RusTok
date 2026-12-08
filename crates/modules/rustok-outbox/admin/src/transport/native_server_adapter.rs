use leptos::prelude::*;

use crate::core::OutboxAdminBootstrap;
#[cfg(feature = "ssr")]
use crate::core::OutboxCounterSnapshot;

pub async fn fetch_bootstrap_native() -> Result<Option<OutboxAdminBootstrap>, ServerFnError> {
    outbox_bootstrap_native().await
}

#[cfg(feature = "ssr")]
fn require_outbox_admin_tenant_scope(
    auth_tenant_id: uuid::Uuid,
    resolved_tenant_id: uuid::Uuid,
) -> Result<(), ServerFnError> {
    if auth_tenant_id == resolved_tenant_id
        && !auth_tenant_id.is_nil()
        && !resolved_tenant_id.is_nil()
    {
        return Ok(());
    }

    tracing::warn!(
        auth_tenant_id = %auth_tenant_id,
        resolved_tenant_id = %resolved_tenant_id,
        code = "outbox.admin_tenant_scope_mismatch",
        boundary = "outbox_admin_native_transport",
        "outbox admin permissions cannot cross the resolved tenant boundary"
    );
    Err(ServerFnError::new("Outbox admin access is denied"))
}

#[server(prefix = "/api/fn", endpoint = "outbox/bootstrap")]
async fn outbox_bootstrap_native() -> Result<Option<OutboxAdminBootstrap>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{
            AuthContext, OptionalTenant, Permission, SharedOutboxTenantDiagnostics,
            has_effective_permission,
        };
        let auth = leptos_axum::extract::<AuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        if auth.user_id.is_nil() {
            return Err(ServerFnError::new(
                "authenticated user is required for outbox inspection",
            ));
        }
        let tenant = leptos_axum::extract::<OptionalTenant>()
            .await
            .map_err(ServerFnError::new)?
            .0
            .ok_or_else(|| {
                ServerFnError::new("tenant context is required for outbox inspection")
            })?;
        if tenant.id.is_nil() {
            return Err(ServerFnError::new(
                "tenant context is required for outbox inspection",
            ));
        }
        require_outbox_admin_tenant_scope(auth.tenant_id, tenant.id)?;

        if !has_effective_permission(&auth.permissions, &Permission::LOGS_READ) {
            return Err(ServerFnError::new(
                "logs:read required to inspect outbox operational state",
            ));
        }

        let host = use_context::<rustok_api::HostRuntimeContext>()
            .ok_or_else(|| ServerFnError::new("Host runtime is unavailable"))?;
        let Some(provider) = host.shared_get::<SharedOutboxTenantDiagnostics>() else {
            // No SQL relay was admitted on this host. Do not invent queue counts.
            return Ok(None);
        };
        let counters = provider
            .0
            .snapshot(tenant.id)
            .await
            .map_err(ServerFnError::new)?;

        Ok(Some(OutboxAdminBootstrap {
            tenant_slug: Some(tenant.slug),
            counters: vec![
                OutboxCounterSnapshot {
                    key: "pending".to_string(),
                    label: "Pending events".to_string(),
                    value: counters.pending,
                },
                OutboxCounterSnapshot {
                    key: "dispatched".to_string(),
                    label: "Dispatched events".to_string(),
                    value: counters.dispatched,
                },
                OutboxCounterSnapshot {
                    key: "failed".to_string(),
                    label: "Failed events".to_string(),
                    value: counters.failed,
                },
                OutboxCounterSnapshot {
                    key: "retries".to_string(),
                    label: "Max retry count".to_string(),
                    value: counters.max_retry_count,
                },
            ],
            relay_notes: vec![
                "Relay execution remains owned by apps/server runtime wiring.".to_string(),
                "This module-owned UI is read-only and does not replace transport controllers."
                    .to_string(),
            ],
        }))
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "rustok-outbox-admin requires the `ssr` feature for native bootstrap",
        ))
    }
}
