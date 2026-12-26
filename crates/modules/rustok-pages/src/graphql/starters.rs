//! GraphQL query and mutation surface for starter presets.
use async_graphql::{
    ComplexObject, Context, ErrorExtensions, InputObject, MaybeUndefined, Object, Result,
    SimpleObject,
};
use rustok_api::{
    AuthContext, Permission, TenantContext, graphql::require_module_enabled,
    has_any_effective_permission,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::services::StarterPreview;
use crate::services::page_starter::{
    CopyPageStarterInput, RecoverPageStarterInput, ReplacePageStarterFromPageInput,
    SavePageStarterFromPageInput, SavedPageStarterSnapshot, UpdatePageStarterMetadataInput,
    starter_thumbnail_link, validate_starter_thumbnail,
};
use crate::{PageStarterRecord, PageStarterService, PagesError, SavePageStarterInput};

fn starter_error(error: PagesError) -> async_graphql::Error {
    let code = match &error {
        PagesError::StarterRevisionConflict => "PAGE_STARTER_REVISION_CONFLICT",
        PagesError::Forbidden(_) => "PAGES_PERMISSION_DENIED",
        PagesError::Validation(_) => "PAGE_STARTER_INVALID",
        PagesError::Rich(rich) => rich
            .error_code
            .as_deref()
            .unwrap_or("PAGES_OPERATION_FAILED"),
        _ => "PAGES_OPERATION_FAILED",
    };
    async_graphql::Error::new(error.to_string()).extend_with(|_, ext| ext.set("code", code))
}

#[derive(Clone, Debug, SimpleObject)]
#[graphql(complex)]
pub struct GqlPageStarter {
    pub id: Uuid,
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
    pub thumbnail_url: Option<String>,
    pub default_template_key: String,
    #[graphql(skip)]
    content: Option<serde_json::Value>,
    /// Null for built-ins; tenant records require this token for update or delete.
    pub revision: Option<Uuid>,
}

#[ComplexObject]
impl GqlPageStarter {
    async fn content_json(&self) -> Result<String> {
        let content = self
            .content
            .as_ref()
            .ok_or_else(|| async_graphql::Error::new("Starter document was not selected"))?;
        serde_json::to_string(content).map_err(|error| {
            async_graphql::Error::new(format!("Cannot serialize starter: {error}"))
        })
    }
}

impl From<PageStarterRecord> for GqlPageStarter {
    fn from(value: PageStarterRecord) -> Self {
        value.map_content(Some).into()
    }
}

impl From<PageStarterRecord<Option<serde_json::Value>>> for GqlPageStarter {
    fn from(value: PageStarterRecord<Option<serde_json::Value>>) -> Self {
        Self {
            id: value.id,
            key: value.key,
            category: value.category,
            name: value.name,
            description: value.description,
            thumbnail_url: value
                .thumbnail_url
                .as_deref()
                .and_then(starter_thumbnail_link)
                .map(str::to_owned),
            default_template_key: value.default_template_key,
            content: value.content,
            revision: value.revision,
        }
    }
}

#[derive(Clone, Debug, InputObject)]
pub struct SaveGqlPageStarterInput {
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
    pub thumbnail_url: Option<String>,
    pub default_template_key: Option<String>,
    pub content_json: String,
    pub expected_revision: Option<Uuid>,
}

#[derive(Clone, Debug, InputObject)]
pub struct CopyGqlPageStarterInput {
    pub source_key: String,
    pub expected_source_revision: Option<Uuid>,
    pub key: String,
    pub name: String,
}

#[derive(Clone, Debug, InputObject)]
pub struct UpdateGqlPageStarterMetadataInput {
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
    /// Omit to keep the current cover; null removes it.
    pub thumbnail_url: MaybeUndefined<String>,
    pub default_template_key: String,
    pub expected_revision: Uuid,
}

#[derive(Clone, Debug, InputObject)]
pub struct SavePageStarterFromPageGqlInput {
    pub page_id: Uuid,
    pub locale: String,
    pub key: String,
    pub category: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(InputObject)]
pub struct RecoverPageStarterGqlInput {
    pub key: String,
    pub name: String,
    pub category: String,
    pub locale: String,
    pub content_json: String,
}

#[derive(Clone, Debug, InputObject)]
pub struct SavePageStarterDocumentGqlInput {
    pub key: String,
    pub expected_revision: Uuid,
    pub locale: String,
    pub content_json: String,
}

#[derive(Clone, Debug, InputObject)]
pub struct ReplacePageStarterFromPageGqlInput {
    pub page_id: Uuid,
    pub locale: String,
    pub key: String,
    pub expected_revision: Uuid,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlSavedPageStarterSnapshot {
    pub starter: GqlPageStarter,
    pub source_locale: String,
    pub source_state: String,
    pub source_revision: String,
}

impl From<SavedPageStarterSnapshot> for GqlSavedPageStarterSnapshot {
    fn from(snapshot: SavedPageStarterSnapshot) -> Self {
        Self {
            starter: snapshot.starter.into(),
            source_locale: snapshot.source_locale,
            source_state: snapshot.source_state,
            source_revision: snapshot.source_revision,
        }
    }
}

fn scope(
    ctx: &Context<'_>,
    requested: Option<Uuid>,
    permission: Permission,
) -> Result<(Uuid, rustok_core::SecurityContext)> {
    let auth = ctx.data::<AuthContext>().map_err(|_| {
        async_graphql::Error::new("Pages starter authoring requires authentication")
    })?;
    let tenant = ctx.data::<TenantContext>()?;
    if auth.tenant_id != tenant.id || requested.is_some_and(|id| id != tenant.id) {
        return Err(async_graphql::Error::new(
            "Pages starter authoring must use the current tenant",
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
pub struct GqlPageStarterEditorSnapshot {
    pub revision: Uuid,
    pub content_json: String,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlStarterPreview {
    pub html: Option<String>,
    pub missing_section_keys: Vec<String>,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlStarterRecoveryPreview {
    pub html: String,
    pub page_index: u32,
    pub page_count: u32,
}

#[derive(Default)]
pub struct PageStarterQuery;

#[Object]
impl PageStarterQuery {
    async fn page_starters(
        &self,
        ctx: &Context<'_>,
        category: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<Vec<GqlPageStarter>> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_READ)?;
        let service = PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone());
        if ctx.look_ahead().field("contentJson").exists() {
            return service
                .list(tenant_id, &security, category.as_deref())
                .await
                .map(|rows| rows.into_iter().map(Into::into).collect())
                .map_err(starter_error);
        }
        service
            .list_summaries(tenant_id, &security, category.as_deref())
            .await
            .map(|rows| {
                rows.into_iter()
                    .map(|row| row.map_content(|_| None).into())
                    .collect()
            })
            .map_err(starter_error)
    }

    /// Read-only preview of the observed starter and optional explicitly
    /// selected layout, never the starter's suggested layout.
    async fn preview_page_starter(
        &self,
        ctx: &Context<'_>,
        key: String,
        expected_revision: Option<Uuid>,
        locale: String,
        layout_key: Option<String>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlStarterPreview> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_READ)?;
        let preview = PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .with_builder_computations_host(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .preview_selected(
                tenant_id,
                &security,
                &key,
                expected_revision,
                &locale,
                layout_key.as_deref(),
            )
            .await
            .map_err(starter_error)?;
        Ok(match preview {
            StarterPreview::Html(html) => GqlStarterPreview {
                html: Some(html),
                missing_section_keys: Vec::new(),
            },
            StarterPreview::MissingSections(keys) => GqlStarterPreview {
                html: None,
                missing_section_keys: keys,
            },
        })
    }

    /// Static preview of a recovery document. No catalog row or page is created.
    async fn preview_page_starter_recovery(
        &self,
        ctx: &Context<'_>,
        content_json: String,
        locale: String,
        page_index: Option<u32>,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlStarterRecoveryPreview> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        let preview = PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .with_builder_computations_host(
                ctx.data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
                    .map(|inputs| inputs.host()),
            )
            .preview_recovery_draft(
                tenant_id,
                &security,
                &locale,
                &content_json,
                page_index.unwrap_or(0),
            )
            .await
            .map_err(starter_error)?;
        Ok(GqlStarterRecoveryPreview {
            html: preview.html,
            page_index: preview.page_index,
            page_count: preview.page_count,
        })
    }

    /// A null expected revision reads the current tenant row without modifying it.
    async fn page_starter_editor_document(
        &self,
        ctx: &Context<'_>,
        key: String,
        expected_revision: Option<Uuid>,
        locale: String,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPageStarterEditorSnapshot> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        let snapshot = PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .open_editor(tenant_id, &security, &key, expected_revision, &locale)
            .await
            .map_err(starter_error)?;
        Ok(GqlPageStarterEditorSnapshot {
            revision: snapshot.revision,
            content_json: snapshot.content_json,
        })
    }

    async fn page_starter(
        &self,
        ctx: &Context<'_>,
        key: String,
        tenant_id: Option<Uuid>,
    ) -> Result<Option<GqlPageStarter>> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_READ)?;
        PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .get(tenant_id, &security, &key)
            .await
            .map(|opt| opt.map(Into::into))
            .map_err(starter_error)
    }
}

#[derive(Default)]
pub struct PageStarterMutation;

#[Object]
impl PageStarterMutation {
    /// Captures the saved exact-locale working copy, not unsaved editor state.
    async fn save_page_starter_from_page(
        &self,
        ctx: &Context<'_>,
        input: SavePageStarterFromPageGqlInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlSavedPageStarterSnapshot> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        let snapshot = PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .save_from_page(
                tenant_id,
                &security,
                SavePageStarterFromPageInput {
                    page_id: input.page_id,
                    locale: input.locale,
                    key: input.key,
                    category: input.category,
                    name: input.name,
                    description: input.description,
                },
            )
            .await
            .map_err(starter_error)?;
        Ok(snapshot.into())
    }

    /// Replaces only the observed tenant starter's body with saved exact-locale content.
    async fn replace_page_starter_from_page(
        &self,
        ctx: &Context<'_>,
        input: ReplacePageStarterFromPageGqlInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlSavedPageStarterSnapshot> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        let snapshot = PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .replace_from_page(
                tenant_id,
                &security,
                ReplacePageStarterFromPageInput {
                    page_id: input.page_id,
                    locale: input.locale,
                    key: input.key,
                    expected_revision: input.expected_revision,
                },
            )
            .await
            .map_err(starter_error)?;
        Ok(snapshot.into())
    }

    /// Restore a Fly JSON copy at an unused tenant key, never over a saved starter.
    async fn recover_page_starter(
        &self,
        ctx: &Context<'_>,
        input: RecoverPageStarterGqlInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPageStarter> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .recover_editor_draft(
                tenant_id,
                &security,
                RecoverPageStarterInput {
                    key: input.key,
                    name: input.name,
                    category: input.category,
                    locale: input.locale,
                    content_json: input.content_json,
                },
            )
            .await
            .map(Into::into)
            .map_err(starter_error)
    }

    async fn save_page_starter_document(
        &self,
        ctx: &Context<'_>,
        input: SavePageStarterDocumentGqlInput,
        tenant_id: Option<Uuid>,
    ) -> Result<Uuid> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        let content = serde_json::from_str(&input.content_json).map_err(|error| {
            starter_error(PagesError::validation(format!(
                "Invalid starter JSON: {error}"
            )))
        })?;
        PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .save_editor_document(
                tenant_id,
                &security,
                &input.key,
                input.expected_revision,
                &input.locale,
                content,
            )
            .await
            .map_err(starter_error)
    }

    async fn save_page_starter(
        &self,
        ctx: &Context<'_>,
        input: SaveGqlPageStarterInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPageStarter> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        let content: serde_json::Value = serde_json::from_str(&input.content_json)
            .map_err(|err| async_graphql::Error::new(format!("Invalid starter JSON: {err}")))?;

        PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .save(
                tenant_id,
                &security,
                SavePageStarterInput {
                    key: input.key,
                    category: input.category,
                    name: input.name,
                    description: input.description,
                    thumbnail_url: validate_starter_thumbnail(input.thumbnail_url.as_deref())
                        .map_err(starter_error)?,
                    default_template_key: input.default_template_key,
                    content,
                    expected_revision: input.expected_revision,
                },
            )
            .await
            .map(Into::into)
            .map_err(starter_error)
    }

    /// Copy the observed source into a new tenant key. Null selects a built-in source.
    async fn copy_page_starter(
        &self,
        ctx: &Context<'_>,
        input: CopyGqlPageStarterInput,
        tenant_id: Option<Uuid>,
    ) -> Result<GqlPageStarter> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .copy(
                tenant_id,
                &security,
                CopyPageStarterInput {
                    source_key: input.source_key,
                    expected_source_revision: input.expected_source_revision,
                    key: input.key,
                    name: input.name,
                },
            )
            .await
            .map(Into::into)
            .map_err(starter_error)
    }

    /// Updates metadata only, at an observed tenant revision, without rewriting the document.
    async fn update_page_starter_metadata(
        &self,
        ctx: &Context<'_>,
        input: UpdateGqlPageStarterMetadataInput,
        tenant_id: Option<Uuid>,
    ) -> Result<Uuid> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .update_metadata(
                tenant_id,
                &security,
                UpdatePageStarterMetadataInput {
                    key: input.key,
                    category: input.category,
                    name: input.name,
                    description: input.description,
                    thumbnail_url: match input.thumbnail_url {
                        MaybeUndefined::Undefined => None,
                        MaybeUndefined::Null => Some(None),
                        MaybeUndefined::Value(url) => Some(Some(url)),
                    },
                    default_template_key: input.default_template_key,
                    expected_revision: input.expected_revision,
                },
            )
            .await
            .map_err(starter_error)
    }

    /// Deletes a tenant override only if its observed revision still matches.
    async fn delete_page_starter(
        &self,
        ctx: &Context<'_>,
        key: String,
        expected_revision: Uuid,
        tenant_id: Option<Uuid>,
    ) -> Result<bool> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_MANAGE)?;
        PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .delete(tenant_id, &security, &key, expected_revision)
            .await
            .map(|()| true)
            .map_err(starter_error)
    }

    /// Clone the selected built-in (null revision) or exact tenant revision for the page locale.
    /// A changed or replaced selection fails with `PAGE_STARTER_REVISION_CONFLICT`.
    /// Linked site symbols require pages:manage and must resolve in the exact locale.
    async fn instantiate_page_starter(
        &self,
        ctx: &Context<'_>,
        key: String,
        expected_revision: Option<Uuid>,
        locale: String,
        tenant_id: Option<Uuid>,
    ) -> Result<String> {
        require_module_enabled(ctx, "pages").await?;
        let (tenant_id, security) = scope(ctx, tenant_id, Permission::PAGES_READ)?;
        PageStarterService::new(ctx.data::<DatabaseConnection>()?.clone())
            .instantiate_selected(tenant_id, &security, &key, expected_revision, &locale)
            .await
            .map_err(starter_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_graphql::InputType;

    #[test]
    fn metadata_cover_distinguishes_omission_clear_and_replace() {
        let parse = |patch: Option<serde_json::Value>| {
            let mut input = serde_json::json!({
                "key": "team",
                "category": "custom",
                "name": "Team",
                "defaultTemplateKey": "default",
                "expectedRevision": Uuid::new_v4(),
            });
            if let Some(value) = patch {
                input["thumbnailUrl"] = value;
            }
            UpdateGqlPageStarterMetadataInput::parse(Some(
                async_graphql::Value::from_json(input).unwrap(),
            ))
            .unwrap()
            .thumbnail_url
        };
        assert_eq!(parse(None), MaybeUndefined::Undefined);
        assert_eq!(parse(Some(serde_json::Value::Null)), MaybeUndefined::Null);
        let url = "https://cdn.example.com/cover.png";
        assert_eq!(
            parse(Some(serde_json::json!(url))),
            MaybeUndefined::Value(url.to_owned())
        );
    }
}
