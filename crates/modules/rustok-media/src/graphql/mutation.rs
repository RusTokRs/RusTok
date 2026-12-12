use async_graphql::{Context, FieldError, Object, Result};
use rustok_api::Action;
use rustok_api::graphql::{GraphQLError, require_module_enabled};
use rustok_storage::StorageRuntime;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{MediaService, dto::UpsertTranslationInput};

use super::{
    GqlMediaTranslation, MODULE_SLUG, UpsertMediaTranslationInput, authorize_media_tenant,
    media_graphql_error,
};

#[derive(Default)]
pub struct MediaMutation;

#[Object]
impl MediaMutation {
    /// Delete a media asset and remove it from storage.
    async fn delete_media(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        id: Uuid,
    ) -> Result<bool> {
        if id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "media ID cannot be nil",
            ));
        }
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let tenant_id = authorize_media_tenant(ctx, tenant_id, Action::Delete)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let storage = ctx.data::<StorageRuntime>()?;

        let service = MediaService::new(db.clone(), storage.clone());
        service
            .delete(tenant_id, id)
            .await
            .map_err(media_graphql_error)?;
        Ok(true)
    }

    /// Upsert alt-text / title / caption for a given locale.
    async fn upsert_media_translation(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        media_id: Uuid,
        input: UpsertMediaTranslationInput,
    ) -> Result<GqlMediaTranslation> {
        if media_id.is_nil() {
            return Err(<FieldError as GraphQLError>::bad_user_input(
                "media ID cannot be nil",
            ));
        }
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let tenant_id = authorize_media_tenant(ctx, tenant_id, Action::Update)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let storage = ctx.data::<StorageRuntime>()?;

        let service = MediaService::new(db.clone(), storage.clone());
        let translation = service
            .upsert_translation(
                tenant_id,
                media_id,
                UpsertTranslationInput {
                    locale: input.locale,
                    title: input.title,
                    alt_text: input.alt_text,
                    caption: input.caption,
                },
            )
            .await
            .map_err(media_graphql_error)?;

        Ok(translation.into())
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::{Action, Permission, Resource};

    #[test]
    fn media_mutation_permissions_are_action_specific() {
        assert_ne!(
            Permission::new(Resource::Media, Action::Delete),
            Permission::new(Resource::Media, Action::Update)
        );
    }
}
