use async_graphql::{Context, FieldError, Object, Result, SimpleObject};
use rustok_api::graphql::{GraphQLError, PaginationInput, require_module_enabled};
use rustok_api::{
    Action, AuthContext, Permission, Resource, TenantContext, has_effective_permission,
};
use rustok_storage::StorageRuntime;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{MediaService, load_media_usage_snapshot};

use super::{GqlMediaItem, GqlMediaList, GqlMediaTranslation, MODULE_SLUG, MediaUsageStats};

#[derive(SimpleObject)]
pub struct GqlOwnMediaImageChoice {
    pub id: Uuid,
    pub original_name: String,
}

#[derive(Default)]
pub struct MediaQuery;

#[Object]
impl MediaQuery {
    /// Up to 50 ready images owned by the signed-in user in this tenant.
    async fn my_media_images(&self, ctx: &Context<'_>) -> Result<Vec<GqlOwnMediaImageChoice>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let auth = ctx
            .data::<AuthContext>()
            .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
        let tenant = ctx.data::<TenantContext>()?;
        if auth.is_service_principal() || auth.user_id.is_nil() || auth.tenant_id != tenant.id {
            return Err(<FieldError as GraphQLError>::permission_denied(
                "Own image selection requires a user in the current tenant",
            ));
        }
        let db = ctx.data::<DatabaseConnection>()?;
        let storage = ctx.data::<StorageRuntime>()?;
        let items = MediaService::new(db.clone(), storage.clone())
            .list_own_ready_images(tenant.id, auth.user_id)
            .await
            .map_err(|_| {
                <FieldError as GraphQLError>::internal_error("Image selection is unavailable")
            })?;
        Ok(items
            .into_iter()
            .map(|item| GqlOwnMediaImageChoice {
                id: item.id,
                original_name: item.original_name,
            })
            .collect())
    }

    /// Media usage statistics for the current tenant.
    async fn media_usage(&self, ctx: &Context<'_>, tenant_id: Uuid) -> Result<MediaUsageStats> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_media_permission(ctx, tenant_id, Action::List)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let usage = load_media_usage_snapshot(db, tenant_id)
            .await
            .map_err(|error| async_graphql::Error::new(error.to_string()))?;

        Ok(MediaUsageStats {
            tenant_id: usage.tenant_id,
            file_count: usage.file_count,
            total_bytes: usage.total_bytes,
        })
    }

    /// List media assets for the current tenant, optionally only ready public image candidates.
    async fn media(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        #[graphql(default)] pagination: PaginationInput,
        #[graphql(default)] public_images_only: bool,
        filename_search: Option<String>,
    ) -> Result<GqlMediaList> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let tenant_id = match tenant_id {
            Some(tenant_id) => tenant_id,
            None => ctx.data::<TenantContext>()?.id,
        };
        require_media_permission(ctx, tenant_id, Action::List)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let storage = ctx.data::<StorageRuntime>()?;

        let service = MediaService::new(db.clone(), storage.clone());
        let (offset, limit) = pagination.normalize()?;
        let (items, total) = service
            .list_with_filters(
                tenant_id,
                limit as u64,
                offset as u64,
                public_images_only,
                filename_search.as_deref(),
            )
            .await
            .map_err(|error| match error {
                crate::MediaError::InvalidFilenameSearch => {
                    <FieldError as GraphQLError>::bad_user_input(&error.to_string())
                }
                _ => async_graphql::Error::new(error.to_string()),
            })?;

        Ok(GqlMediaList {
            items: items.into_iter().map(Into::into).collect(),
            total: total as i64,
        })
    }

    /// Get a single media asset by ID.
    async fn media_item(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<GqlMediaItem>> {
        if id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "media ID cannot be nil",
            ));
        }
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_media_permission(ctx, tenant_id, Action::Read)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let storage = ctx.data::<StorageRuntime>()?;

        let service = MediaService::new(db.clone(), storage.clone());
        match service.get(tenant_id, id).await {
            Ok(item) => Ok(Some(item.into())),
            Err(crate::MediaError::NotFound(_)) => Ok(None),
            Err(error) => Err(async_graphql::Error::new(error.to_string())),
        }
    }

    /// Get all translations for a media asset.
    async fn media_translations(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        media_id: Uuid,
    ) -> Result<Vec<GqlMediaTranslation>> {
        if media_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "media ID cannot be nil",
            ));
        }
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_media_permission(ctx, tenant_id, Action::Read)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let storage = ctx.data::<StorageRuntime>()?;

        let service = MediaService::new(db.clone(), storage.clone());
        let translations = service
            .get_translations(tenant_id, media_id)
            .await
            .map_err(|error| async_graphql::Error::new(error.to_string()))?;

        Ok(translations.into_iter().map(Into::into).collect())
    }
}

fn require_media_permission(
    ctx: &Context<'_>,
    requested_tenant: Uuid,
    action: Action,
) -> Result<()> {
    if requested_tenant.is_nil() {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "tenant ID cannot be nil",
        ));
    }
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    let tenant = ctx.data::<TenantContext>()?;
    if tenant.id.is_nil()
        || auth.tenant_id.is_nil()
        || requested_tenant != tenant.id
        || auth.tenant_id != tenant.id
    {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Media queries must use the current authenticated tenant",
        ));
    }

    let permission = Permission::new(Resource::Media, action);
    if !has_effective_permission(&auth.permissions, &permission) {
        return Err(<FieldError as GraphQLError>::permission_denied(&format!(
            "Permission required: {permission}"
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use rustok_api::{Action, Permission, Resource};

    #[test]
    fn media_query_permissions_distinguish_list_and_read() {
        assert_ne!(
            Permission::new(Resource::Media, Action::List),
            Permission::new(Resource::Media, Action::Read)
        );
    }
}
