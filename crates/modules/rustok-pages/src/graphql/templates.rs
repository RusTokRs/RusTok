//! Authenticated authoring surface for Pages-owned layout definitions.
//! Exact-locale definitions participate in preview and reviewed publication.
use async_graphql::{Context, Enum, Object, Result, SimpleObject};
use rustok_api::{
    AuthContext, Permission, TenantContext, graphql::require_module_enabled,
    has_any_effective_permission,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::PageService;
use crate::{PageTemplateRecord, PageTemplateService};

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageTemplate {
    pub key: String,
    pub locale: String,
    pub header_symbol_ids: Vec<String>,
    pub footer_symbol_ids: Vec<String>,
    pub revision: Uuid,
}

impl From<PageTemplateRecord> for GqlPageTemplate {
    fn from(value: PageTemplateRecord) -> Self {
        Self {
            key: value.key,
            locale: value.locale,
            header_symbol_ids: value.header_symbol_ids,
            footer_symbol_ids: value.footer_symbol_ids,
            revision: value.revision,
        }
    }
}

/// Result of comparing immutable live source and today's layout/section composition.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Enum)]
pub enum GqlPublishedCompositionState {
    Current,
    Different,
    Blocked,
    Unverified,
}

impl From<crate::services::page::layout_freshness::PublishedCompositionState>
    for GqlPublishedCompositionState
{
    fn from(state: crate::services::page::layout_freshness::PublishedCompositionState) -> Self {
        use crate::services::page::layout_freshness::PublishedCompositionState;
        match state {
            PublishedCompositionState::Current => Self::Current,
            PublishedCompositionState::Different => Self::Different,
            PublishedCompositionState::Blocked => Self::Blocked,
            PublishedCompositionState::Unverified => Self::Unverified,
        }
    }
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageTemplateUsageEntry {
    pub id: Uuid,
    pub title: String,
    pub composition_state: GqlPublishedCompositionState,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageTemplateUsagePage {
    pub locale: String,
    pub items: Vec<GqlPageTemplateUsageEntry>,
    pub next_after: Option<Uuid>,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageTemplateDeletionBlocker {
    pub id: Uuid,
    pub status: String,
    pub locale: Option<String>,
    pub title: Option<String>,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageTemplateDeletionReport {
    pub preferred_locale: String,
    pub items: Vec<GqlPageTemplateDeletionBlocker>,
    pub next_after: Option<Uuid>,
}

fn scope(
    ctx: &Context<'_>,
    requested: Option<Uuid>,
    permission: Permission,
) -> Result<(Uuid, rustok_core::SecurityContext)> {
    let auth = ctx.data::<AuthContext>().map_err(|_| {
        async_graphql::Error::new("Pages template authoring requires authentication")
    })?;
    let tenant = ctx.data::<TenantContext>()?;
    if auth.tenant_id != tenant.id || requested.is_some_and(|id| id != tenant.id) {
        return Err(async_graphql::Error::new(
            "Pages template authoring must use the current tenant",
        ));
    }
    if !has_any_effective_permission(&auth.permissions, &[permission]) {
        return Err(async_graphql::Error::new("Permission denied"));
    }
    let security = rustok_core::security_context_from_access_token(
        auth.user_id,
        &auth.grant_type,
        &auth.permissions,
    );
    Ok((tenant.id, security))
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlPageLayoutAssignmentOptions {
    pub page_id: Uuid,
    pub version: i32,
    pub current_layout: String,
    pub locales: Vec<String>,
    pub layout_keys: Vec<String>,
}

#[derive(Default)]
pub struct PageTemplateQuery;

#[Object]
impl PageTemplateQuery {
    /// Returns a sanitized, one-page layout projection; never saves the input
    /// body or alters a published artifact. No locale fallback is applied.
    async fn preview_page_template_document(
        &self,
        ctx: &Context<'_>,
        key: String,
        locale: String,
        document: String,
        tenant_id: Option<Uuid>,
    ) -> Result<String> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        let project = PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .with_builder_computations_host(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .preview_document(tenant_id, &security, &key, &locale, &document)
            .await
            .map_err(super::map_pages_error)?;
        serde_json::to_string(&project).map_err(|err| async_graphql::Error::new(err.to_string()))
    }

    /// Render unsaved layout slots without modifying the catalog or a page.
    async fn preview_page_layout_draft(
        &self,
        ctx: &Context<'_>,
        locale: String,
        header_symbol_ids: Vec<String>,
        footer_symbol_ids: Vec<String>,
    ) -> Result<String> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, None, Permission::PAGES_MANAGE)?;
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .with_builder_computations_host(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .render_draft_layout_preview(
                tenant_id,
                &security,
                &locale,
                &header_symbol_ids,
                &footer_symbol_ids,
            )
            .await
            .map_err(super::map_pages_error)
    }

    async fn page_templates(
        &self,
        ctx: &Context<'_>,
        locale: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<GqlPageTemplate>> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .list(tenant_id, &security, &locale)
            .await
            .map(|rows| rows.into_iter().map(Into::into).collect())
            .map_err(|err| async_graphql::Error::new(err.to_string()))
    }

    async fn page_template(
        &self,
        ctx: &Context<'_>,
        key: String,
        locale: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPageTemplate>> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .get(tenant_id, &security, &key, &locale)
            .await
            .map(|opt| opt.map(Into::into))
            .map_err(|err| async_graphql::Error::new(err.to_string()))
    }

    /// Published translations using this assigned layout, for manual review.
    async fn page_template_published_usage(
        &self,
        ctx: &Context<'_>,
        key: String,
        locale: String,
        after: Option<Uuid>,
    ) -> Result<GqlPageTemplateUsagePage> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, None, Permission::PAGES_MANAGE)?;
        let page = PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .with_builder_computations_host(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .published_usage(tenant_id, &security, &key, &locale, after)
            .await
            .map_err(super::map_pages_error)?;
        Ok(GqlPageTemplateUsagePage {
            locale: page.locale,
            items: page
                .items
                .into_iter()
                .map(|row| GqlPageTemplateUsageEntry {
                    id: row.id,
                    title: row.title,
                    composition_state: row.composition_state.into(),
                })
                .collect(),
            next_after: page.next_after,
        })
    }

    /// Current assignments that prevent deleting this layout key in any locale.
    async fn page_template_deletion_blockers(
        &self,
        ctx: &Context<'_>,
        key: String,
        preferred_locale: String,
        after: Option<Uuid>,
    ) -> Result<GqlPageTemplateDeletionReport> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, None, Permission::PAGES_MANAGE)?;
        let report = PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .deletion_blockers(tenant_id, &security, &key, &preferred_locale, after)
            .await
            .map_err(super::map_pages_error)?;
        Ok(GqlPageTemplateDeletionReport {
            preferred_locale: report.preferred_locale,
            items: report
                .items
                .into_iter()
                .map(|item| GqlPageTemplateDeletionBlocker {
                    id: item.id,
                    status: item.status,
                    locale: item.locale,
                    title: item.title,
                })
                .collect(),
            next_after: report.next_after,
        })
    }

    /// Catalog intersection for all translations of one editable page.
    async fn page_layout_assignment_options(
        &self,
        ctx: &Context<'_>,
        page_id: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPageLayoutAssignmentOptions> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_UPDATE)?;
        let options = PageService::new(
            ctx.data::<DatabaseConnection>()?.clone(),
            ctx.data::<rustok_core::events::TransactionalEventBus>()?
                .clone(),
        )
        .layout_assignment_options(tenant_id, &security, page_id)
        .await
        .map_err(super::map_pages_error)?;
        Ok(GqlPageLayoutAssignmentOptions {
            page_id: options.page_id,
            version: options.version,
            current_layout: options.current_layout,
            locales: options.locales,
            layout_keys: options.layout_keys,
        })
    }

    /// Preview an available assignment on a saved exact-locale Fly body.
    async fn preview_page_layout_assignment(
        &self,
        ctx: &Context<'_>,
        page_id: Uuid,
        key: String,
        locale: String,
        expected_version: i32,
    ) -> Result<Option<String>> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, None, Permission::PAGES_UPDATE)?;
        PageService::new(
            ctx.data::<DatabaseConnection>()?.clone(),
            ctx.data::<rustok_core::events::TransactionalEventBus>()?
                .clone(),
        )
        .with_builder_computations_host(
            ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                .map(|inputs| inputs.host()),
        )
        .preview_layout_assignment(
            tenant_id,
            &security,
            page_id,
            &key,
            &locale,
            expected_version,
        )
        .await
        .map_err(super::map_pages_error)
    }

    /// Exact-locale keys usable by the creator. Non-default keys and definitions require manage.
    async fn page_template_keys(
        &self,
        ctx: &Context<'_>,
        locale: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<String>> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_CREATE)?;
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .list_keys(tenant_id, &security, &locale)
            .await
            .map_err(|err| async_graphql::Error::new(err.to_string()))
    }
}

#[derive(Default)]
pub struct PageTemplateMutation;

#[Object]
impl PageTemplateMutation {
    async fn save_page_template(
        &self,
        ctx: &Context<'_>,
        key: String,
        locale: String,
        header_symbol_ids: Vec<String>,
        footer_symbol_ids: Vec<String>,
        expected_revision: Option<Uuid>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPageTemplate> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .save(
                tenant_id,
                &security,
                &key,
                &locale,
                header_symbol_ids,
                footer_symbol_ids,
                expected_revision,
            )
            .await
            .map(Into::into)
            .map_err(super::mutation::map_pages_error)
    }

    async fn delete_page_template(
        &self,
        ctx: &Context<'_>,
        key: String,
        locale: String,
        expected_revision: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        PageTemplateService::new(ctx.data::<DatabaseConnection>()?.clone())
            .delete(tenant_id, &security, &key, &locale, expected_revision)
            .await
            .map(|()| true)
            .map_err(super::mutation::map_pages_error)
    }
}
