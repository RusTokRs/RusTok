use leptos::prelude::*;

use super::ApiError;
use crate::model::StorefrontPagesData;

#[cfg(feature = "ssr")]
use crate::model::{PageDetail, PageList, PageListItem, PageTranslation, PublishedLanding};

#[cfg(feature = "ssr")]
const MODULE_SLUG: &str = "pages";
#[cfg(feature = "ssr")]
use rustok_api::PLATFORM_FALLBACK_LOCALE;

/// Resolve the assigned homepage inside a real storefront document request.
#[cfg(feature = "ssr")]
pub async fn read_published_storefront_home(
    locale: &str,
) -> Option<crate::model::PublishedStorefrontHome> {
    let scope = trusted_storefront_pages_scope(locale, &[MODULE_SLUG]).await?;
    match scope
        .service
        .storefront_home(
            scope.tenant.id,
            &scope.locale,
            &scope.default_locale,
            scope.channel.as_ref(),
        )
        .await
    {
        Ok(home) => home.map(|home| crate::model::PublishedStorefrontHome {
            title: home.title,
            description: home.description,
            landing: published_landing(home.landing),
        }),
        Err(_) => {
            tracing::warn!(
                "Published Pages home is unavailable; serving the standard storefront home"
            );
            None
        }
    }
}

/// Read the shared category decoration for a Product-admitted category page.
/// It is request-only: no browser endpoint, tenant selector, or fallback credentials.
#[cfg(feature = "ssr")]
pub async fn read_published_storefront_category_layout(locale: &str) -> Option<PublishedLanding> {
    let scope =
        trusted_storefront_pages_scope(locale, &[MODULE_SLUG, "commerce", "product"]).await?;
    match scope
        .service
        .storefront_category_layout(
            scope.tenant.id,
            &scope.locale,
            &scope.default_locale,
            scope.channel.as_ref(),
        )
        .await
    {
        Ok(artifact) => artifact.map(published_landing),
        Err(_) => {
            tracing::warn!(
                "Published Pages category layout is unavailable; serving the standard Product category"
            );
            None
        }
    }
}

/// Read the published layout for an independently assigned section root.
#[cfg(feature = "ssr")]
pub async fn read_published_storefront_section_home(
    locale: &str,
    section: rustok_pages::StorefrontSection,
) -> Result<Option<PublishedLanding>, ()> {
    let required_modules = [MODULE_SLUG, section.module_slug()];
    let modules = if section == rustok_pages::StorefrontSection::Shop {
        &[MODULE_SLUG, "commerce", "product"][..]
    } else {
        &required_modules
    };
    let Some(scope) = admitted_storefront_pages_scope(locale, modules).await? else {
        return Ok(None);
    };
    match scope
        .service
        .storefront_section_home(
            scope.tenant.id,
            section,
            &scope.locale,
            &scope.default_locale,
            scope.channel.as_ref(),
        )
        .await
    {
        Ok(artifact) => Ok(artifact.map(published_landing)),
        Err(_) => {
            tracing::warn!(
                section = section.module_slug(),
                "Published section home unavailable"
            );
            Err(())
        }
    }
}

/// Admitted section indexes and their optional localized overrides.
#[cfg(feature = "ssr")]
pub struct AdmittedStorefrontSectionRoutes {
    pub routes: Vec<rustok_pages::storefront_section_routes::StorefrontSectionLocaleRoute>,
    pub blog_enabled: bool,
    pub forum_enabled: bool,
}

/// Resolve configured Blog/Forum index segments from the trusted storefront
/// request only. No browser selectors can supply a tenant, channel or target.
#[cfg(feature = "ssr")]
pub async fn read_admitted_section_routes(
    locales: &[String],
) -> Result<Option<AdmittedStorefrontSectionRoutes>, rustok_api::PortError> {
    use rustok_api::{
        HostRuntimeContext, OptionalChannel, RequestContext, TenantContext,
        module_policy::SharedModuleEffectivePolicyReader,
    };
    use rustok_pages::storefront_section_routes::read_section_routes;

    let unavailable = || {
        rustok_api::PortError::unavailable(
            "pages.section_routes_unavailable",
            "Storefront section routes are unavailable",
        )
    };
    let host = use_context::<HostRuntimeContext>().ok_or_else(unavailable)?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|_| unavailable())?;
    let request = leptos_axum::extract::<RequestContext>()
        .await
        .map_err(|_| unavailable())?;
    if !tenant.is_active || tenant.id.is_nil() || tenant.id != request.tenant_id {
        return Ok(None);
    }
    let selected = leptos_axum::extract::<OptionalChannel>()
        .await
        .map_err(|_| unavailable())?
        .0;
    match (
        request.channel_id,
        request.channel_slug.as_deref(),
        selected.as_ref(),
    ) {
        (None, None, None) => {}
        (Some(id), Some(slug), Some(channel))
            if !id.is_nil()
                && !slug.is_empty()
                && channel.id == id
                && channel.slug == slug
                && channel.tenant_id == tenant.id
                && channel.is_active => {}
        _ => return Ok(None),
    }
    let policy = host
        .shared_get::<SharedModuleEffectivePolicyReader>()
        .ok_or_else(unavailable)?
        .0
        .resolve(tenant.id)
        .await
        .map_err(|_| unavailable())?;
    let enabled = |slug| {
        policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == slug && decision.enabled)
    };
    let (pages_enabled, blog_enabled, forum_enabled) =
        (enabled("pages"), enabled("blog"), enabled("forum"));
    if selected.is_some()
        && !rustok_pages::PagesChannelAvailability::from_host(&host)
            .for_request_or_selected(tenant.id, Some(&request), selected.as_ref())
            .await
            .map_err(|_| unavailable())?
    {
        return Ok(None);
    }
    let routes = read_section_routes(
        Some(&host),
        tenant.id,
        locales,
        if pages_enabled {
            selected.as_ref()
        } else {
            None
        },
        blog_enabled,
        forum_enabled,
    )
    .await
    .map_err(|_| unavailable())?;
    Ok(Some(AdmittedStorefrontSectionRoutes {
        routes,
        blog_enabled,
        forum_enabled,
    }))
}

#[cfg(feature = "ssr")]
struct TrustedStorefrontPagesScope {
    service: rustok_pages::PageService,
    tenant: rustok_api::TenantContext,
    locale: String,
    default_locale: String,
    channel: Option<rustok_pages::ChannelHomepageSelection>,
}

#[cfg(feature = "ssr")]
async fn trusted_storefront_pages_scope(
    locale: &str,
    required_modules: &[&str],
) -> Option<TrustedStorefrontPagesScope> {
    admitted_storefront_pages_scope(locale, required_modules)
        .await
        .ok()
        .flatten()
}

#[cfg(feature = "ssr")]
async fn admitted_storefront_pages_scope(
    locale: &str,
    required_modules: &[&str],
) -> Result<Option<TrustedStorefrontPagesScope>, ()> {
    use rustok_api::{
        HostRuntimeContext, RequestContext, TenantContext,
        module_policy::SharedModuleEffectivePolicyReader,
    };
    use rustok_core::events::TransactionalEventBus;

    let host = use_context::<HostRuntimeContext>().ok_or(())?;
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(|_| ())?;
    let request = leptos_axum::extract::<RequestContext>()
        .await
        .map_err(|_| ())?;
    if !tenant.is_active || tenant.id.is_nil() || request.tenant_id != tenant.id {
        return Err(());
    }
    let policy = host
        .shared_get::<SharedModuleEffectivePolicyReader>()
        .ok_or(())?
        .0
        .resolve(tenant.id)
        .await
        .map_err(|_| ())?;
    if !required_modules.iter().all(|slug| {
        policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == *slug && decision.enabled)
    }) {
        return Ok(None);
    }
    let channel = match (request.channel_id, request.channel_slug.as_deref()) {
        (Some(id), Some(slug)) if !id.is_nil() => {
            let slug = normalize_channel_slug(Some(slug)).ok_or(())?;
            let channels = rustok_pages::PagesChannelAvailability::from_host(&host);
            if !channels
                .for_request(tenant.id, Some(&request))
                .await
                .map_err(|_| ())?
            {
                return Ok(None);
            }
            Some(slug)
        }
        (None, None) => None,
        // Never widen a rejected or incomplete trusted channel selector.
        _ => return Err(()),
    };
    let web_target = leptos_axum::extract::<rustok_api::OptionalChannel>()
        .await
        .ok()
        .and_then(|channel| channel.0)
        .filter(|selected| {
            selected.tenant_id == tenant.id
                && selected.is_active
                && Some(selected.id) == request.channel_id
                && Some(selected.slug.as_str()) == channel.as_deref()
                && selected.target_type.as_deref() == Some("web_domain")
        })
        .and_then(|selected| selected.target_value);
    let locale = rustok_api::normalize_locale_tag(locale).ok_or(())?;
    let default_locale = normalize_tenant_fallback_locale(&tenant.default_locale);
    let events = host.shared_get::<TransactionalEventBus>().ok_or(())?;
    Ok(Some(TrustedStorefrontPagesScope {
        service: rustok_pages::PageService::new(host.db_clone(), events)
            .with_homepage_channel_host(Some(&host)),
        tenant,
        locale,
        default_locale,
        channel: request.channel_id.zip(channel).map(|(id, slug)| {
            rustok_pages::ChannelHomepageSelection {
                id,
                slug,
                web_domain: web_target,
            }
        }),
    }))
}

pub async fn fetch_storefront_pages_server(
    tenant_slug: Option<String>,
    page_slug: String,
    locale: Option<String>,
) -> Result<StorefrontPagesData, ApiError> {
    storefront_pages_native(tenant_slug, page_slug, locale)
        .await
        .map_err(ApiError::from)
}

#[server(prefix = "/api/fn", endpoint = "pages/storefront-data")]
async fn storefront_pages_native(
    tenant_slug: Option<String>,
    page_slug: String,
    locale: Option<String>,
) -> Result<StorefrontPagesData, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use leptos::prelude::expect_context;
        use rustok_api::HostRuntimeContext;
        use rustok_content::entities::node::ContentStatus;
        use rustok_core::SecurityContext;
        use rustok_core::events::TransactionalEventBus;
        use rustok_pages::{
            ListPagesFilter as RuntimeListPagesFilter, PageBuilderArtifactService, PageService,
            PagesCacheReadRuntime,
        };
        use rustok_tenant::TenantService;

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "pages/storefront-data requires TransactionalEventBus in host runtime context",
                )
            })?;
        let request_context = leptos_axum::extract::<rustok_api::RequestContext>()
            .await
            .ok();
        let tenant_context = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .ok();
        let channel_context = match leptos_axum::extract::<rustok_api::OptionalChannel>().await {
            Ok(rustok_api::OptionalChannel(Some(channel))) => Some(channel),
            _ => leptos_axum::extract::<rustok_api::ChannelContext>()
                .await
                .ok(),
        };

        let (tenant_id, fallback_locale) = if let Some(tenant) = tenant_context.as_ref() {
            (
                tenant.id,
                normalize_tenant_fallback_locale(tenant.default_locale.as_str()),
            )
        } else {
            let slug = super::configured_fallback_tenant_slug(tenant_slug.as_deref())?;
            let tenant = TenantService::new(runtime_ctx.db_clone())
                .get_tenant_by_slug(&slug)
                .await
                .map_err(ServerFnError::new)?;
            (
                tenant.id,
                normalize_tenant_fallback_locale(tenant.default_locale.as_str()),
            )
        };

        if !rustok_pages::pages_module_available_from_host(&runtime_ctx, tenant_id)
            .await
            .map_err(|_| {
                ServerFnError::new("Pages module availability is temporarily unavailable")
            })?
        {
            return Err(ServerFnError::new(
                "Pages module is not enabled for this tenant",
            ));
        }

        let channels = rustok_pages::PagesChannelAvailability::from_host(&runtime_ctx);
        if !channels
            .for_request_or_selected(
                tenant_id,
                request_context.as_ref(),
                channel_context.as_ref(),
            )
            .await
            .map_err(|_| {
                ServerFnError::new("Pages channel availability is temporarily unavailable")
            })?
        {
            return Err(ServerFnError::new(format!(
                "Pages channel '{}' is unavailable",
                request_context
                    .as_ref()
                    .and_then(|ctx| ctx.channel_slug.as_deref())
                    .or_else(|| channel_context.as_ref().map(|ctx| ctx.slug.as_str()))
                    .unwrap_or("current"),
            )));
        }

        let requested_locale = locale
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| request_context.as_ref().map(|ctx| ctx.locale.clone()))
            .unwrap_or_else(|| fallback_locale.clone());
        let public_channel_slug = match request_context.as_ref() {
            Some(ctx) if ctx.channel_id.is_some() => {
                normalize_channel_slug(ctx.channel_slug.as_deref())
            }
            _ => channel_context
                .as_ref()
                .and_then(|channel| normalize_channel_slug(Some(&channel.slug))),
        };

        let service = PageService::new(runtime_ctx.db_clone(), event_bus);

        let selected_page = service
            .get_public_by_slug_with_locale_fallback(
                tenant_id,
                SecurityContext::public_read(),
                requested_locale.as_str(),
                page_slug.as_str(),
                Some(fallback_locale.as_str()),
                public_channel_slug.as_deref(),
            )
            .await
            .map_err(ServerFnError::new)?;
        let selected_page = match selected_page {
            Some(page) => {
                // The landing is resolved for the locale the page itself resolved to, by the
                // artifact owner: page status, channel visibility, the locale binding and
                // artifact integrity are decided there. Nothing is derived from the page body,
                // which a public read does not return.
                let landing_locale = page
                    .effective_locale
                    .as_deref()
                    .unwrap_or(requested_locale.as_str());
                let landing = PageBuilderArtifactService::new(runtime_ctx.db_clone())
                    .with_cache(runtime_ctx.shared_get::<PagesCacheReadRuntime>())
                    .load_public_bound_artifact_with_fallback(
                        tenant_id,
                        page.id,
                        landing_locale,
                        Some(fallback_locale.as_str()),
                        public_channel_slug.as_deref(),
                    )
                    .await
                    .map_err(ServerFnError::new)?
                    .map(published_landing);

                Some(PageDetail {
                    effective_locale: page.effective_locale,
                    translation: page.translation.map(|translation| PageTranslation {
                        locale: translation.locale,
                        title: translation.title,
                        slug: translation.slug,
                        meta_title: translation.meta_title,
                        meta_description: translation.meta_description,
                    }),
                    landing,
                })
            }
            None => None,
        };

        let (items, total) = service
            .list_public_visible_with_locale_fallback(
                tenant_id,
                RuntimeListPagesFilter {
                    has_unpublished_edits: false,
                    status: Some(ContentStatus::Published),
                    template: None,
                    locale: Some(requested_locale),
                    page: 1,
                    per_page: 6,
                },
                Some(fallback_locale.as_str()),
                public_channel_slug.as_deref(),
            )
            .await
            .map_err(ServerFnError::new)?;

        Ok(StorefrontPagesData {
            selected_page,
            pages: PageList {
                items: items.into_iter().map(map_page_list_item).collect(),
                total,
            },
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (tenant_slug, page_slug, locale);
        Err(ServerFnError::new(
            "pages/storefront-data requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn normalize_tenant_fallback_locale(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        PLATFORM_FALLBACK_LOCALE.to_string()
    } else {
        value.to_string()
    }
}

/// Projects the published landing artifact for the storefront: the stored body markup and
/// stylesheet, as they are. The artifact owner has already verified both against the artifact
/// hash, so nothing is re-derived from the full document here.
#[cfg(feature = "ssr")]
fn published_landing(artifact: rustok_pages::PublishedLandingArtifact) -> PublishedLanding {
    PublishedLanding {
        locale: artifact.locale,
        html: artifact.body_html,
        css: artifact.css,
        artifact_hash: artifact.artifact_hash,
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
fn map_page_list_item(page: rustok_pages::PageListItem) -> PageListItem {
    PageListItem {
        id: page.id.to_string(),
        title: page.title,
        slug: page.slug,
        status: match page.status {
            rustok_content::entities::node::ContentStatus::Draft => "draft",
            rustok_content::entities::node::ContentStatus::Published => "published",
            rustok_content::entities::node::ContentStatus::Archived => "archived",
        }
        .to_string(),
        template: page.template,
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::{normalize_tenant_fallback_locale, published_landing};

    #[test]
    fn published_landing_is_the_stored_body_markup_and_stylesheet() {
        let artifact = rustok_pages::PublishedLandingArtifact {
            page_id: uuid::Uuid::nil(),
            locale: "en".to_string(),
            build_hash: "build".to_string(),
            artifact_hash: "artifact".to_string(),
            materialization_hash: None,
            document_html: "<html><body><h1>Document</h1></body></html>".to_string(),
            body_html: "<h1>Hello</h1>".to_string(),
            css: "h1 { color: red; }".to_string(),
            content_hash: "hash".to_string(),
        };
        let landing = published_landing(artifact);
        assert_eq!(landing.locale, "en");
        assert_eq!(landing.html, "<h1>Hello</h1>");
        assert_eq!(landing.css, "h1 { color: red; }");
        assert_eq!(landing.artifact_hash, "artifact");
    }

    /// An empty stored body is an empty landing. The body markup is never re-derived from the
    /// full document: that would render text the artifact owner did not store as the body.
    #[test]
    fn empty_body_markup_is_not_replaced_by_the_document() {
        let artifact = rustok_pages::PublishedLandingArtifact {
            page_id: uuid::Uuid::nil(),
            locale: "en".to_string(),
            build_hash: "build".to_string(),
            artifact_hash: "artifact".to_string(),
            materialization_hash: None,
            document_html: "<html><body><h1>Document</h1></body></html>".to_string(),
            body_html: String::new(),
            css: String::new(),
            content_hash: "hash".to_string(),
        };
        assert_eq!(published_landing(artifact).html, "");
    }

    #[test]
    fn tenant_fallback_locale_uses_platform_only_when_owner_value_is_blank() {
        assert_eq!(normalize_tenant_fallback_locale(" ru "), "ru");
        assert_eq!(
            normalize_tenant_fallback_locale("   "),
            super::PLATFORM_FALLBACK_LOCALE
        );
    }
}
