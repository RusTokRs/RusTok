use std::time::Duration;

use async_graphql::{Context, InputObject, MaybeUndefined, Object, Result, SimpleObject};
use rustok_api::{
    Action, AuthContext, Permission, PortActor, PortContext, RequestContext, Resource,
    TenantContext,
    graphql::{require_module_enabled, resolve_graphql_locale},
    has_effective_permission,
};
use rustok_core::{PermissionScope, SecurityContext, events::TransactionalEventBus};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::category_images::{
    ForumCategoryVisualScope, ForumCategoryVisualService, ForumCategoryVisualSnapshot,
    ForumCategoryVisualWrite,
};

#[derive(Default)]
pub(crate) struct ForumCategoryVisualQuery;

#[Object]
impl ForumCategoryVisualQuery {
    async fn forum_category_visuals(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        category_id: Uuid,
    ) -> Result<GqlForumCategoryVisuals> {
        require_module_enabled(ctx, "forum").await?;
        require_module_enabled(ctx, "taxonomy").await?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_CATEGORIES_READ, Permission::TAXONOMY_READ],
            "Category presentation read permission required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = super::resolve_tenant_scope(tenant, tenant_id)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let runtime = super::forum_graphql_runtime(ctx);
        let service = ForumCategoryVisualService::new(db.clone(), runtime.taxonomy_port());
        let snapshot = service.read(tenant_id, category_id, auth).await?;
        Ok(present_visuals(
            tenant_id,
            snapshot,
            auth,
            require_module_enabled(ctx, "media").await.is_ok(),
        ))
    }
}

#[derive(Default)]
pub(crate) struct ForumCategoryVisualMutation;

#[Object]
impl ForumCategoryVisualMutation {
    async fn set_forum_category_visuals(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        category_id: Uuid,
        input: SetForumCategoryVisualsInput,
    ) -> Result<GqlForumCategoryVisuals> {
        require_module_enabled(ctx, "forum").await?;
        require_module_enabled(ctx, "taxonomy").await?;
        let auth = super::require_forum_permission(
            ctx,
            &[
                Permission::FORUM_CATEGORIES_UPDATE,
                Permission::TAXONOMY_UPDATE,
            ],
            "Category presentation update permission required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = super::resolve_tenant_scope(tenant, tenant_id)?;
        let db = ctx.data::<DatabaseConnection>()?;
        let runtime = super::forum_graphql_runtime(ctx);
        let service = ForumCategoryVisualService::new(db.clone(), runtime.taxonomy_port());
        let revision = input
            .expected_revision
            .parse::<i64>()
            .ok()
            .filter(|value| *value >= 0)
            .ok_or_else(|| {
                async_graphql::Error::new("Category presentation revision is invalid")
            })?;
        let image_media_id = explicit_slot(input.image_media_id)?;
        let cover_media_id = explicit_slot(input.cover_media_id)?;
        let media_enabled = require_module_enabled(ctx, "media").await.is_ok();
        let media_allowed =
            media_enabled && has_effective_permission(&auth.permissions, &Permission::MEDIA_READ);
        let locale = resolve_graphql_locale(ctx, None);
        let mut context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            locale,
            format!("forum-category-visuals-{}", Uuid::new_v4()),
        )
        .with_deadline(Duration::from_secs(5));
        if let Some(channel) = ctx
            .data_opt::<RequestContext>()
            .and_then(|request| request.channel_slug.as_ref())
        {
            context = context.with_channel(channel.clone());
        }
        let scope = ForumCategoryVisualScope {
            tenant_id,
            security: SecurityContext::from_permission_snapshot(
                Some(auth.user_id),
                &auth.permissions,
            ),
            media: if media_allowed {
                runtime.public_image_provider()
            } else {
                None
            },
            context,
            events: ctx.data_opt::<TransactionalEventBus>().cloned(),
        };
        let snapshot = service
            .write(
                scope,
                category_id,
                auth,
                ForumCategoryVisualWrite {
                    image_media_id,
                    cover_media_id,
                    expected_revision: revision,
                },
            )
            .await?;
        Ok(present_visuals(tenant_id, snapshot, auth, media_enabled))
    }
}

#[derive(InputObject)]
pub struct SetForumCategoryVisualsInput {
    /// These slots are a full replacement; null clears a slot.
    pub image_media_id: MaybeUndefined<Uuid>,
    pub cover_media_id: MaybeUndefined<Uuid>,
    pub expected_revision: String,
}

#[derive(SimpleObject)]
pub struct GqlForumCategoryVisuals {
    pub tenant_id: Uuid,
    pub category_id: Uuid,
    pub image_media_id: Option<Uuid>,
    pub cover_media_id: Option<Uuid>,
    pub revision: String,
    pub can_edit: bool,
    pub can_choose: bool,
    pub can_preview: bool,
}

fn explicit_slot(slot: MaybeUndefined<Uuid>) -> Result<Option<Uuid>> {
    match slot {
        MaybeUndefined::Value(id) => Ok(Some(id)),
        MaybeUndefined::Null => Ok(None),
        MaybeUndefined::Undefined => Err(async_graphql::Error::new(
            "Both category image slots must be specified explicitly",
        )),
    }
}

fn present_visuals(
    tenant_id: Uuid,
    value: ForumCategoryVisualSnapshot,
    auth: &AuthContext,
    media_enabled: bool,
) -> GqlForumCategoryVisuals {
    let security = SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
    let can_edit = auth.is_human_user_principal()
        && security.get_scope(Resource::ForumCategories, Action::Update) == PermissionScope::All
        && security.get_scope(Resource::Taxonomy, Action::Update) == PermissionScope::All;
    let can_preview =
        media_enabled && has_effective_permission(&auth.permissions, &Permission::MEDIA_READ);
    let can_choose = can_edit
        && can_preview
        && has_effective_permission(&auth.permissions, &Permission::MEDIA_LIST);
    GqlForumCategoryVisuals {
        tenant_id,
        category_id: value.category_id,
        image_media_id: value.image_media_id,
        cover_media_id: value.cover_media_id,
        revision: value.revision.to_string(),
        can_edit,
        can_choose,
        can_preview,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_visual_slots_distinguish_explicit_clear_from_omission() {
        let id = Uuid::new_v4();
        assert!(explicit_slot(MaybeUndefined::Undefined).is_err());
        assert_eq!(explicit_slot(MaybeUndefined::Null).unwrap(), None);
        assert_eq!(explicit_slot(MaybeUndefined::Value(id)).unwrap(), Some(id));
    }
}
