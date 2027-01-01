use async_graphql::{Context, Enum, ErrorExtensions, Object, Result};
use rustok_api::{
    AuthContext, RequestContext, TenantContext,
    graphql::require_modules_enabled,
    graphql::resolve_graphql_locale,
    graphql::{GraphqlRuntimeInputs, require_module_enabled},
};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use rustok_telemetry::metrics;
use sea_orm::DatabaseConnection;
use std::time::Instant;
use uuid::Uuid;

use crate::services::page::{is_page_visible_for_channel, normalize_page_list_size};
use crate::services::rbac::can_read_non_public_pages;
use crate::{PageBuilderArtifactService, PageService};

use super::map_pages_error;
use super::runtime_data::PagesGraphqlRuntimeData;
use super::types::*;

const MODULE_SLUG: &str = "pages";

#[derive(Clone, Copy, Debug, Enum, Eq, PartialEq)]
#[graphql(name = "StorefrontSection")]
pub enum GqlStorefrontSection {
    Shop,
    Blog,
    Forum,
    ForumCategory,
    ForumTopic,
}

impl From<GqlStorefrontSection> for crate::StorefrontSection {
    fn from(section: GqlStorefrontSection) -> Self {
        match section {
            GqlStorefrontSection::Shop => Self::Shop,
            GqlStorefrontSection::Blog => Self::Blog,
            GqlStorefrontSection::Forum => Self::Forum,
            GqlStorefrontSection::ForumCategory => Self::ForumCategory,
            GqlStorefrontSection::ForumTopic => Self::ForumTopic,
        }
    }
}

#[derive(Default)]
pub struct PagesQuery;

#[Object(name = "PagesDomainQuery")]
impl PagesQuery {
    /// The assigned published homepage, with visitor visibility even for author sessions.
    async fn storefront_home_page(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
    ) -> Result<Option<GqlPublishedHomePage>> {
        let scope = storefront_assignment_scope(ctx, &[]).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let locales = publication_locales(ctx, locale.as_deref())?;
        PageService::new(db.clone(), event_bus.clone())
            .with_homepage_channel_host(
                ctx.data_opt::<GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .with_publication_locales(&locales)
            .storefront_home_with_cache(
                scope.tenant_id,
                locales.requested(),
                locales.default_locale(),
                scope.channel.as_ref(),
                assigned_landing_cache(ctx),
            )
            .await
            .map(|home| home.map(Into::into))
            .map_err(map_pages_error)
    }

    /// Released content assigned to a module's own section homepage, not to the site root.
    async fn storefront_section_home(
        &self,
        ctx: &Context<'_>,
        section: GqlStorefrontSection,
        locale: Option<String>,
    ) -> Result<Option<GqlPublishedLanding>> {
        let section = crate::StorefrontSection::from(section);
        let owner_slug = section.module_slug();
        let modules = [owner_slug, "product"];
        let required = if section == crate::StorefrontSection::Shop {
            &modules[..]
        } else {
            &modules[..1]
        };
        let scope = storefront_assignment_scope(ctx, required).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let locales = publication_locales(ctx, locale.as_deref())?;
        PageService::new(db.clone(), event_bus.clone())
            .with_homepage_channel_host(
                ctx.data_opt::<GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .with_publication_locales(&locales)
            .storefront_section_home_with_cache(
                scope.tenant_id,
                section,
                locales.requested(),
                locales.default_locale(),
                scope.channel.as_ref(),
                assigned_landing_cache(ctx),
            )
            .await
            .map(|landing| landing.map(Into::into))
            .map_err(map_pages_error)
    }

    /// The tenant's optional published decoration for Product category views.
    async fn storefront_category_layout(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
    ) -> Result<Option<GqlPublishedLanding>> {
        let scope = storefront_assignment_scope(ctx, &["commerce", "product"]).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let locales = publication_locales(ctx, locale.as_deref())?;
        PageService::new(db.clone(), event_bus.clone())
            .with_homepage_channel_host(
                ctx.data_opt::<GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .with_publication_locales(&locales)
            .storefront_category_layout_with_cache(
                scope.tenant_id,
                locales.requested(),
                locales.default_locale(),
                scope.channel.as_ref(),
                assigned_landing_cache(ctx),
            )
            .await
            .map(|landing| landing.map(Into::into))
            .map_err(map_pages_error)
    }

    async fn page(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPage>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_pages_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let security = request_security_context(ctx);
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(
            tenant,
            ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
            tenant_id,
        )?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let mut service = PageService::new(db.clone(), event_bus.clone());
        let locale = if is_public_request(ctx) {
            let locales = publication_locales(ctx, Some(&locale))?;
            service = service.with_publication_locales(&locales);
            locales.requested().to_owned()
        } else {
            locale
        };
        let page = match service
            .get_with_locale_fallback(tenant_id, security, id, &locale, None)
            .await
        {
            Ok(page) => page,
            Err(crate::PagesError::PageNotFound(_)) => return Ok(None),
            Err(error) if is_public_request(ctx) && error.is_publication_not_visible() => {
                return Ok(None);
            }
            // To a visitor an unpublished page does not exist; a permission error would
            // confirm that the id is taken.
            Err(crate::PagesError::Forbidden(_)) if is_public_request(ctx) => return Ok(None),
            Err(err) => return Err(async_graphql::Error::new(err.to_string())),
        };

        if is_public_request(ctx)
            && (page.status != crate::PageStatus::Published
                || !is_page_visible_for_request(
                    &page.channel_slugs,
                    public_channel_slug(ctx).as_deref(),
                    false,
                ))
        {
            return Ok(None);
        }

        Ok(Some(page.into()))
    }

    /// Compose the saved working copy for this exact locale with its assigned
    /// layout. Requires source access to the page, not template-catalog access.
    async fn saved_page_preview(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: String,
    ) -> Result<Option<GqlSavedPagePreview>> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| map_pages_error(crate::PagesError::forbidden("Permission denied")))?;
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_pages_channel_enabled(ctx).await?;
        let tenant_id = query_tenant_id(ctx.data::<TenantContext>()?, Some(auth.tenant_id), None)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let bus = ctx.data::<TransactionalEventBus>()?;
        let preview = PageService::new(db.clone(), bus.clone())
            .with_builder_computations_host(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .saved_page_preview(tenant_id, &request_security_context(ctx), id, &locale)
            .await
            .map_err(map_pages_error)?;
        Ok(preview.map(|(page, document)| GqlSavedPagePreview {
            page: page.into(),
            document: document.to_string(),
        }))
    }

    /// Preview transient editor content with the page's assigned layout only.
    /// The caller needs source authority for the page, not catalog management.
    async fn preview_assigned_page_layout(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: String,
        document: String,
    ) -> Result<Option<String>> {
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| map_pages_error(crate::PagesError::forbidden("Permission denied")))?;
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_pages_channel_enabled(ctx).await?;
        let tenant_id = query_tenant_id(ctx.data::<TenantContext>()?, Some(auth.tenant_id), None)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let bus = ctx.data::<TransactionalEventBus>()?;
        let result = PageService::new(db.clone(), bus.clone())
            .with_builder_computations_host(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .preview_assigned_page_layout(
                tenant_id,
                &request_security_context(ctx),
                id,
                &locale,
                &document,
            )
            .await
            .map_err(map_pages_error)?;
        Ok(result.map(|document| document.to_string()))
    }

    /// Resolve a lost save acknowledgement without submitting a second write.
    /// A missing receipt means unknown, not "the request definitely failed".
    async fn page_document_save_receipt(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        idempotency_key: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPage>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(
            tenant,
            ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
            tenant_id,
        )?;
        PageService::new(db.clone(), event_bus.clone())
            .document_save_receipt(
                tenant_id,
                request_security_context(ctx),
                id,
                &idempotency_key,
            )
            .await
            .map(|result| result.map(Into::into))
            .map_err(map_pages_error)
    }

    async fn page_by_slug(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        slug: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPage>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_pages_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let security = request_security_context(ctx);
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(
            tenant,
            ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
            tenant_id,
        )?;
        let locale = resolve_graphql_locale(ctx, locale.as_deref());

        let service = PageService::new(db.clone(), event_bus.clone());
        let fallback = None;
        let page = if can_read_non_public_pages(&security) {
            service
                .get_by_slug_with_locale_fallback(tenant_id, security, &locale, &slug, fallback)
                .await
        } else {
            let channel_slug = public_channel_slug(ctx);
            let locales = publication_locales(ctx, Some(&locale))?;
            service
                .with_publication_locales(&locales)
                .get_public_by_slug_with_locale_fallback(
                    tenant_id,
                    security,
                    locales.requested(),
                    &slug,
                    Some(locales.default_locale()),
                    channel_slug.as_deref(),
                )
                .await
        }
        .map_err(|err| async_graphql::Error::new(err.to_string()))?;

        Ok(page.map(Into::into))
    }

    async fn pages(
        &self,
        ctx: &Context<'_>,
        filter: Option<ListGqlPagesFilter>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPageList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_public_pages_channel_enabled(ctx).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let security = request_security_context(ctx);
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(
            tenant,
            ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
            tenant_id,
        )?;

        let filter = filter.unwrap_or(ListGqlPagesFilter {
            has_unpublished_edits: None,
            locale: None,
            template: None,
            page: Some(1),
            per_page: Some(20),
        });

        if is_public_request(ctx) {
            let locales = publication_locales(ctx, filter.locale.as_deref())?;
            let locale = locales.requested().to_owned();
            return list_public_visible_pages(
                db,
                event_bus,
                tenant_id,
                crate::ListPagesFilter {
                    has_unpublished_edits: filter.has_unpublished_edits.unwrap_or(false),
                    status: Some(crate::PageStatus::Published),
                    template: filter.template,
                    locale: Some(locale),
                    page: filter.page.unwrap_or(1),
                    per_page: filter.per_page.unwrap_or(20),
                },
                &locales,
                public_channel_slug(ctx).as_deref(),
            )
            .await;
        }

        let requested_limit = filter.per_page;
        let locale = resolve_graphql_locale(ctx, filter.locale.as_deref());

        let service = PageService::new(db.clone(), event_bus.clone());
        let list_started_at = Instant::now();
        let (items, total) = service
            .list(
                tenant_id,
                security,
                crate::ListPagesFilter {
                    has_unpublished_edits: filter.has_unpublished_edits.unwrap_or(false),
                    status: None,
                    template: filter.template,
                    locale: Some(locale),
                    page: filter.page.unwrap_or(1),
                    per_page: filter.per_page.unwrap_or(20),
                },
            )
            .await
            .map_err(|err| async_graphql::Error::new(err.to_string()))?;
        metrics::record_read_path_query(
            "graphql",
            "pages.pages",
            "service_list",
            list_started_at.elapsed().as_secs_f64(),
            total,
        );
        let items = items.into_iter().map(Into::into).collect::<Vec<_>>();

        metrics::record_read_path_budget(
            "graphql",
            "pages.pages",
            requested_limit,
            normalize_page_list_size(requested_limit.unwrap_or(20)),
            items.len(),
        );

        Ok(GqlPageList { items, total })
    }

    /// Append-only body-revision journal metadata for one page locale, newest first.
    ///
    /// Editor state: the service rejects readers that may not read the document of the page
    /// (neither save nor publish authority over it).
    async fn page_body_revisions(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<GqlPageBodyRevision>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let security = request_security_context(ctx);
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(
            tenant,
            ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
            tenant_id,
        )?;

        PageService::new(db.clone(), event_bus.clone())
            .body_revision_history(tenant_id, security, id, &locale)
            .await
            .map(|revisions| revisions.into_iter().map(Into::into).collect())
            .map_err(|err| async_graphql::Error::new(err.to_string()))
    }

    /// Pages whose saved Fly documents or assigned layouts depend on a shared symbol.
    /// Includes transitive dependencies through other symbol definitions.
    async fn site_symbol_usage(
        &self,
        ctx: &Context<'_>,
        symbol_id: String,
        locale: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<Uuid>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let security = request_security_context(ctx);
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(
            tenant,
            ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
            tenant_id,
        )?;
        PageService::new(db.clone(), event_bus.clone())
            .site_symbol_usage(tenant_id, security, &locale, &symbol_id)
            .await
            .map_err(|err| async_graphql::Error::new(err.to_string()))
    }

    /// The same authoring dependency report with exact-locale page titles.
    async fn site_symbol_usage_pages(
        &self,
        ctx: &Context<'_>,
        symbol_id: String,
        locale: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<GqlSiteSymbolUsagePage>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let security = request_security_context(ctx);
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(
            tenant,
            ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
            tenant_id,
        )?;
        PageService::new(db.clone(), event_bus.clone())
            .site_symbol_usage_pages(tenant_id, security, &locale, &symbol_id)
            .await
            .map(|pages| {
                pages
                    .into_iter()
                    .map(|page| GqlSiteSymbolUsagePage {
                        id: page.id,
                        title: page.title,
                    })
                    .collect()
            })
            .map_err(map_pages_error)
    }

    /// Most recent scheduled publication job of one page, whatever its state.
    ///
    /// `null` means the page was never scheduled.
    async fn page_publish_schedule(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPagePublishSchedule>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let security = request_security_context(ctx);
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = query_tenant_id(
            tenant,
            ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
            tenant_id,
        )?;

        PageService::new(db.clone(), event_bus.clone())
            .page_publish_schedule(tenant_id, security, id)
            .await
            .map(|schedule| schedule.map(Into::into))
            .map_err(|err| async_graphql::Error::new(err.to_string()))
    }
}

/// Resolves `GqlPage.landing`: the published landing a visitor of the request channel gets.
///
/// Page status, channel visibility, the locale binding and artifact integrity are decided by
/// the artifact owner in one transaction; nothing is derived from the page body.
pub(super) async fn published_landing(
    ctx: &Context<'_>,
    page: &GqlPage,
) -> Result<Option<GqlPublishedLanding>> {
    let Some(locale) = page
        .effective_locale
        .as_deref()
        .or(page.requested_locale.as_deref())
    else {
        return Ok(None);
    };
    let db = ctx.data::<DatabaseConnection>()?;
    let tenant = ctx.data::<TenantContext>()?;
    let locales = publication_locales(ctx, Some(locale))?;
    if !locales.admits(locale) {
        return Ok(None);
    }
    PageBuilderArtifactService::new(db.clone())
        .with_publication_locales(Some(&locales))
        .with_cache(
            ctx.data_opt::<PagesGraphqlRuntimeData>()
                .and_then(PagesGraphqlRuntimeData::cache)
                .cloned(),
        )
        .load_public_bound_artifact_with_fallback(
            tenant.id,
            page.id,
            locale,
            Some(locales.default_locale()),
            public_channel_slug(ctx).as_deref(),
        )
        .await
        .map(|artifact| artifact.map(GqlPublishedLanding::from))
        .map_err(|err| async_graphql::Error::new(err.to_string()))
}

struct StorefrontAssignmentScope {
    tenant_id: Uuid,
    channel: Option<crate::ChannelHomepageSelection>,
}

async fn storefront_assignment_scope(
    ctx: &Context<'_>,
    section_modules: &[&str],
) -> Result<StorefrontAssignmentScope> {
    let modules = [MODULE_SLUG]
        .into_iter()
        .chain(section_modules.iter().copied())
        .collect::<Vec<_>>();
    require_modules_enabled(ctx, &modules).await?;
    let tenant = ctx.data::<TenantContext>()?;
    let tenant_id = query_tenant_id(
        tenant,
        ctx.data_opt::<AuthContext>().map(|auth| auth.tenant_id),
        None,
    )?;
    let request = ctx.data_opt::<RequestContext>();
    let channel_slug = public_channel_slug(ctx);
    if !tenant.is_active
        || tenant_id.is_nil()
        || request.is_some_and(|context| {
            context.tenant_id != tenant_id
                || context.channel_id.is_some_and(|id| id.is_nil())
                || context.channel_id.is_some() != channel_slug.is_some()
                || context.channel_slug.is_some() != channel_slug.is_some()
        })
    {
        return Err(map_pages_error(crate::PagesError::forbidden(
            "Invalid storefront Pages assignment scope",
        )));
    }
    let channels = pages_channel_availability(ctx);
    ensure_public_channel_identity(&channels, tenant_id, request).await?;
    let web_target = ctx
        .data_opt::<rustok_api::ChannelContext>()
        .filter(|channel| {
            channel.tenant_id == tenant_id
                && channel.is_active
                && Some(channel.id) == request.and_then(|request| request.channel_id)
                && Some(channel.slug.as_str()) == channel_slug.as_deref()
                && channel.target_type.as_deref() == Some("web_domain")
        })
        .and_then(|channel| channel.target_value.clone());
    let channel = request
        .and_then(|request| request.channel_id)
        .zip(channel_slug)
        .map(|(id, slug)| crate::ChannelHomepageSelection {
            id,
            slug,
            web_domain: web_target,
        });
    Ok(StorefrontAssignmentScope { tenant_id, channel })
}

fn publication_locales(
    ctx: &Context<'_>,
    requested: Option<&str>,
) -> Result<crate::PagePublicationLocales> {
    crate::PagePublicationLocales::from_request(
        ctx.data::<TenantContext>()?.id,
        ctx.data_opt::<RequestContext>(),
        ctx.data_opt::<rustok_api::ChannelContext>(),
        ctx.data_opt::<rustok_channel_ports::ChannelLocaleProjection>(),
        requested,
    )
    .map_err(map_pages_error)
}

fn assigned_landing_cache(ctx: &Context<'_>) -> Option<crate::PagesCacheReadRuntime> {
    ctx.data_opt::<PagesGraphqlRuntimeData>()
        .and_then(PagesGraphqlRuntimeData::cache)
        .cloned()
}

fn query_tenant_id(
    tenant: &TenantContext,
    authenticated_tenant: Option<Uuid>,
    requested: Option<Uuid>,
) -> Result<Uuid> {
    if authenticated_tenant.is_some_and(|authenticated_tenant| authenticated_tenant != tenant.id)
        || requested.is_some_and(|requested| requested != tenant.id)
    {
        return Err(async_graphql::Error::new(
            "Pages reads must use the current tenant",
        ));
    }
    Ok(tenant.id)
}

fn request_security_context(ctx: &Context<'_>) -> SecurityContext {
    ctx.data_opt::<AuthContext>()
        .map(|auth| {
            rustok_core::security_context_from_access_token(
                auth.user_id,
                &auth.grant_type,
                &auth.permissions,
            )
        })
        .unwrap_or_else(SecurityContext::public_read)
}

/// A request is a visitor request unless its principal authors pages.
///
/// Signing in does not make a reader an author: a customer token carries `pages:read` and
/// `pages:list`, exactly what an anonymous reader holds. Such a request gets the published
/// pages of its channel and nothing else, like an anonymous one.
fn is_public_request(ctx: &Context<'_>) -> bool {
    !can_read_non_public_pages(&request_security_context(ctx))
}

fn public_channel_slug(ctx: &Context<'_>) -> Option<String> {
    ctx.data_opt::<RequestContext>()
        .and_then(|request_context| request_context.channel_slug.clone())
        .map(|slug| slug.trim().to_ascii_lowercase())
        .filter(|slug| !slug.is_empty())
}

fn request_channel_label(request_context: &RequestContext) -> &str {
    request_context.channel_slug.as_deref().unwrap_or("current")
}

fn request_channel_resolution_source(request_context: &RequestContext) -> &str {
    request_context
        .channel_resolution_source
        .as_ref()
        .map(|source| source.as_str())
        .unwrap_or("unknown")
}

fn is_page_visible_for_request(
    channel_slugs: &[String],
    public_channel_slug: Option<&str>,
    is_author: bool,
) -> bool {
    is_author || is_page_visible_for_channel(channel_slugs, public_channel_slug)
}

async fn list_public_visible_pages(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    tenant_id: Uuid,
    filter: crate::ListPagesFilter,
    locales: &crate::PagePublicationLocales,
    public_channel_slug: Option<&str>,
) -> Result<GqlPageList> {
    let service = PageService::new(db.clone(), event_bus.clone()).with_publication_locales(locales);
    let (items, total) = service
        .list_public_visible_with_locale_fallback(
            tenant_id,
            filter,
            Some(locales.default_locale()),
            public_channel_slug,
        )
        .await
        .map_err(|err| async_graphql::Error::new(err.to_string()))?;
    let items = items.into_iter().map(Into::into).collect();

    Ok(GqlPageList { items, total })
}

fn pages_channel_availability(ctx: &Context<'_>) -> crate::PagesChannelAvailability {
    ctx.data_opt::<GraphqlRuntimeInputs>()
        .map(|inputs| crate::PagesChannelAvailability::from_host(inputs.host()))
        .unwrap_or_default()
}

async fn require_public_pages_channel_enabled(ctx: &Context<'_>) -> Result<()> {
    ensure_public_pages_channel_enabled(
        &pages_channel_availability(ctx),
        ctx.data::<TenantContext>()?.id,
        ctx.data_opt::<RequestContext>(),
        !is_public_request(ctx),
    )
    .await
}

async fn ensure_public_pages_channel_enabled(
    channels: &crate::PagesChannelAvailability,
    tenant_id: Uuid,
    request_context: Option<&RequestContext>,
    is_author: bool,
) -> Result<()> {
    if is_author {
        return Ok(());
    }
    ensure_public_channel_identity(channels, tenant_id, request_context).await
}

async fn ensure_public_channel_identity(
    channels: &crate::PagesChannelAvailability,
    tenant_id: Uuid,
    request_context: Option<&RequestContext>,
) -> Result<()> {
    let Some(request_context) = request_context else {
        return Ok(());
    };
    let enabled = channels
        .for_request(tenant_id, Some(request_context))
        .await
        .map_err(|error| {
            tracing::warn!(code = %error.code, "Pages GraphQL channel admission failed");
            async_graphql::Error::new("Pages channel availability is temporarily unavailable")
                .extend_with(|_, ext| ext.set("code", "INTERNAL_SERVER_ERROR"))
        })?;

    if enabled {
        return Ok(());
    }

    let channel_label = request_channel_label(request_context);
    let resolution_source = request_channel_resolution_source(request_context);
    Err(async_graphql::Error::new(format!(
        "Pages channel '{channel_label}' is unavailable (resolved via {resolution_source})"
    ))
    .extend_with(|_, ext| ext.set("code", "MODULE_NOT_ENABLED")))
}

#[cfg(test)]
mod tests {
    use super::{ensure_public_pages_channel_enabled, is_page_visible_for_request};
    use crate::services::page::is_page_visible_for_channel;
    use rustok_api::{RequestContext, context::ChannelResolutionSource};
    use rustok_channel::{ChannelService, CreateChannelInput, migrations};
    use rustok_test_utils::setup_test_db;
    use sea_orm::{ConnectionTrait, DatabaseConnection, Statement};
    use sea_orm_migration::SchemaManager;
    use uuid::Uuid;

    async fn setup_channel_db() -> DatabaseConnection {
        let db = setup_test_db().await;
        db.execute_raw(Statement::from_string(
            db.get_database_backend(),
            r#"
            CREATE TABLE tenants (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                slug TEXT NOT NULL UNIQUE,
                domain TEXT NULL UNIQUE,
                settings TEXT NOT NULL DEFAULT '{}',
                default_locale TEXT NOT NULL DEFAULT 'en',
                is_active BOOLEAN NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#,
        ))
        .await
        .expect("tenants table should exist for channel foreign keys");
        db.execute_unprepared(
            "CREATE TABLE oauth_apps (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL)",
        )
        .await
        .expect("OAuth apps table should exist for Channel migration dependencies");
        let manager = SchemaManager::new(&db);
        for migration in migrations::migrations().into_iter() {
            match migration.up(&manager).await {
                Ok(_) => {}
                Err(error)
                    if db.get_database_backend() == sea_orm::DatabaseBackend::Sqlite
                        && error.to_string().contains("require PostgreSQL") => {}
                Err(error) => panic!("channel migration should apply: {error:?}"),
            }
        }
        db
    }

    async fn seed_tenant(db: &DatabaseConnection, tenant_id: Uuid, slug: &str) {
        db.execute_raw(Statement::from_sql_and_values(
            db.get_database_backend(),
            "INSERT INTO tenants (id, name, slug, settings, default_locale, is_active, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [
                tenant_id.into(),
                format!("{slug} tenant").into(),
                slug.to_string().into(),
                "{}".to_string().into(),
                "en".to_string().into(),
                true.into(),
            ],
        ))
        .await
        .expect("tenant should be inserted");
    }

    fn channel_provider(db: &DatabaseConnection) -> crate::PagesChannelAvailability {
        let host = rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(
            rustok_channel::ports::in_process_active_selection_port(db.clone()),
        );
        crate::PagesChannelAvailability::from_host(&host)
    }

    fn request_context(tenant_id: Uuid, channel_id: Uuid, channel_slug: &str) -> RequestContext {
        RequestContext {
            tenant_id,
            user_id: None,
            channel_id: Some(channel_id),
            channel_slug: Some(channel_slug.to_string()),
            channel_resolution_source: Some(ChannelResolutionSource::Host),
            locale: "en".to_string(),
            correlation_id: "test-correlation-id".to_string(),
        }
    }

    #[tokio::test]
    async fn public_request_rejects_inactive_pages_channel() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-web").await;
        let service = ChannelService::new(db.clone());
        let channel = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "web".to_string(),
                name: "Web".to_string(),
                settings: None,
            })
            .await
            .expect("channel should be created");
        service
            .set_channel_active(tenant_id, channel.id, false)
            .await
            .unwrap();

        let result = ensure_public_pages_channel_enabled(
            &channel_provider(&db),
            tenant_id,
            Some(&request_context(tenant_id, channel.id, "web")),
            false,
        )
        .await;

        assert!(
            result.is_err(),
            "public read-path must require active channel"
        );
    }

    #[tokio::test]
    async fn page_author_bypasses_channel_module_gate() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-web").await;
        let service = ChannelService::new(db.clone());
        let channel = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "web".to_string(),
                name: "Web".to_string(),
                settings: None,
            })
            .await
            .expect("channel should be created");
        service
            .set_channel_active(tenant_id, channel.id, false)
            .await
            .unwrap();

        let result = ensure_public_pages_channel_enabled(
            &channel_provider(&db),
            tenant_id,
            Some(&request_context(tenant_id, channel.id, "web")),
            true,
        )
        .await;

        assert!(result.is_ok(), "page authoring flows must not be blocked");
    }

    #[tokio::test]
    async fn public_request_allows_channel_without_explicit_pages_binding() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-web").await;
        let service = ChannelService::new(db.clone());
        let channel = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "web".to_string(),
                name: "Web".to_string(),
                settings: None,
            })
            .await
            .expect("channel should be created");

        let result = ensure_public_pages_channel_enabled(
            &channel_provider(&db),
            tenant_id,
            Some(&request_context(tenant_id, channel.id, "web")),
            false,
        )
        .await;

        assert!(result.is_ok(), "active Channel needs no Pages binding");
        let stale = request_context(tenant_id, channel.id, "retired-slug");
        assert!(
            ensure_public_pages_channel_enabled(
                &channel_provider(&db),
                tenant_id,
                Some(&stale),
                false
            )
            .await
            .is_err()
        );
        let partial = RequestContext {
            channel_slug: None,
            ..stale
        };
        assert!(
            ensure_public_pages_channel_enabled(
                &channel_provider(&db),
                tenant_id,
                Some(&partial),
                false
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn public_channel_slug_is_only_used_for_unauthenticated_requests() {
        let request_context = RequestContext {
            tenant_id: Uuid::new_v4(),
            user_id: None,
            channel_id: Some(Uuid::new_v4()),
            channel_slug: Some(" Web ".to_string()),
            channel_resolution_source: Some(ChannelResolutionSource::Query),
            locale: "en".to_string(),
            correlation_id: "test-correlation-id".to_string(),
        };

        let unauthenticated = request_context
            .channel_slug
            .as_ref()
            .map(|slug| slug.trim().to_ascii_lowercase());
        let visible = is_page_visible_for_channel(&["web".to_string()], unauthenticated.as_deref());
        assert!(visible);
        assert!(is_page_visible_for_channel(&[], unauthenticated.as_deref()));
    }

    #[test]
    fn page_author_bypasses_page_channel_allowlist() {
        let channel_slugs = vec!["web".to_string()];

        assert!(is_page_visible_for_request(&channel_slugs, None, true));
        assert!(!is_page_visible_for_request(&channel_slugs, None, false));
    }

    #[tokio::test]
    async fn inactive_channel_error_reports_resolution_source() {
        let db = setup_channel_db().await;
        let tenant_id = Uuid::new_v4();
        seed_tenant(&db, tenant_id, "tenant-web").await;
        let service = ChannelService::new(db.clone());
        let channel = service
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: "web".to_string(),
                name: "Web".to_string(),
                settings: None,
            })
            .await
            .expect("channel should be created");
        service
            .set_channel_active(tenant_id, channel.id, false)
            .await
            .unwrap();

        let request_context = RequestContext {
            tenant_id,
            user_id: None,
            channel_id: Some(channel.id),
            channel_slug: Some("web".to_string()),
            channel_resolution_source: Some(ChannelResolutionSource::Host),
            locale: "en".to_string(),
            correlation_id: "test-correlation-id".to_string(),
        };

        let error = ensure_public_pages_channel_enabled(
            &channel_provider(&db),
            tenant_id,
            Some(&request_context),
            false,
        )
        .await
        .expect_err("inactive channel should be reported");

        assert!(
            error.message.contains("resolved via host"),
            "error must expose resolution source for diagnostics"
        );
    }
}
