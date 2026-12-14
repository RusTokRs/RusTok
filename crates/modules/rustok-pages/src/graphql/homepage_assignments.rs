//! Pages operator projection for the Channel-owned homepage assignments.
use async_graphql::{Context, FieldError, InputObject, Object, Result, SimpleObject};
use rustok_api::{
    AuthContext, Permission, PortActor, PortContext, TenantContext,
    graphql::{GraphQLError, require_module_enabled, require_modules_enabled},
    has_any_effective_permission,
};
use rustok_channel::{
    ChannelError, ChannelService, ChannelTargetType,
    homepage_assignments::{ChannelHomepages, HomepageEdit, SECTIONS},
};
use rustok_tenant::{TenantLocalePolicyPort, TenantService};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{PageBuilderArtifactService, services::page::normalize_locale};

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

#[derive(Default)]
pub struct HomepageAssignmentsQuery;

#[Object]
impl HomepageAssignmentsQuery {
    async fn pages_homepage_channels(&self, ctx: &Context<'_>) -> Result<Vec<HomepageChannel>> {
        let (tenant_id, db) = authorize(ctx).await?;
        let service = ChannelService::new(db.clone());
        let channels = service.list_channel_options(tenant_id, false).await.map_err(channel_error)?;
        let ids: Vec<_> = channels.iter().map(|item| item.id).collect();
        let mut targets = std::collections::HashMap::<Uuid, Vec<HomepageTarget>>::new();
        for target in service.homepage_targets(tenant_id, &ids).await.map_err(channel_error)? {
            let is_web = ChannelTargetType::parse(&target.target_type) == Some(ChannelTargetType::WebDomain);
            targets.entry(target.channel_id).or_default().push(HomepageTarget {
                id: target.id, target_type: target.target_type, label: target.value,
                is_web, supports_pages: is_web,
            });
        }
        Ok(channels.into_iter().map(|channel| HomepageChannel {
            id: channel.id,
            name: channel.name,
            slug: channel.slug,
            targets: targets.remove(&channel.id).unwrap_or_default(),
        }).collect())
    }

    async fn pages_homepage_workspace(
        &self, ctx: &Context<'_>, channel_id: Uuid, target_id: Option<Uuid>,
    ) -> Result<HomepageWorkspace> {
        let (tenant_id, db) = authorize(ctx).await?;
        let service = ChannelService::new(db.clone());
        let channel = service.get_channel_for_tenant(tenant_id, channel_id).await.map_err(channel_error)?;
        if !channel.is_active {
            return Err(<FieldError as GraphQLError>::not_found("Active channel not found"));
        }
        require_known_target(&service, tenant_id, channel_id, target_id).await?;
        let locales = enabled_locales(db, tenant_id).await?;
        let sections = available_sections(ctx, &service, tenant_id, channel_id).await?;
        let profile = ChannelHomepages::from_channel_settings(&channel.settings).map_err(channel_error)?;
        Ok(workspace(channel_id, target_id, locales, sections, profile))
    }
}

#[derive(Default)]
pub struct HomepageAssignmentsMutation;

#[Object]
impl HomepageAssignmentsMutation {
    async fn set_pages_homepage_assignment(
        &self,
        ctx: &Context<'_>,
        input: SetPagesHomepageAssignmentInput,
    ) -> Result<HomepageWorkspace> {
        let (tenant_id, db) = authorize(ctx).await?;
        let locale = normalize_locale(&input.locale).map_err(super::map_pages_error)?;
        let service = ChannelService::new(db.clone());
        let channel = service.get_channel_for_tenant(tenant_id, input.channel_id).await.map_err(channel_error)?;
        if !channel.is_active {
            return Err(<FieldError as GraphQLError>::not_found("Active channel not found"));
        }
        let locales = enabled_locales(db, tenant_id).await?;
        let sections = available_sections(ctx, &service, tenant_id, input.channel_id).await?;
        if !locales.contains(&locale) || !sections.iter().any(|section| section.key == input.section) {
            return Err(<FieldError as GraphQLError>::bad_user_input("Homepage language or section is unavailable"));
        }
        // Require an actual public publication visible to this channel, in
        // the chosen language. Publishing is a separate owner operation.
        if let Some(page_id) = input.page_id {
            let landing = PageBuilderArtifactService::new(db.clone())
                .load_public_bound_artifact_with_fallback(
                    tenant_id, page_id, &locale, None, Some(&channel.slug),
                )
                .await
                .map_err(super::map_pages_error)?;
            if !landing.is_some_and(|landing| landing.locale == locale) {
                return Err(<FieldError as GraphQLError>::bad_user_input(
                    "Select a page published in this language and visible in this channel",
                ));
            }
        }
        let profile = service.set_homepage_assignment(
            tenant_id,
            input.channel_id,
            HomepageEdit {
                target_id: input.target_id,
                expected_revision: input.expected_revision,
                locale,
                section: input.section,
                page_id: input.page_id,
            },
        ).await.map_err(channel_error)?;
        Ok(workspace(input.channel_id, input.target_id, locales, sections, profile))
    }
}

async fn authorize<'a>(ctx: &'a Context<'_>) -> Result<(Uuid, &'a DatabaseConnection)> {
    require_module_enabled(ctx, "pages").await?;
    let tenant = ctx.data::<TenantContext>()?;
    let auth = ctx.data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    if !tenant.is_active || tenant.id.is_nil() || tenant.id != auth.tenant_id
        || !has_any_effective_permission(&auth.permissions, &[Permission::PAGES_MANAGE])
    {
        return Err(<FieldError as GraphQLError>::permission_denied("Homepage assignments require pages:manage"));
    }
    Ok((tenant.id, ctx.data::<DatabaseConnection>()?))
}

async fn enabled_locales(db: &DatabaseConnection, tenant_id: Uuid) -> Result<Vec<String>> {
    let context = PortContext::new(
        tenant_id.to_string(), PortActor::service("pages.homepages"),
        rustok_api::PLATFORM_FALLBACK_LOCALE, format!("pages-homepages:{tenant_id}"),
    ).with_deadline(std::time::Duration::from_secs(2));
    let policy = TenantService::new(db.clone()).read_locale_policy(context).await
        .map_err(|_| <FieldError as GraphQLError>::internal_error("Enabled site languages are unavailable"))?;
    Ok(policy.locales.into_iter().filter(|row| row.is_enabled)
        .map(|row| row.locale.into_inner()).collect())
}

async fn require_known_target(
    service: &ChannelService, tenant_id: Uuid, channel_id: Uuid, target_id: Option<Uuid>,
) -> Result<()> {
    if let Some(target_id) = target_id {
        let targets = service.homepage_targets(tenant_id, &[channel_id]).await.map_err(channel_error)?;
        if !targets.iter().any(|target| target.id == target_id) {
            return Err(<FieldError as GraphQLError>::not_found("Channel target not found"));
        }
    }
    Ok(())
}

async fn available_sections(
    ctx: &Context<'_>, service: &ChannelService, tenant_id: Uuid, channel_id: Uuid,
) -> Result<Vec<HomepageSection>> {
    if !service.is_module_enabled_for_tenant(tenant_id, channel_id, "pages").await.map_err(channel_error)? {
        return Ok(Vec::new());
    }
    let mut sections = Vec::new();
    for (key, modules) in [
        ("site", &[][..]), ("shop", &["commerce", "product"][..]),
        ("blog", &["blog"][..]), ("forum", &["forum"][..]),
        ("category", &["commerce", "product"][..]),
    ] {
        if !modules.is_empty() && require_modules_enabled(ctx, modules).await.is_err() {
            continue;
        }
        let mut allowed = true;
        for module in modules {
            if !service.is_module_enabled_for_tenant(tenant_id, channel_id, module).await.map_err(channel_error)? {
                allowed = false;
                break;
            }
        }
        if allowed && SECTIONS.contains(&key) {
            sections.push(HomepageSection { key: key.to_owned() });
        }
    }
    Ok(sections)
}

fn workspace(
    channel_id: Uuid, target_id: Option<Uuid>, locales: Vec<String>, sections: Vec<HomepageSection>,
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
                locale: locale.clone(), section: section.key.clone(), page_id, inherited_page_id,
            });
        }
    }
    HomepageWorkspace { channel_id, target_id, revision: profile.revision, locales, sections, assignments }
}

fn channel_error(error: ChannelError) -> async_graphql::Error {
    match error {
        ChannelError::NotFound(_) | ChannelError::InactiveChannel(_) => {
            <FieldError as GraphQLError>::not_found("Active channel or target not found")
        }
        ChannelError::Conflict(_) => {
            <FieldError as GraphQLError>::bad_user_input("Homepage assignments changed. Reload before saving.")
        }
        ChannelError::Validation(_) => {
            <FieldError as GraphQLError>::bad_user_input("This homepage assignment is not allowed")
        }
        _ => <FieldError as GraphQLError>::internal_error("Channel homepage assignments are unavailable"),
    }
}
