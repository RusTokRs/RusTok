use leptos::prelude::*;

#[server(prefix = "/api/fn", endpoint = "storefront/list-enabled-modules")]
pub(crate) async fn list_enabled_modules() -> Result<Vec<String>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{PortActor, PortContext};
        use rustok_channel_ports::{
            ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, admit_frontend_channel,
        };

        // One implementation per concept: this is the native counterpart
        // of the GraphQL `storefrontEnabledModules` query, so it resolves through
        // the same owner-issued effective policy (Core/platform defaults
        // plus recorded tenant intent). Reading raw `tenant_modules`
        // rows here under-reported default-enabled modules and, after
        // tri-state `enabled` (NULL = no recorded intent), cannot express
        // effective state at all.
        let runtime = use_context::<rustok_api::HostRuntimeContext>()
            .ok_or_else(|| ServerFnError::new("storefront module runtime is unavailable"))?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let request = leptos_axum::extract::<rustok_api::RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        let selected = leptos_axum::extract::<rustok_api::OptionalChannel>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<rustok_api::OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !tenant.is_active
            || tenant.id.is_nil()
            || tenant.id != request.tenant_id
            || auth
                .0
                .as_ref()
                .is_some_and(|auth| auth.tenant_id != tenant.id)
        {
            return Err(ServerFnError::new(
                "storefront module tenant is unavailable",
            ));
        }
        let reader = runtime
            .shared_get::<rustok_modules::SharedModuleEffectivePolicyReader>()
            .ok_or_else(|| {
                ServerFnError::new("effective module policy reader is not configured")
            })?;
        let enabled = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            reader.0.resolve(tenant.id),
        )
        .await
        .map_err(|_| ServerFnError::new("effective module policy verification timed out"))?
        .map_err(|_| ServerFnError::new("effective module policy is unavailable"))?
        .enabled_module_slugs();
        let port = runtime
            .shared_get::<Option<std::sync::Arc<dyn ActiveChannelSelectionPort>>>()
            .unwrap_or_else(|| {
                runtime.shared_get::<std::sync::Arc<dyn ActiveChannelSelectionPort>>()
            });
        let context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("rustok-storefront.enabled-modules"),
            request.locale.clone(),
            request.correlation_id.clone(),
        )
        .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2));
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            admit_frontend_channel(port.as_deref(), context, &request, selected.0.as_ref()),
        )
        .await
        .map_err(|_| ServerFnError::new("storefront connection verification timed out"))?
        .map_err(|_| ServerFnError::new("storefront connection is unavailable"))?;
        let mut modules = enabled;
        modules.sort();
        Ok(modules)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "storefront/list-enabled-modules requires the `ssr` feature",
        ))
    }
}
