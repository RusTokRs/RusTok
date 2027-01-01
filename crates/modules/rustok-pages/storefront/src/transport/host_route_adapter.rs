use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use super::ApiError;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StorefrontPageRouteDisposition {
    Canonical,
    Redirect,
    Gone,
    NotFound,
    Conflict,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StorefrontPageRouteDecision {
    pub disposition: StorefrontPageRouteDisposition,
    pub canonical_path: Option<String>,
    pub canonical_slug: Option<String>,
    pub canonical_page_id: Option<String>,
    pub canonical_locale: Option<String>,
    pub channel_id: Option<String>,
}

#[cfg(feature = "ssr")]
impl StorefrontPageRouteDecision {
    fn terminal(disposition: StorefrontPageRouteDisposition) -> Self {
        Self {
            disposition,
            canonical_path: None,
            canonical_slug: None,
            canonical_page_id: None,
            canonical_locale: None,
            channel_id: None,
        }
    }
}

pub async fn resolve_storefront_page_route(
    page_slug: String,
    locale: Option<String>,
) -> Result<StorefrontPageRouteDecision, ApiError> {
    storefront_page_route_native(page_slug, locale)
        .await
        .map_err(ApiError::from)
}

#[server(prefix = "/api/fn", endpoint = "pages/route-decision")]
async fn storefront_page_route_native(
    page_slug: String,
    locale: Option<String>,
) -> Result<StorefrontPageRouteDecision, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_core::SecurityContext;
        use rustok_core::events::TransactionalEventBus;
        use rustok_pages::PageStatus;
        use rustok_pages::{
            PAGE_ROUTE_NOT_FOUND, PAGE_ROUTE_RESOLUTION_CONFLICT, PageBuilderArtifactService,
            PageRouteDisposition, PageRouteService, PageService, PagesError,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "pages/route-decision requires TransactionalEventBus in host runtime context",
                )
            })?;
        let request_context = leptos_axum::extract::<rustok_api::RequestContext>()
            .await
            .ok();
        let selected_channel = leptos_axum::extract::<rustok_api::OptionalChannel>()
            .await
            .map_err(|_| ServerFnError::new("Pages channel context is unavailable"))?
            .0;
        let tenant_context = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(|_| ServerFnError::new("Pages tenant context is unavailable"))?;

        if !tenant_context.is_active
            || tenant_context.id.is_nil()
            || request_context
                .as_ref()
                .is_some_and(|request| request.tenant_id != tenant_context.id)
        {
            return Err(ServerFnError::new("Invalid Pages request scope"));
        }
        let tenant_id = tenant_context.id;

        if !rustok_pages::pages_module_available_from_host(&runtime_ctx, tenant_id)
            .await
            .map_err(|_| {
                ServerFnError::new("Pages module availability is temporarily unavailable")
            })?
        {
            return Ok(StorefrontPageRouteDecision::terminal(
                StorefrontPageRouteDisposition::NotFound,
            ));
        }
        let channels = rustok_pages::PagesChannelAvailability::from_host(&runtime_ctx);
        if !channels
            .for_request_or_selected(
                tenant_id,
                request_context.as_ref(),
                selected_channel.as_ref(),
            )
            .await
            .map_err(|_| {
                ServerFnError::new("Pages channel availability is temporarily unavailable")
            })?
        {
            return Ok(StorefrontPageRouteDecision::terminal(
                StorefrontPageRouteDisposition::NotFound,
            ));
        }

        let proof = leptos_axum::extract::<rustok_pages::PageChannelLanguageProof>()
            .await
            .map_err(|_| ServerFnError::new("Pages publication language unavailable"))?;
        let locales = rustok_pages::PagePublicationLocales::from_request(
            tenant_id,
            request_context.as_ref(),
            selected_channel.as_ref(),
            proof.0.as_ref(),
            locale.as_deref(),
        )
        .map_err(ServerFnError::new)?;
        let requested_route_locale = locale.as_deref().and_then(rustok_api::normalize_locale_tag);
        let requested_locale = locales.requested();
        let fallback_locale = locales.default_locale();
        let locale_candidates = locales.candidates(requested_locale);
        let channel_id = request_context
            .as_ref()
            .and_then(|request| request.channel_id)
            .or_else(|| selected_channel.as_ref().map(|channel| channel.id));
        let public_channel_slug = match request_context.as_ref() {
            Some(ctx) if ctx.channel_id.is_some() => {
                normalize_channel_slug(ctx.channel_slug.as_deref())
            }
            _ => selected_channel
                .as_ref()
                .and_then(|channel| normalize_channel_slug(Some(&channel.slug))),
        };
        let route_service = PageRouteService::new(runtime_ctx.db_clone());

        for candidate_locale in locale_candidates {
            let resolution = match route_service
                .resolve(tenant_id, candidate_locale.as_str(), page_slug.as_str())
                .await
            {
                Ok(resolution) => resolution,
                Err(error) if page_error_code(&error) == Some(PAGE_ROUTE_NOT_FOUND) => continue,
                Err(error) if page_error_code(&error) == Some(PAGE_ROUTE_RESOLUTION_CONFLICT) => {
                    return Ok(StorefrontPageRouteDecision::terminal(
                        StorefrontPageRouteDisposition::Conflict,
                    ));
                }
                Err(error) => return Err(ServerFnError::new(error.to_string())),
            };

            if resolution.disposition == PageRouteDisposition::Gone {
                return Ok(StorefrontPageRouteDecision::terminal(
                    StorefrontPageRouteDisposition::Gone,
                ));
            }

            let canonical = resolution.canonical.ok_or_else(|| {
                ServerFnError::new(
                    "Pages canonical or redirect route decision is missing its canonical target",
                )
            })?;
            if !locales.admits(&canonical.locale) {
                continue;
            }
            let page = match PageService::new(runtime_ctx.db_clone(), event_bus.clone())
                .with_publication_locales(&locales)
                .get_with_locale_fallback(
                    tenant_id,
                    SecurityContext::public_read(),
                    canonical.page_id,
                    canonical.locale.as_str(),
                    None,
                )
                .await
            {
                Ok(page) => page,
                Err(error) if error.is_publication_not_visible() => continue,
                Err(PagesError::PageNotFound(_)) | Err(PagesError::Forbidden(_)) => {
                    return Ok(StorefrontPageRouteDecision::terminal(
                        StorefrontPageRouteDisposition::NotFound,
                    ));
                }
                Err(error) => return Err(ServerFnError::new(error.to_string())),
            };
            if page.status != PageStatus::Published {
                return Ok(StorefrontPageRouteDecision::terminal(
                    StorefrontPageRouteDisposition::NotFound,
                ));
            }
            if !is_visible_for_public_channel(
                page.channel_slugs.as_slice(),
                public_channel_slug.as_deref(),
            ) {
                continue;
            }
            // A storefront route renders only the published landing. A published page without
            // one in any candidate locale has nothing to render, so its route does not exist.
            let has_landing = PageBuilderArtifactService::new(runtime_ctx.db_clone())
                .with_publication_locales(Some(&locales))
                .has_public_bound_artifact_with_fallback(
                    tenant_id,
                    canonical.page_id,
                    canonical.locale.as_str(),
                    Some(fallback_locale),
                    public_channel_slug.as_deref(),
                )
                .await
                .map_err(|error| ServerFnError::new(error.to_string()))?;
            if !has_landing {
                return Ok(StorefrontPageRouteDecision::terminal(
                    StorefrontPageRouteDisposition::NotFound,
                ));
            }

            let disposition = if resolution.disposition == PageRouteDisposition::Redirect
                || candidate_locale
                    != requested_route_locale
                        .as_deref()
                        .unwrap_or(requested_locale)
            {
                StorefrontPageRouteDisposition::Redirect
            } else {
                StorefrontPageRouteDisposition::Canonical
            };
            return Ok(StorefrontPageRouteDecision {
                disposition,
                canonical_path: Some(canonical.path),
                canonical_slug: Some(canonical.slug),
                canonical_page_id: Some(canonical.page_id.to_string()),
                canonical_locale: Some(canonical.locale),
                channel_id: channel_id.map(|value| value.to_string()),
            });
        }

        Ok(StorefrontPageRouteDecision::terminal(
            StorefrontPageRouteDisposition::NotFound,
        ))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (page_slug, locale);
        Err(ServerFnError::new(
            "pages/route-decision requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn page_error_code(error: &rustok_pages::PagesError) -> Option<&str> {
    match error {
        rustok_pages::PagesError::Rich(error) => error.error_code.as_deref(),
        _ => None,
    }
}

#[cfg(feature = "ssr")]
fn normalize_channel_slug(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
}

#[cfg(feature = "ssr")]
fn is_visible_for_public_channel(
    channel_slugs: &[String],
    public_channel_slug: Option<&str>,
) -> bool {
    if channel_slugs.is_empty() {
        return true;
    }
    let Some(public_channel_slug) = public_channel_slug else {
        return false;
    };
    channel_slugs
        .iter()
        .any(|slug| slug.eq_ignore_ascii_case(public_channel_slug))
}
