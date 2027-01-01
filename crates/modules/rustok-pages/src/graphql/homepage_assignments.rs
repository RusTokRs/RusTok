//! Pages operator projection for the Channel-owned homepage assignments.
use async_graphql::{
    Context, ErrorExtensions, FieldError, InputObject, MaybeUndefined, Object, Result,
    SimpleObject, Value,
};
use rustok_api::{
    AuthContext, ChannelContext, HostRuntimeContext, Permission, PortActor, PortContext,
    RequestContext, SiteLocaleAdmission, TenantContext,
    graphql::{
        GraphQLError, GraphqlRuntimeInputs, require_module_enabled, require_modules_enabled,
    },
    has_any_effective_permission,
};
use rustok_channel_ports::{
    ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM,
    CHANNEL_HOMEPAGE_SECTIONS as SECTIONS, CHANNEL_LOCALE_POLICY_READ_CLAIM,
    ChannelHomepageCommand, ChannelHomepageCommandAdmission, ChannelHomepageCommandResult,
    ChannelHomepageWebWorkspaceReadRequest, ChannelHomepageWebWorkspaceSnapshot,
    ChannelHomepageWorkspaceReadRequest, ChannelLocaleProjection, ChannelSelection,
    DEFAULT_BLOG_SEGMENT, DEFAULT_FORUM_SEGMENT, SharedChannelLocalePolicyPort,
    resolve_verified_active_selection,
};
use sea_orm::DatabaseConnection;
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

use crate::{
    PageBuilderArtifactService,
    services::page::{
        HomepagePageOptions, HomepagePageOptionsFilter, list_homepage_page_options,
        normalize_locale, read_homepage_module_settings, selected_module_settings,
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
    idempotency_key: Option<Uuid>,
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
    idempotency_key: Option<Uuid>,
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
        if !channels
            .for_request(tenant.id, Some(request))
            .await
            .map_err(public_section_route_error)?
        {
            return Err(<FieldError as GraphQLError>::not_found(
                "Active channel not found",
            ));
        }
        let blog_enabled = web_modules_configured(ctx, &["blog"]).await?;
        let forum_enabled = web_modules_configured(ctx, &["forum"]).await?;
        let locales: Vec<_> = ctx
            .data::<SiteLocaleAdmission>()?
            .enabled_locales()
            .map(str::to_owned)
            .collect();
        let routes = crate::storefront_section_routes::read_section_routes(
            host,
            tenant.id,
            &locales,
            selected,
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
        authorize(ctx).await?;
        let directory = super::homepage_admin_read::directory(ctx).await?;
        Ok(directory
            .channels
            .into_iter()
            .map(|channel| HomepageChannel {
                id: channel.id,
                name: channel.name,
                slug: channel.slug,
                targets: channel
                    .targets
                    .into_iter()
                    .map(|target| {
                        let is_web = target.is_web();
                        HomepageTarget {
                            id: target.id,
                            target_type: target.target_type,
                            label: target.label,
                            is_web,
                            supports_pages: is_web,
                        }
                    })
                    .collect(),
            })
            .collect())
    }

    async fn pages_homepage_web_routing(
        &self,
        ctx: &Context<'_>,
        channel_id: Uuid,
        target_id: Option<Uuid>,
    ) -> Result<HomepageWebWorkspace> {
        let (tenant_id, _) = authorize(ctx).await?;
        let scope = web_workspace_scope(ctx, tenant_id, channel_id).await?;
        let snapshot = super::homepage_admin_read::web_workspace(
            ctx,
            ChannelHomepageWebWorkspaceReadRequest {
                channel_id,
                target_id,
                locales: scope.locales.clone(),
            },
        )
        .await?;
        Ok(web_workspace(snapshot, scope))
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
        let host = ctx
            .data_opt::<GraphqlRuntimeInputs>()
            .map(GraphqlRuntimeInputs::host);
        let channel = read_page_options_channel(host, tenant_id, channel_id).await?;
        let locale = normalize_locale(&locale).map_err(super::map_pages_error)?;
        if !enabled_locales(ctx, tenant_id, channel_id, Some(&channel.slug))
            .await?
            .locales
            .contains(&locale)
        {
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
        let (tenant_id, _) = authorize(ctx).await?;
        let locales = enabled_locales(ctx, tenant_id, channel_id, None)
            .await?
            .locales;
        let sections = available_sections(ctx).await?;
        let snapshot = super::homepage_admin_read::workspace(
            ctx,
            ChannelHomepageWorkspaceReadRequest {
                channel_id,
                target_id,
                locales: locales.clone(),
                sections: sections.iter().map(|section| section.key.clone()).collect(),
            },
        )
        .await?;
        Ok(HomepageWorkspace {
            channel_id,
            target_id,
            revision: snapshot.revision,
            locales,
            sections,
            assignments: snapshot
                .assignments
                .into_iter()
                .map(|row| HomepageAssignment {
                    locale: row.locale,
                    section: row.section,
                    page_id: row.page_id,
                    inherited_page_id: row.inherited_page_id,
                })
                .collect(),
        })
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
        let (tenant_id, _) = authorize(ctx).await?;
        let auth = ctx.data::<AuthContext>()?;
        if !has_any_effective_permission(
            &auth.permissions,
            &[Permission::SETTINGS_MANAGE, Permission::MODULES_MANAGE],
        ) {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Web routing changes also require Channel settings authority",
            ));
        }
        let locale = normalize_locale(&input.locale).map_err(super::map_pages_error)?;
        let command = ChannelHomepageCommand::WebRouting {
            channel_id: input.channel_id,
            target_id: input.target_id,
            expected_revision: input.expected_revision,
            locale,
            segment: match input.segment {
                MaybeUndefined::Undefined => None,
                MaybeUndefined::Null => Some(String::new()),
                MaybeUndefined::Value(value) => Some(value),
            },
            blog_segment: input.blog_segment,
            forum_segment: input.forum_segment,
            hide_locale_prefix: input.hide_locale_prefix,
        };
        let selected = super::homepage_admin_write::SelectedHomepageCommand::from_context(
            ctx,
            input.idempotency_key,
        )?;
        let (result, presentation) = if let Some(result) = selected.observe(&command).await? {
            (result, None)
        } else {
            let fresh = async {
                let scope = web_workspace_scope(ctx, tenant_id, input.channel_id).await?;
                let (blog_segment, forum_segment) = match &command {
                    ChannelHomepageCommand::WebRouting {
                        blog_segment,
                        forum_segment,
                        ..
                    } => (blog_segment, forum_segment),
                    _ => {
                        return Err(<FieldError as GraphQLError>::internal_error(
                            "Invalid homepage command",
                        ));
                    }
                };
                if (blog_segment.is_some() && !scope.can_edit_blog_segment)
                    || (forum_segment.is_some() && !scope.can_edit_forum_segment)
                {
                    return Err(<FieldError as GraphQLError>::permission_denied(
                        "This section is not available for Web routing",
                    ));
                }
                let result = selected
                    .execute(
                        &command,
                        ChannelHomepageCommandAdmission::WebRouting {
                            locale_policy_revision: scope.locale_policy_revision.ok_or_else(
                                || {
                                    <FieldError as GraphQLError>::internal_error(
                                        "Channel locale evidence is unavailable",
                                    )
                                },
                            )?,
                            locales: scope.locales.clone(),
                            can_edit_shop_urls: scope.can_edit_shop_urls,
                            can_edit_blog_segment: scope.can_edit_blog_segment,
                            can_edit_forum_segment: scope.can_edit_forum_segment,
                        },
                    )
                    .await?;
                Ok::<_, FieldError>((result, Some(scope)))
            }
            .await;
            match fresh {
                Ok(result) => result,
                Err(error) => (selected.observe(&command).await?.ok_or(error)?, None),
            }
        };
        let ChannelHomepageCommandResult::WebRouting {
            scope, snapshot, ..
        } = result
        else {
            return Err(<FieldError as GraphQLError>::internal_error(
                "Invalid Channel homepage command receipt",
            ));
        };
        // Historical route rows keep their admitted locale cohort. Presentation
        // flags and global defaults are current authority. Fresh success needs
        // no second read after the owner's commit.
        let scope = match presentation {
            Some(scope) => scope,
            None => web_workspace_scope_for_locales(ctx, tenant_id, scope.locales).await?,
        };
        Ok(web_workspace(snapshot, scope))
    }

    async fn set_pages_homepage_assignment(
        &self,
        ctx: &Context<'_>,
        input: SetPagesHomepageAssignmentInput,
    ) -> Result<HomepageWorkspace> {
        let (tenant_id, db) = authorize(ctx).await?;
        let locale = normalize_locale(&input.locale).map_err(super::map_pages_error)?;
        let command = ChannelHomepageCommand::Assign {
            channel_id: input.channel_id,
            target_id: input.target_id,
            expected_revision: input.expected_revision,
            locale: locale.clone(),
            section: input.section.clone(),
            page_id: input.page_id,
        };
        let selected = super::homepage_admin_write::SelectedHomepageCommand::from_context(
            ctx,
            input.idempotency_key,
        )?;
        let result = if let Some(result) = selected.observe(&command).await? {
            result
        } else {
            let fresh = async {
                let host = ctx
                    .data_opt::<GraphqlRuntimeInputs>()
                    .map(GraphqlRuntimeInputs::host);
                let channel = read_page_options_channel(host, tenant_id, input.channel_id).await?;
                let observed =
                    enabled_locales(ctx, tenant_id, input.channel_id, Some(&channel.slug)).await?;
                let locales = observed.locales;
                let sections = available_sections(ctx).await?;
                if !locales.contains(&locale)
                    || !sections.iter().any(|section| section.key == input.section)
                {
                    return Err(<FieldError as GraphQLError>::bad_user_input(
                        "Homepage language or section is unavailable",
                    ));
                }
                // Pages alone admits the actual public landing for a fresh
                // assignment. Exact completed replay precedes this live read.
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
                selected
                    .execute(
                        &command,
                        ChannelHomepageCommandAdmission::Assign {
                            locale_policy_revision: observed.revision,
                            locales,
                            sections: sections.into_iter().map(|section| section.key).collect(),
                        },
                    )
                    .await
            }
            .await;
            // Another exact attempt can complete while live admission is
            // running. Reconcile only the same receipt, never rerun a write.
            match fresh {
                Ok(result) => result,
                Err(error) => selected.observe(&command).await?.ok_or(error)?,
            }
        };
        let ChannelHomepageCommandResult::Assign { scope, snapshot } = result else {
            return Err(<FieldError as GraphQLError>::internal_error(
                "Invalid Channel homepage command receipt",
            ));
        };
        Ok(HomepageWorkspace {
            channel_id: scope.channel_id,
            target_id: scope.target_id,
            revision: snapshot.revision,
            locales: scope.locales,
            sections: scope
                .sections
                .into_iter()
                .map(|key| HomepageSection { key })
                .collect(),
            assignments: snapshot
                .assignments
                .into_iter()
                .map(|row| HomepageAssignment {
                    locale: row.locale,
                    section: row.section,
                    page_id: row.page_id,
                    inherited_page_id: row.inherited_page_id,
                })
                .collect(),
        })
    }
}

struct WebWorkspaceScope {
    locale_policy_revision: Option<i64>,
    locales: Vec<String>,
    global_hide_locale_prefix: bool,
    can_edit_routing: bool,
    can_edit_shop_urls: bool,
    can_edit_blog_segment: bool,
    can_edit_forum_segment: bool,
}

async fn web_workspace_scope(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    channel_id: Uuid,
) -> Result<WebWorkspaceScope> {
    let observed = enabled_locales(ctx, tenant_id, channel_id, None).await?;
    let mut scope = web_workspace_scope_for_locales(ctx, tenant_id, observed.locales).await?;
    scope.locale_policy_revision = Some(observed.revision);
    Ok(scope)
}

async fn web_workspace_scope_for_locales(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    locales: Vec<String>,
) -> Result<WebWorkspaceScope> {
    let auth = ctx.data::<AuthContext>()?;
    let can_edit_routing = has_any_effective_permission(
        &auth.permissions,
        &[Permission::SETTINGS_MANAGE, Permission::MODULES_MANAGE],
    );
    let pages_enabled = web_modules_configured(ctx, &["pages"]).await?;
    let shop_enabled =
        pages_enabled && web_modules_configured(ctx, &["commerce", "product"]).await?;
    let blog_enabled = pages_enabled && web_modules_configured(ctx, &["blog"]).await?;
    let forum_enabled = pages_enabled && web_modules_configured(ctx, &["forum"]).await?;
    let host = ctx
        .data_opt::<GraphqlRuntimeInputs>()
        .map(GraphqlRuntimeInputs::host);
    let settings = selected_module_settings(host);
    let global_hide_locale_prefix =
        read_homepage_module_settings(settings.as_ref(), tenant_id, "channel")
            .await
            .map_err(|_| {
                <FieldError as GraphQLError>::internal_error("Channel URL defaults are unavailable")
            })?
            .filter(|record| record.enabled != Some(false))
            .is_some_and(|record| {
                rustok_api::request::hide_storefront_locale_prefix(&record.settings)
            });
    Ok(WebWorkspaceScope {
        locale_policy_revision: None,
        locales,
        global_hide_locale_prefix,
        can_edit_routing,
        can_edit_shop_urls: can_edit_routing && shop_enabled,
        can_edit_blog_segment: can_edit_routing && blog_enabled,
        can_edit_forum_segment: can_edit_routing && forum_enabled,
    })
}

fn web_workspace(
    snapshot: ChannelHomepageWebWorkspaceSnapshot,
    scope: WebWorkspaceScope,
) -> HomepageWebWorkspace {
    HomepageWebWorkspace {
        channel_id: snapshot.channel_id,
        target_id: snapshot.target_id,
        revision: snapshot.revision,
        can_edit_routing: scope.can_edit_routing,
        can_edit_shop_urls: scope.can_edit_shop_urls,
        can_edit_blog_segment: scope.can_edit_blog_segment,
        can_edit_forum_segment: scope.can_edit_forum_segment,
        hide_locale_prefix: snapshot.hide_locale_prefix,
        inherited_hide_locale_prefix: snapshot
            .inherited_hide_locale_prefix
            .unwrap_or(scope.global_hide_locale_prefix),
        routes: snapshot
            .routes
            .into_iter()
            .map(|row| HomepageWebRoute {
                locale: row.locale,
                segment: row.explicit_shop_segment,
                inherited_segment: row.inherited_shop_segment,
                explicit_blog_segment: scope
                    .can_edit_blog_segment
                    .then_some(row.explicit_blog_segment)
                    .flatten(),
                effective_blog_segment: if scope.can_edit_blog_segment {
                    row.effective_blog_segment
                } else {
                    DEFAULT_BLOG_SEGMENT.to_owned()
                },
                explicit_forum_segment: scope
                    .can_edit_forum_segment
                    .then_some(row.explicit_forum_segment)
                    .flatten(),
                effective_forum_segment: if scope.can_edit_forum_segment {
                    row.effective_forum_segment
                } else {
                    DEFAULT_FORUM_SEGMENT.to_owned()
                },
            })
            .collect(),
    }
}

fn public_section_route_error(error: rustok_api::PortError) -> FieldError {
    if error.kind == rustok_api::PortErrorKind::NotFound {
        <FieldError as GraphQLError>::not_found("Active channel or target not found")
    } else {
        <FieldError as GraphQLError>::internal_error("Channel section routes are unavailable")
    }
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

/// Called only after Pages operator authorization. Channel resolves the active
/// tenant-scoped identity; Pages retains the publication/locale admission.
async fn read_page_options_channel(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    channel_id: Uuid,
) -> Result<ActiveChannelSelection> {
    let unavailable = || {
        <FieldError as GraphQLError>::internal_error("Channel homepage assignments are unavailable")
    };
    type Selection = Arc<dyn ActiveChannelSelectionPort>;
    let provider = host
        .and_then(|host| {
            host.shared_get::<Option<Selection>>()
                .unwrap_or_else(|| host.shared_get::<Selection>())
        })
        .ok_or_else(unavailable)?;
    let budget = Duration::from_secs(2);
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("pages.homepages"),
        rustok_api::PLATFORM_FALLBACK_LOCALE,
        Uuid::new_v4().to_string(),
    )
    .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
    .with_deadline(budget);
    tokio::time::timeout(
        budget,
        resolve_verified_active_selection(
            provider.as_ref(),
            context,
            tenant_id,
            ChannelSelection::Id(channel_id),
        ),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|error| match error.kind {
        rustok_api::PortErrorKind::NotFound => {
            <FieldError as GraphQLError>::not_found("Active channel or target not found")
        }
        rustok_api::PortErrorKind::Validation => {
            <FieldError as GraphQLError>::bad_user_input("This homepage assignment is not allowed")
        }
        _ => unavailable(),
    })
}

struct HomepageLocaleObservation {
    revision: i64,
    locales: Vec<String>,
}

async fn enabled_locales(
    ctx: &Context<'_>,
    tenant_id: Uuid,
    channel_id: Uuid,
    expected_slug: Option<&str>,
) -> Result<HomepageLocaleObservation> {
    let host = ctx
        .data_opt::<GraphqlRuntimeInputs>()
        .map(GraphqlRuntimeInputs::host);
    read_enabled_homepage_locales(host, tenant_id, channel_id, expected_slug).await
}

async fn read_enabled_homepage_locales(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    channel_id: Uuid,
    expected_slug: Option<&str>,
) -> Result<HomepageLocaleObservation> {
    let unavailable = || {
        <FieldError as GraphQLError>::internal_error("Enabled Channel languages are unavailable")
    };
    if tenant_id.is_nil() || channel_id.is_nil() {
        return Err(unavailable());
    }
    let selected = host
        .and_then(|host| {
            host.shared_get::<Option<SharedChannelLocalePolicyPort>>()
                .unwrap_or_else(|| host.shared_get::<SharedChannelLocalePolicyPort>())
        })
        .ok_or_else(unavailable)?;
    let budget = Duration::from_secs(2);
    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("pages.homepages"),
        rustok_api::PLATFORM_FALLBACK_LOCALE,
        format!("pages-homepages:{channel_id}"),
    )
    .with_claim(CHANNEL_LOCALE_POLICY_READ_CLAIM)
    .with_deadline(budget);
    if let Some(slug) = expected_slug {
        context = context.with_channel(slug);
    }
    let proof: ChannelLocaleProjection =
        tokio::time::timeout(budget, selected.read_locale_policy(context, channel_id))
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
    proof
        .verify_scope(tenant_id, channel_id, expected_slug)
        .map_err(|_| unavailable())?;
    if !proof.is_active {
        return Err(unavailable());
    }
    Ok(HomepageLocaleObservation {
        revision: proof.configuration.revision,
        locales: proof
            .configuration
            .policy
            .locales
            .iter()
            .map(|locale| locale.as_str().to_owned())
            .collect(),
    })
}

async fn available_sections(ctx: &Context<'_>) -> Result<Vec<HomepageSection>> {
    if !web_modules_configured(ctx, &["pages"]).await? {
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
        if !modules.is_empty() && !web_modules_configured(ctx, modules).await? {
            continue;
        }
        if SECTIONS.contains(&key) {
            sections.push(HomepageSection {
                key: key.to_owned(),
            });
        }
    }
    Ok(sections)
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
mod homepage_page_options_channel_tests {
    use super::*;
    use rustok_api::PortError;

    struct SelectedChannel(Uuid, Uuid, ActiveChannelSelection);
    #[async_trait::async_trait]
    impl ActiveChannelSelectionPort for SelectedChannel {
        async fn resolve_active_selection(
            &self,
            context: PortContext,
            selector: ChannelSelection,
        ) -> std::result::Result<ActiveChannelSelection, PortError> {
            assert_eq!(context.tenant_id, self.0.to_string());
            assert!(
                context
                    .claims
                    .iter()
                    .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
            );
            assert_eq!(context.deadline_ms, Some(2000));
            assert_eq!(selector, ChannelSelection::Id(self.1));
            Ok(self.2.clone())
        }
    }

    #[tokio::test]
    async fn homepage_page_options_read_only_the_selected_active_channel() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tenant_id = Uuid::new_v4();
        let channel_id = Uuid::new_v4();
        let identity = ActiveChannelSelection {
            tenant_id,
            id: channel_id,
            slug: "web".into(),
        };
        let provider: Arc<dyn ActiveChannelSelectionPort> =
            Arc::new(SelectedChannel(tenant_id, channel_id, identity.clone()));
        let host = HostRuntimeContext::new(db.clone()).with_shared_value(provider);
        assert_eq!(
            read_page_options_channel(Some(&host), tenant_id, channel_id)
                .await
                .unwrap(),
            identity
        );
        let withheld = host.with_shared_value(None::<Arc<dyn ActiveChannelSelectionPort>>);
        assert!(
            read_page_options_channel(Some(&withheld), tenant_id, channel_id)
                .await
                .is_err()
        );
        assert!(
            read_page_options_channel(None, tenant_id, channel_id)
                .await
                .is_err()
        );
        for invalid in [
            ActiveChannelSelection {
                tenant_id: Uuid::new_v4(),
                ..identity.clone()
            },
            ActiveChannelSelection {
                id: Uuid::new_v4(),
                ..identity.clone()
            },
            ActiveChannelSelection {
                slug: " Bad ".into(),
                ..identity.clone()
            },
        ] {
            let provider: Arc<dyn ActiveChannelSelectionPort> =
                Arc::new(SelectedChannel(tenant_id, channel_id, invalid));
            let host = HostRuntimeContext::new(db.clone()).with_shared_value(Some(provider));
            assert!(
                read_page_options_channel(Some(&host), tenant_id, channel_id)
                    .await
                    .is_err()
            );
        }
    }
}

#[cfg(test)]
mod homepage_locale_tests {
    use super::*;
    use rustok_api::{PortError, RuntimeLocale};
    use rustok_channel_ports::{
        ChannelLocaleConfiguration, ChannelLocalePolicy, ChannelLocalePolicyPort,
        ReplaceChannelLocalePolicy,
    };

    struct LocaleOwner(ChannelLocaleProjection);
    #[async_trait::async_trait]
    impl ChannelLocalePolicyPort for LocaleOwner {
        async fn read_locale_policy(
            &self,
            context: PortContext,
            _: Uuid,
        ) -> std::result::Result<ChannelLocaleProjection, PortError> {
            assert_eq!(context.deadline_ms, Some(2000));
            assert!(
                context
                    .claims
                    .contains(&CHANNEL_LOCALE_POLICY_READ_CLAIM.to_string())
            );
            Ok(self.0.clone())
        }
        async fn replace_publication_locale_policy(
            &self,
            _: PortContext,
            _: Uuid,
            _: ReplaceChannelLocalePolicy,
        ) -> std::result::Result<ChannelLocaleProjection, PortError> {
            panic!("Homepage read must not mutate Channel locale policy")
        }
    }

    #[tokio::test]
    async fn homepage_languages_select_exact_channel_policy_and_reject_invalid_evidence() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let (tenant_id, channel_id) = (Uuid::new_v4(), Uuid::new_v4());
        let sr = RuntimeLocale::new("sr-Latn-RS").unwrap();
        let en = RuntimeLocale::new("en").unwrap();
        let proof = ChannelLocaleProjection {
            tenant_id,
            channel_id,
            slug: "saved-shop".into(),
            is_active: true,
            configuration: ChannelLocaleConfiguration {
                revision: 3,
                policy: ChannelLocalePolicy {
                    default_locale: sr.clone(),
                    locales: vec![sr, en],
                    fallbacks: Default::default(),
                },
            },
        };
        let selected: SharedChannelLocalePolicyPort = Arc::new(LocaleOwner(proof.clone()));
        let host = HostRuntimeContext::new(db.clone()).with_shared_value(selected);
        let observed =
            read_enabled_homepage_locales(Some(&host), tenant_id, channel_id, Some("saved-shop"))
                .await
                .unwrap();
        assert_eq!(observed.locales, ["sr-Latn-RS", "en"]);
        assert_eq!(observed.revision, 3);
        assert!(
            read_enabled_homepage_locales(Some(&host), tenant_id, Uuid::new_v4(), None)
                .await
                .is_err()
        );
        assert!(
            read_enabled_homepage_locales(Some(&host), tenant_id, channel_id, Some("page-channel"))
                .await
                .is_err()
        );
        assert!(
            read_enabled_homepage_locales(None, tenant_id, channel_id, None)
                .await
                .is_err()
        );
        let withheld = host.with_shared_value(None::<SharedChannelLocalePolicyPort>);
        assert!(
            read_enabled_homepage_locales(Some(&withheld), tenant_id, channel_id, None)
                .await
                .is_err()
        );
        let mut inactive = proof.clone();
        inactive.is_active = false;
        let mut foreign = proof.clone();
        foreign.tenant_id = Uuid::new_v4();
        let mut invalid = proof.clone();
        invalid.configuration.policy.locales.clear();
        for invalid in [inactive, foreign, invalid] {
            let selected: SharedChannelLocalePolicyPort = Arc::new(LocaleOwner(invalid));
            let host = HostRuntimeContext::new(db.clone()).with_shared_value(Some(selected));
            assert!(
                read_enabled_homepage_locales(Some(&host), tenant_id, channel_id, None)
                    .await
                    .is_err()
            );
        }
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
        ActiveChannelSelection, ActiveChannelSelectionPort, CHANNEL_SECTION_ROUTES_READ_CLAIM,
        ChannelSectionAliases, ChannelSectionRoutesReadPort, ChannelSelection,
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
                        enabled: slug != "forum",
                        selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                        policy_revision: "test".into(),
                        denial_reasons: vec![],
                    })
                    .collect(),
            })
        }
    }

    struct ChannelProvider(Uuid, Uuid);
    #[async_trait::async_trait]
    impl ActiveChannelSelectionPort for ChannelProvider {
        async fn resolve_active_selection(
            &self,
            context: PortContext,
            selector: ChannelSelection,
        ) -> std::result::Result<ActiveChannelSelection, PortError> {
            assert_eq!(context.tenant_id, self.0.to_string());
            assert_eq!(
                selector,
                ChannelSelection::IdAndSlug {
                    id: self.1,
                    slug: "web".into()
                }
            );
            Ok(ActiveChannelSelection {
                tenant_id: self.0,
                id: self.1,
                slug: "web".into(),
            })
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
        let admission: Arc<dyn ActiveChannelSelectionPort> = Arc::new(ChannelProvider(tenant, id));
        let routes: Arc<dyn ChannelSectionRoutesReadPort> = Arc::new(ChannelProvider(tenant, id));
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
