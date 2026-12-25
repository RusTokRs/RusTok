use leptos::prelude::*;

use super::canonical_route::ResolvedCanonicalRoute;

#[server(prefix = "/api/fn", endpoint = "storefront/resolve-canonical-route")]
pub(crate) async fn resolve_canonical_route(
    locale: String,
    route: String,
) -> Result<Option<ResolvedCanonicalRoute>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_content_ports::SharedCanonicalRouteResolver;
        use rustok_core::ModuleRuntimeExtensions;

        // Use the same middleware-resolved tenant as the storefront document and module policy.
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let runtime = expect_context::<rustok_api::HostRuntimeContext>();
        let extensions = runtime
            .shared_get::<std::sync::Arc<ModuleRuntimeExtensions>>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "canonical route runtime extensions are not initialized; host bootstrap must provide ModuleRuntimeExtensions",
                )
            })?;
        let resolver = extensions
            .get::<SharedCanonicalRouteResolver>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "canonical route resolver is not initialized; host bootstrap must register it",
                )
            })?;
        let resolved = resolver
            .0
            .resolve_route(tenant.id, locale.as_str(), route.as_str())
            .await
            .map_err(ServerFnError::new)?;
        if let Some(value) = &resolved {
            value
                .validate_for_route(route.as_str())
                .map_err(ServerFnError::new)?;
        }
        Ok(resolved.map(|resolved| ResolvedCanonicalRoute {
            target_kind: resolved.target_kind,
            target_id: resolved.target_id.to_string(),
            locale: resolved.locale,
            matched_url: resolved.matched_url,
            canonical_url: resolved.canonical_url,
            redirect_required: resolved.redirect_required,
        }))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (locale, route);
        Err(ServerFnError::new(
            "storefront/resolve-canonical-route requires the `ssr` feature",
        ))
    }
}
