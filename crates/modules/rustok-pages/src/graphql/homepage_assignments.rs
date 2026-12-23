//! Pages operator projection for the Channel-owned homepage assignments.
use async_graphql::{
    Context, ErrorExtensions, FieldError, InputObject, MaybeUndefined, Object, Result,
    SimpleObject, Value,
};
use rustok_api::{
    AuthContext, ChannelContext, Permission, PortActor, PortContext, RequestContext,
    SiteLocaleAdmission, TenantContext,
    graphql::{
        GraphQLError, GraphqlRuntimeInputs, require_module_enabled, require_modules_enabled,
    },
    has_any_effective_permission,
};
use rustok_channel::{
    ChannelError, ChannelService, ChannelTargetType,
    homepage_assignments::{ChannelHomepages, HomepageEdit, SECTIONS},
    homepage_web_routing::{
        DEFAULT_SHOP_SEGMENT, HomepageWebEdit, HomepageWebRouting, normalize_shop_segment,
    },
};
use rustok_channel_ports::{DEFAULT_BLOG_SEGMENT, DEFAULT_FORUM_SEGMENT};
use rustok_tenant::{TenantLocalePolicyPort, TenantService};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    PageBuilderArtifactService,
    services::page::{
        HomepagePageOptions, HomepagePageOptionsFilter, list_homepage_page_options,
        normalize_locale,
    },
};

#[derive(SimpleObject)]
pub struct HomepageChannel {
    id: Uuid,
    name: String,
    slug: String,
    targets: Vec<HomepageTarget>,
}

#[derive(SimpleObject)]
struct HomepageTarget {
    id: Uuid,
    target_type: String,
    label: String,
    is_web: bool,
    supports_pages: bool,
}

#[derive(SimpleObject)]
pub struct HomepageWorkspace {
    channel_id: Uuid,
    target_id: Option<Uuid>,
    revision: i32,
    locales: Vec<String>,
    sections: Vec<HomepageSection>,
    assignments: Vec<HomepageAssignment>,
}

#[derive(SimpleObject)]
struct HomepageSection {
    key: String,
}

#[derive(SimpleObject)]
struct HomepageAssignment {
    locale: String,
    section: String,
    page_id: Option<Uuid>,
    inherited_page_id: Option<Uuid>,
}

#[derive(InputObject)]
pub struct SetPagesHomepageAssignmentInput {
    channel_id: Uuid,
    target_id: Option<Uuid>,
    expected_revision: i32,
    locale: String,
    section: String,
    page_id: Option<Uuid>,
}

#[derive(SimpleObject)]
pub struct HomepageWebWorkspace {
    channel_id: Uuid,
    target_id: Option<Uuid>,
    revision: i32,
    can_edit_routing: bool,
    can_edit_shop_urls: bool,
    can_edit_blog_segment: bool,
    can_edit_forum_segment: bool,
    hide_locale_prefix: Option<bool>,
    inherited_hide_locale_prefix: bool,
    routes: Vec<HomepageWebRoute>,
}

#[derive(SimpleObject)]
struct HomepageWebRoute {
    locale: String,
    segment: Option<String>,
    inherited_segment: String,
    explicit_blog_segment: Option<String>,
    effective_blog_segment: String,
    explicit_forum_segment: Option<String>,
    effective_forum_segment: String,
}

#[derive(InputObject)]
pub struct SetPagesHomepageWebRoutingInput {
    channel_id: Uuid,
    target_id: Option<Uuid>,
    expected_revision: i32,
    locale: String,
    segment: MaybeUndefined<String>,
    blog_segment: Option<String>,
    forum_segment: Option<String>,
    hide_locale_prefix: Option<bool>,
}

#[derive(SimpleObject)]
pub struct StorefrontHomepageWebRoutes {
    default_blog_segment: String,
    default_forum_segment: String,
    routes: Vec<StorefrontHomepageWebLocaleRoute>,
}

#[derive(SimpleObject)]
struct StorefrontHomepageWebLocaleRoute {
    locale: String,
    blog_segment: Option<String>,
    forum_segment: Option<String>,
}

#[derive(Default)]
pub struct HomepageAssignmentsQuery;

#[Object]
impl HomepageAssignmentsQuery {
    /// Public index route projection; does not expose assignments or other target settings.
    async fn storefront_homepage_web_routes(
        &self,
        ctx: &Context<'_>,
    ) -> Result<StorefrontHomepageWebRoutes> {
        require_module_enabled(ctx, "pages").await?;
        let tenant = ctx.data::<TenantContext>()?;
        let request = ctx.data::<RequestContext>()?;
        if !tenant.is_active
            || tenant.id.is_nil()
            || request.tenant_id != tenant.id
            || ctx
                .data_opt::<AuthContext>()
                .is_some_and(|auth| auth.tenant_id != tenant.id)
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Section routes are unavailable",
            ));
        }
        let selected = match (request.channel_id, request.channel_slug.as_deref()) {
            (None, None) => None,
            (Some(id), Some(slug)) => Some(
                ctx.data_opt::<ChannelContext>()
                    .filter(|channel| {
                        channel.id == id
                            && channel.slug == slug
                            && channel.tenant_id == tenant.id
                            && channel.is_active
                    })
                    .ok_or_else(|| {
                        <FieldError as GraphQLError>::permission_denied(
                            "Section route channel is unavailable",
                        )
                    })?,
            ),
            _ => {
                return Err(<FieldError as GraphQLError>::permission_denied(
                    "Section route channel is unavailable",
                ));
            }
        };
        let host = ctx
            .data_opt::<GraphqlRuntimeInputs>()
            .map(GraphqlRuntimeInputs::host);
        let channels = host
            .map(crate::PagesChannelAvailability::from_host)
            .unwrap_or_default();
        let pages_available = public_web_module_enabled(ctx, &channels, request, "pages").await?;
        let blog_enabled = public_web_module_enabled(ctx, &channels, request, "blog").await?;
        let forum_enabled = public_web_module_enabled(ctx, &channels, request, "forum").await?;
        let locales: Vec<_> = ctx
            .data::<SiteLocaleAdmission>()?
            .enabled_locales()
            .map(str::to_owned)
            .collect();
        let routes = crate::storefront_section_routes::read_section_routes(
            host,
            tenant.id,
            &locales,
            if pages_available { selected } else { None },
            blog_enabled,
            forum_enabled,
        )
        .await
        .map_err(public_section_route_error)?;
        Ok(StorefrontHomepageWebRoutes {
            default_blog_segment: DEFAULT_BLOG_SEGMENT.to_owned(),
            default_forum_segment: DEFAULT_FORUM_SEGMENT.to_owned(),
            routes: routes
                .into_iter()
                .map(|row| StorefrontHomepageWebLocaleRoute {
                    locale: row.locale,
                    blog_segment: blog_enabled.then(|| {
                        row.blog_segment
                            .unwrap_or_else(|| DEFAULT_BLOG_SEGMENT.to_owned())
                    }),
                    forum_segment: forum_enabled.then(|| {
                        row.forum_segment
                            .unwrap_or_else(|| DEFAULT_FORUM_SEGMENT.to_owned())
                    }),
                })
                .collect(),
        })
    }

    async fn pages_homepage_channels(&self, ctx: &Context<'_>) -> Result<Vec<HomepageChannel>> {
        let (tenant_id, db) = authorize(ctx).await?;
        let service = ChannelService::new(db.clone());
        let channels = service
            .list_channel_options(tenant_id, false)
            .await
            .map_err(channel_error)?;
        let ids: Vec<_> = channels.iter().map(|item| item.id).collect();
        let mut targets = std::collections::HashMap::<Uuid, Vec<HomepageTarget>>::new();
        for target in service
            .homepage_targets(tenant_id, &ids)
            .await
            .map_err(channel_error)?
        {
            let is_web =
                ChannelTargetType::parse(&target.target_type) == Some(ChannelTargetType::WebDomain);
            targets
                .entry(target.channel_id)
                .or_default()
                .push(HomepageTarget {
                    id: target.id,
                    target_type: target.target_type,
                    label: target.value,
                    is_web,
                    supports_pages: is_web,
                });
        }
        Ok(channels
            .into_iter()
            .map(|channel| HomepageChannel {
                id: channel.id,
                name: channel.name,
                slug: channel.slug,
                targets: targets.remove(&channel.id).unwrap_or_default(),
            })
            .collect())
    }

    async fn pages_homepage_web_routing(
        &self,
        ctx: &Context<'_>,
        channel_id: Uuid,
        target_id: Option<Uuid>,
    ) -> Result<HomepageWebWorkspace> {
        let scope = web_workspace_scope(ctx, channel_id, target_id).await?;
        Ok(web_workspace(channel_id, target_id, scope))
    }

    /// Only released Pages landings eligible for this channel and exact language.
    async fn pages_homepage_page_options(
        &self,
        ctx: &Context<'_>,
        channel_id: Uuid,
        locale: String,
        search: Option<String>,
        offset: Option<i32>,
        include_page_ids: Option<Vec<Uuid>>,
    ) -> Result<HomepagePageOptions> {
        let (tenant_id, db) = authorize(ctx).await?;
        let service = ChannelService::new(db.clone());
        let channel = service
            .get_channel_for_tenant(tenant_id, channel_id)
            .await
            .map_err(channel_error)?;
        if !channel.is_active
            || !service
                .is_module_enabled_for_tenant(tenant_id, channel_id, "pages")
                .await
                .map_err(channel_error)?
        {
            return Err(<FieldError as GraphQLError>::not_found(
                "Pages is not available in this channel",
            ));
        }
        let locale = normalize_locale(&locale).map_err(super::map_pages_error)?;
        if !enabled_locales(db, tenant_id).await?.contains(&locale) {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Homepage language is unavailable",
            ));
        }
        list_homepage_page_options(
            db,
            HomepagePageOptionsFilter {
                tenant_id,
                channel_slug: &channel.slug,
                locale: &locale,
                search: search.as_deref(),
                offset: offset.unwrap_or_default(),
                include_ids: include_page_ids.as_deref().unwrap_or_default(),
            },
        )
        .await
        .map_err(super::map_pages_error)
    }

    async fn pages_homepage_workspace(
        &self,
        ctx: &Context<'_>,
        channel_id: Uuid,
        target_id: Option<Uuid>,
    ) -> Result<HomepageWorkspace> {
        let (tenant_id, db) = authorize(ctx).await?;
        let service = ChannelService::new(db.clone());
        let channel = service
            .get_channel_for_tenant(tenant_id, channel_id)
            .await
            .map_err(channel_error)?;
        if !channel.is_active {
            return Err(<FieldError as GraphQLError>::not_found(
                "Active channel not found",
            ));
        }
        require_known_target(&service, tenant_id, channel_id, target_id).await?;
        let locales = enabled_locales(db, tenant_id).await?;
        let sections = available_sections(ctx, &service, tenant_id, channel_id).await?;
        let profile =
            ChannelHomepages::from_channel_settings(&channel.settings).map_err(channel_error)?;
        Ok(workspace(channel_id, target_id, locales, sections, profile))
    }
}

#[derive(Default)]
pub struct HomepageAssignmentsMutation;

#[Object]
impl HomepageAssignmentsMutation {
    async fn set_pages_homepage_web_routing(
        &self,
        ctx: &Context<'_>,
        input: SetPagesHomepageWebRoutingInput,
    ) -> Result<HomepageWebWorkspace> {
        let mut scope = web_workspace_scope(ctx, input.channel_id, input.target_id).await?;
        if !scope.can_edit_routing {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Web routing changes also require Channel settings authority",
            ));
        }
        if (input.blog_segment.is_some() && !scope.can_edit_blog_segment)
            || (input.forum_segment.is_some() && !scope.can_edit_forum_segment)
        {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "This section is not available for Web routing",
            ));
        }
        let segment = match input.segment {
            MaybeUndefined::Undefined => None,
            MaybeUndefined::Null => Some(String::new()),
            MaybeUndefined::Value(value) => Some(value),
        };
        let (tenant_id, db) = authorize(ctx).await?;
        scope.profile = ChannelService::new(db.clone())
            .set_homepage_web_routing(
                tenant_id,
                input.channel_id,
                HomepageWebEdit {
                    target_id: input.target_id,
                    expected_revision: input.expected_revision,
                    locale: input.locale,
                    segment: if scope.can_edit_shop_urls {
                        segment
                    } else {
                        None
                    },
                    blog_segment: input.blog_segment,
                    forum_segment: input.forum_segment,
                    hide_locale_prefix: input.hide_locale_prefix,
                    site_locales: scope.locales.clone(),
                },
            )
            .await
            .map_err(|error| match error {
                ChannelError::Validation(message) => {
                    <FieldError as GraphQLError>::bad_user_input(&message)
                }
                other => channel_error(other),
            })?;
        Ok(web_workspace(input.channel_id, input.target_id, scope))
    }

    async fn set_pages_homepage_assignment(
        &self,
        ctx: &Context<'_>,
        input: SetPagesHomepageAssignmentInput,
    ) -> Result<HomepageWorkspace> {
        let (tenant_id, db) = authorize(ctx).await?;
        let locale = normalize_locale(&input.locale).map_err(super::map_pages_error)?;
        let service = ChannelService::new(db.clone());
        let channel = service
            .get_channel_for_tenant(tenant_id, input.channel_id)
            .await
            .map_err(channel_error)?;
        if !channel.is_active {
            return Err(<FieldError as GraphQLError>::not_found(
                "Active channel not found",
            ));
        }
        let locales = enabled_locales(db, tenant_id).await?;
        let sections = available_sections(ctx, &service, tenant_id, input.channel_id).await?;
        if !locales.contains(&locale)
            || !sections.iter().any(|section| section.key == input.section)
        {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "Homepage language or section is unavailable",
            ));
        }
        // Require an actual public publication visible to this channel, in
        // the chosen language. Publishing is a separate owner operation.
        if let Some(page_id) = input.page_id {
            let landing = PageBuilderArtifactService::new(db.clone())
                .load_public_bound_artifact_with_fallback(
                    tenant_id,
                    page_id,
                    &locale,
                    None,
                    Some(&channel.slug),
                )
                .await
                .map_err(super::map_pages_error)?;
            let Some(landing) = landing.filter(|landing| landing.locale == locale) else {
                return Err(<FieldError as GraphQLError>::bad_user_input(
                    "Select a page published in this language and visible in this channel",
                ));
            };
            validate_forum_assignment(&input.section, &landing.body_html)?;
        }
        let profile = service
            .set_homepage_assignment(
                tenant_id,
                input.channel_id,
                HomepageEdit {
                    target_id: input.target_id,
                    expected_revision: input.expected_revision,
                    locale,
                    section: input.section,
                    page_id: input.page_id,
                },
            )
            .await
            .map_err(channel_error)?;
        Ok(workspace(
            input.channel_id,
            input.target_id,
            locales,
            sections,
            profile,
        ))
    }
}

struct WebWorkspaceScope {
    profile: ChannelHomepages,
    locales: Vec<String>,
    global_hide_locale_prefix: bool,
    can_edit_routing: bool,
    can_edit_shop_urls: bool,
    can_edit_blog_segment: bool,
    can_edit_forum_segment: bool,
}

async fn web_workspace_scope(
    ctx: &Context<'_>,
    channel_id: Uuid,
    target_id: Option<Uuid>,
) -> Result<WebWorkspaceScope> {
    let (tenant_id, db) = authorize(ctx).await?;
    let service = ChannelService::new(db.clone());
    let channel = service
        .get_channel_for_tenant(tenant_id, channel_id)
        .await
        .map_err(channel_error)?;
    let targets = service
        .homepage_targets(tenant_id, &[channel_id])
        .await
        .map_err(channel_error)?;
    if !channel.is_active
        || !targets.iter().any(|target| {
            target_id.is_none_or(|id| id == target.id)
                && ChannelTargetType::parse(&target.target_type)
                    == Some(ChannelTargetType::WebDomain)
        })
    {
        return Err(<FieldError as GraphQLError>::not_found(
            "Active Web routing target not found",
        ));
    }
    let auth = ctx.data::<AuthContext>()?;
    let can_edit_routing = has_any_effective_permission(
        &auth.permissions,
        &[Permission::SETTINGS_MANAGE, Permission::MODULES_MANAGE],
    );
    let pages_enabled =
        web_module_enabled(ctx, &service, tenant_id, Some(channel_id), &["pages"]).await?;
    let shop_enabled = pages_enabled
        && web_module_enabled(
            ctx,
            &service,
            tenant_id,
            Some(channel_id),
            &["commerce", "product"],
        )
        .await?;
    let blog_enabled = pages_enabled
        && web_module_enabled(ctx, &service, tenant_id, Some(channel_id), &["blog"]).await?;
    let forum_enabled = pages_enabled
        && web_module_enabled(ctx, &service, tenant_id, Some(channel_id), &["forum"]).await?;
    let global_hide_locale_prefix = TenantService::new(db.clone())
        .find_tenant_module(tenant_id, "channel")
        .await
        .map_err(|_| {
            <FieldError as GraphQLError>::internal_error("Channel URL defaults are unavailable")
        })?
        .filter(|record| record.enabled != Some(false))
        .is_some_and(|record| rustok_api::request::hide_storefront_locale_prefix(&record.settings));
    Ok(WebWorkspaceScope {
        profile: ChannelHomepages::from_channel_settings(&channel.settings)
            .map_err(channel_error)?,
        locales: enabled_locales(db, tenant_id).await?,
        global_hide_locale_prefix,
        can_edit_routing,
        can_edit_shop_urls: can_edit_routing && shop_enabled,
        can_edit_blog_segment: can_edit_routing && blog_enabled,
        can_edit_forum_segment: can_edit_routing && forum_enabled,
    })
}

fn web_workspace(
    channel_id: Uuid,
    target_id: Option<Uuid>,
    scope: WebWorkspaceScope,
) -> HomepageWebWorkspace {
    let explicit = scope.profile.explicit_web_routing(target_id);
    let inherited = target_id.map(|_| &scope.profile.web);
    let effective: HomepageWebRouting = scope.profile.effective_web_routing(target_id);
    let routes = scope
        .locales
        .iter()
        .map(|locale| {
            let segment = explicit
                .and_then(|routing| routing.shop_segments.get(locale))
                .cloned();
            let inherited_segment = inherited
                .and_then(|routing| routing.shop_segments.get(locale))
                .and_then(|segment| normalize_shop_segment(segment, &scope.locales))
                .unwrap_or_else(|| DEFAULT_SHOP_SEGMENT.to_owned());
            HomepageWebRoute {
                locale: locale.clone(),
                segment,
                inherited_segment,
                explicit_blog_segment: scope
                    .can_edit_blog_segment
                    .then(|| {
                        explicit
                            .and_then(|routing| routing.blog_segments.get(locale))
                            .cloned()
                    })
                    .flatten(),
                effective_blog_segment: if scope.can_edit_blog_segment {
                    effective.blog_segment(locale, &scope.locales)
                } else {
                    DEFAULT_BLOG_SEGMENT.to_owned()
                },
                explicit_forum_segment: scope
                    .can_edit_forum_segment
                    .then(|| {
                        explicit
                            .and_then(|routing| routing.forum_segments.get(locale))
                            .cloned()
                    })
                    .flatten(),
                effective_forum_segment: if scope.can_edit_forum_segment {
                    effective.forum_segment(locale, &scope.locales)
                } else {
                    DEFAULT_FORUM_SEGMENT.to_owned()
                },
            }
        })
        .collect();
    HomepageWebWorkspace {
        channel_id,
        target_id,
        revision: scope.profile.revision,
        can_edit_routing: scope.can_edit_routing,
        can_edit_shop_urls: scope.can_edit_shop_urls,
        can_edit_blog_segment: scope.can_edit_blog_segment,
        can_edit_forum_segment: scope.can_edit_forum_segment,
        hide_locale_prefix: explicit.and_then(|routing| routing.hide_locale_prefix),
        inherited_hide_locale_prefix: inherited
            .and_then(|routing| routing.hide_locale_prefix)
            .unwrap_or(scope.global_hide_locale_prefix),
        routes,
    }
}

fn public_section_route_error(error: rustok_api::PortError) -> FieldError {
    if error.kind == rustok_api::PortErrorKind::NotFound {
        <FieldError as GraphQLError>::not_found("Active channel or target not found")
    } else {
        <FieldError as GraphQLError>::internal_error("Channel section routes are unavailable")
    }
}

async fn public_web_module_enabled(
    ctx: &Context<'_>,
    channels: &crate::PagesChannelAvailability,
    request: &RequestContext,
    module: &str,
) -> Result<bool> {
    if !web_modules_configured(ctx, &[module]).await? {
        return Ok(false);
    }
    channels
        .for_request(request.tenant_id, Some(request), module)
        .await
        .map_err(public_section_route_error)
}

async fn web_modules_configured(ctx: &Context<'_>, modules: &[&str]) -> Result<bool> {
    match require_modules_enabled(ctx, modules).await {
        Ok(()) => {}
        Err(error)
            if matches!(
                error.extensions.as_ref().and_then(|extensions| extensions.get("code")),
                Some(Value::String(code)) if code == "MODULE_NOT_ENABLED"
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error),
    }
    Ok(true)
}

async fn web_module_enabled(
    ctx: &Context<'_>,
    service: &ChannelService,
    tenant_id: Uuid,
    channel_id: Option<Uuid>,
    modules: &[&str],
) -> Result<bool> {
    if !web_modules_configured(ctx, modules).await? {
        return Ok(false);
    }
    if let Some(channel_id) = channel_id {
        for module in modules {
            if !service
                .is_module_enabled_for_tenant(tenant_id, channel_id, module)
                .await
                .map_err(channel_error)?
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

async fn authorize<'a>(ctx: &'a Context<'_>) -> Result<(Uuid, &'a DatabaseConnection)> {
    require_module_enabled(ctx, "pages").await?;
    let tenant = ctx.data::<TenantContext>()?;
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    if !tenant.is_active
        || tenant.id.is_nil()
        || tenant.id != auth.tenant_id
        || !has_any_effective_permission(&auth.permissions, &[Permission::PAGES_MANAGE])
    {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Homepage assignments require pages:manage",
        ));
    }
    Ok((tenant.id, ctx.data::<DatabaseConnection>()?))
}

async fn enabled_locales(db: &DatabaseConnection, tenant_id: Uuid) -> Result<Vec<String>> {
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("pages.homepages"),
        rustok_api::PLATFORM_FALLBACK_LOCALE,
        format!("pages-homepages:{tenant_id}"),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    let policy = TenantService::new(db.clone())
        .read_locale_policy(context)
        .await
        .map_err(|_| {
            <FieldError as GraphQLError>::internal_error("Enabled site languages are unavailable")
        })?;
    Ok(policy
        .locales
        .into_iter()
        .filter(|row| row.is_enabled)
        .map(|row| row.locale.into_inner())
        .collect())
}

async fn require_known_target(
    service: &ChannelService,
    tenant_id: Uuid,
    channel_id: Uuid,
    target_id: Option<Uuid>,
) -> Result<()> {
    if let Some(target_id) = target_id {
        let targets = service
            .homepage_targets(tenant_id, &[channel_id])
            .await
            .map_err(channel_error)?;
        if !targets.iter().any(|target| target.id == target_id) {
            return Err(<FieldError as GraphQLError>::not_found(
                "Channel target not found",
            ));
        }
    }
    Ok(())
}

async fn available_sections(
    ctx: &Context<'_>,
    service: &ChannelService,
    tenant_id: Uuid,
    channel_id: Uuid,
) -> Result<Vec<HomepageSection>> {
    if !service
        .is_module_enabled_for_tenant(tenant_id, channel_id, "pages")
        .await
        .map_err(channel_error)?
    {
        return Ok(Vec::new());
    }
    let mut sections = Vec::new();
    for (key, modules) in [
        ("site", &[][..]),
        ("shop", &["commerce", "product"][..]),
        ("blog", &["blog"][..]),
        ("forum", &["forum"][..]),
        ("forum_category", &["forum"][..]),
        ("forum_topic", &["forum"][..]),
        ("category", &["commerce", "product"][..]),
    ] {
        if !modules.is_empty() && require_modules_enabled(ctx, modules).await.is_err() {
            continue;
        }
        let mut allowed = true;
        for module in modules {
            if !service
                .is_module_enabled_for_tenant(tenant_id, channel_id, module)
                .await
                .map_err(channel_error)?
            {
                allowed = false;
                break;
            }
        }
        if allowed && SECTIONS.contains(&key) {
            sections.push(HomepageSection {
                key: key.to_owned(),
            });
        }
    }
    Ok(sections)
}

fn workspace(
    channel_id: Uuid,
    target_id: Option<Uuid>,
    locales: Vec<String>,
    sections: Vec<HomepageSection>,
    profile: ChannelHomepages,
) -> HomepageWorkspace {
    let mut assignments = Vec::new();
    for locale in &locales {
        for section in &sections {
            let (page_id, inherited_page_id) = match target_id {
                Some(id) => (
                    profile.explicit(Some(id), locale, &section.key),
                    profile.effective(None, locale, &section.key),
                ),
                None => (profile.effective(None, locale, &section.key), None),
            };
            assignments.push(HomepageAssignment {
                locale: locale.clone(),
                section: section.key.clone(),
                page_id,
                inherited_page_id,
            });
        }
    }
    HomepageWorkspace {
        channel_id,
        target_id,
        revision: profile.revision,
        locales,
        sections,
        assignments,
    }
}

fn validate_forum_assignment(section: &str, body_html: &str) -> Result<()> {
    use crate::services::StorefrontSection;

    let section = match section {
        "forum" => StorefrontSection::Forum,
        "forum_category" => StorefrontSection::ForumCategory,
        "forum_topic" => StorefrontSection::ForumTopic,
        _ => return Ok(()),
    };
    section.validate_layout(body_html).map_err(|issue| {
        async_graphql::Error::new(format!("Forum layout is invalid: {issue}")).extend_with(
            |_, extensions| {
                extensions.set("code", "PAGES_FORUM_LAYOUT_INVALID");
                extensions.set("outcome", "rejected");
                extensions.set("retryable", false);
            },
        )
    })
}

fn channel_error(error: ChannelError) -> async_graphql::Error {
    match error {
        ChannelError::NotFound(_) | ChannelError::InactiveChannel(_) => {
            <FieldError as GraphQLError>::not_found("Active channel or target not found")
        }
        ChannelError::Conflict(_) => <FieldError as GraphQLError>::bad_user_input(
            "Homepage assignments changed. Reload before saving.",
        ),
        ChannelError::Validation(_) => {
            <FieldError as GraphQLError>::bad_user_input("This homepage assignment is not allowed")
        }
        _ => <FieldError as GraphQLError>::internal_error(
            "Channel homepage assignments are unavailable",
        ),
    }
}

#[cfg(test)]
mod forum_assignment_tests {
    use super::*;

    #[test]
    fn only_forum_assignments_validate_route_specific_published_markers() {
        let replies = r#"<div data-rustok-forum-workspace="replies-v1"></div>"#;
        assert!(validate_forum_assignment("forum_topic", replies).is_ok());
        assert!(validate_forum_assignment("forum", replies).is_err());
        assert!(validate_forum_assignment("forum_category", replies).is_err());
        assert!(validate_forum_assignment("blog", replies).is_ok());
        let duplicate = format!("{replies}{replies}");
        assert!(validate_forum_assignment("forum_topic", &duplicate).is_err());
        assert!(
            validate_forum_assignment(
                "forum_topic",
                r#"<div data-rustok-forum-workspace="tags-v1">occupied</div>"#,
            )
            .is_err()
        );
        assert!(validate_forum_assignment("forum", "<h1>Decoration</h1>").is_ok());
    }
}

#[cfg(test)]
mod storefront_routes_tests {
    use super::*;
    use async_graphql::{EmptyMutation, EmptySubscription, Schema, value};
    use rustok_api::{
        ChannelResolutionSource, HostRuntimeContext, ModuleEffectivePolicyDecisionView,
        ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, PortError,
        module_policy::{
            ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
            SharedModuleEffectivePolicyReader,
        },
    };
    use rustok_channel_ports::{
        CHANNEL_SECTION_ROUTES_READ_CLAIM, ChannelPublicModuleReadPort, ChannelSectionAliases,
        ChannelSectionRoutesReadPort, ReadChannelPublicModule,
    };
    use std::sync::Arc;

    struct EffectivePolicy;
    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for EffectivePolicy {
        async fn resolve(
            &self,
            _: Uuid,
        ) -> std::result::Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError>
        {
            Ok(ModuleEffectivePolicyView {
                policy_revision: "test".into(),
                decisions: ["pages", "blog", "forum"]
                    .into_iter()
                    .map(|slug| ModuleEffectivePolicyDecisionView {
                        module_slug: slug.into(),
                        enabled: true,
                        selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                        policy_revision: "test".into(),
                        denial_reasons: vec![],
                    })
                    .collect(),
            })
        }
    }

    struct ChannelProvider;
    #[async_trait::async_trait]
    impl ChannelPublicModuleReadPort for ChannelProvider {
        async fn is_public_module_available(
            &self,
            _: PortContext,
            request: ReadChannelPublicModule,
        ) -> std::result::Result<bool, PortError> {
            Ok(request.module_slug != "forum")
        }
    }
    #[async_trait::async_trait]
    impl ChannelSectionRoutesReadPort for ChannelProvider {
        async fn read_section_aliases(
            &self,
            context: PortContext,
            selected: &ChannelContext,
            locales: &[String],
        ) -> std::result::Result<Vec<ChannelSectionAliases>, PortError> {
            assert_eq!(context.tenant_id, selected.tenant_id.to_string());
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_SECTION_ROUTES_READ_CLAIM)
            );
            assert_eq!(locales, ["en", "ru"]);
            Ok(locales
                .iter()
                .map(|locale| ChannelSectionAliases {
                    locale: locale.clone(),
                    blog_segment: (locale == "en").then(|| "stories".into()),
                    forum_segment: Some("private-forum-route".into()),
                })
                .collect())
        }
    }

    #[tokio::test]
    async fn storefront_section_routes_use_host_ports_without_channel_tables() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let admission: Arc<dyn ChannelPublicModuleReadPort> = Arc::new(ChannelProvider);
        let routes: Arc<dyn ChannelSectionRoutesReadPort> = Arc::new(ChannelProvider);
        let host = HostRuntimeContext::new(db)
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(EffectivePolicy)))
            .with_shared_value(admission)
            .with_shared_value(routes);
        let schema = Schema::build(HomepageAssignmentsQuery, EmptyMutation, EmptySubscription)
            .data(GraphqlRuntimeInputs::new(host))
            .data(TenantContext {
                id: tenant,
                name: "Tenant".into(),
                slug: "tenant".into(),
                domain: None,
                settings: serde_json::Value::Null,
                default_locale: "en".into(),
                is_active: true,
            })
            .data(RequestContext {
                tenant_id: tenant,
                user_id: None,
                channel_id: Some(id),
                channel_slug: Some("web".into()),
                channel_resolution_source: Some(ChannelResolutionSource::Host),
                locale: "en".into(),
                correlation_id: "routes-test".into(),
            })
            .data(ChannelContext {
                id,
                tenant_id: tenant,
                slug: "web".into(),
                name: "Web".into(),
                is_active: true,
                status: "active".into(),
                target_type: Some("web_domain".into()),
                target_value: Some("store.example.test".into()),
                settings: serde_json::Value::Null,
                resolution_source: ChannelResolutionSource::Host,
                resolution_trace: Vec::new(),
            })
            .data(SiteLocaleAdmission::new(["en", "ru"], "en".into()))
            .finish();
        let result = schema
            .execute(
                "{ storefrontHomepageWebRoutes { routes { locale blogSegment forumSegment } } }",
            )
            .await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(
            result.data,
            value!({
                "storefrontHomepageWebRoutes": { "routes": [
                    { "locale": "en", "blogSegment": "stories", "forumSegment": null },
                    { "locale": "ru", "blogSegment": "blog", "forumSegment": null }
                ]}
            })
        );
    }
}
