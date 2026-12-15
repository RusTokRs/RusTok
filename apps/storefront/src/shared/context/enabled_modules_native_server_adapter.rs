use leptos::prelude::*;

#[server(prefix = "/api/fn", endpoint = "storefront/list-enabled-modules")]
pub(crate) async fn list_enabled_modules() -> Result<Vec<String>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::{PortActor, PortContext};
        use rustok_channel_ports::{
            CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelStorefrontModuleAdmissionPort,
            StorefrontModuleRequestChannel,
        };

        // One implementation per concept: this is the native counterpart
        // of the GraphQL `storefrontEnabledModules` query, so it resolves through
        // the same owner-issued effective policy (Core/platform defaults
        // plus recorded tenant intent). Reading raw `tenant_modules`
        // rows here under-reported default-enabled modules and, after
        // tri-state `enabled` (NULL = no recorded intent), cannot express
        // effective state at all.
        let runtime = expect_context::<rustok_api::HostRuntimeContext>();
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let request = leptos_axum::extract::<rustok_api::RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        let selected = leptos_axum::extract::<rustok_api::OptionalChannel>()
            .await
            .map_err(ServerFnError::new)?;
        if !tenant.is_active || tenant.id != request.tenant_id {
            return Err(ServerFnError::new(
                "storefront module tenant is unavailable",
            ));
        }
        let reader = runtime
            .shared_get::<rustok_modules::SharedModuleEffectivePolicyReader>()
            .ok_or_else(|| {
                ServerFnError::new("effective module policy reader is not configured")
            })?;
        let enabled = reader
            .0
            .resolve(tenant.id)
            .await
            .map_err(|_| ServerFnError::new("effective module policy is unavailable"))?
            .enabled_module_slugs();
        let port = runtime
            .shared_get::<std::sync::Arc<dyn ChannelStorefrontModuleAdmissionPort>>()
            .ok_or_else(|| ServerFnError::new("storefront module admission is unavailable"))?;
        let context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("rustok-storefront.enabled-modules"),
            request.locale.clone(),
            request.correlation_id.clone(),
        )
        .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
        .with_deadline(std::time::Duration::from_secs(2));
        let mut modules = port
            .admit_storefront_modules(
                context,
                StorefrontModuleRequestChannel {
                    tenant_id: request.tenant_id,
                    id: request.channel_id,
                    slug: request.channel_slug.as_deref(),
                },
                selected.0.as_ref(),
                enabled,
            )
            .await
            .map_err(|_| ServerFnError::new("storefront module admission is unavailable"))?;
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
