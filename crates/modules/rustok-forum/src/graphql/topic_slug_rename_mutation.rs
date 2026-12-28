use async_graphql::{Context, InputObject, Object, Result, SimpleObject};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{AuthContext, Permission, StorageScope};
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ForumTopicRouteDescriptor, ForumTopicSlugRenameResult, RenameForumTopicSlugInput, TopicService,
};

const MODULE_SLUG: &str = "forum";

#[derive(Default)]
pub(crate) struct ForumTopicSlugRenameMutation;

#[Object]
impl ForumTopicSlugRenameMutation {
    async fn rename_forum_topic_slug(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,
        input: RenameForumTopicSlugGraphqlInput,
    ) -> Result<GqlForumTopicSlugRename> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_UPDATE],
            "Permission denied: forum_topics:update required",
        )?;
        let (storage, _) = StorageScope::graphql(ctx, None)?;

        execute_rename_forum_topic_slug(
            super::forum_graphql_runtime(ctx).topic_service(db.clone(), event_bus.clone()),
            storage,
            auth,
            topic_id,
            input,
        )
        .await
    }
}

async fn execute_rename_forum_topic_slug(
    service: TopicService,
    storage: StorageScope,
    auth: &AuthContext,
    topic_id: Uuid,
    input: RenameForumTopicSlugGraphqlInput,
) -> Result<GqlForumTopicSlugRename> {
    let result = service
        .rename_slug(
            storage,
            topic_id,
            rustok_core::SecurityContext::from_permission_snapshot(
                Some(auth.user_id),
                &auth.permissions,
            ),
            RenameForumTopicSlugInput {
                locale: input.locale,
                slug: input.slug,
            },
        )
        .await?;

    Ok(result.into())
}

#[derive(Clone, Debug, Eq, PartialEq, InputObject)]
pub struct RenameForumTopicSlugGraphqlInput {
    pub locale: String,
    pub slug: String,
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumTopicRouteDescriptor {
    pub topic_id: Uuid,
    pub locale: String,
    pub short_id: String,
    pub slug: String,
    pub path: String,
}

impl From<ForumTopicRouteDescriptor> for GqlForumTopicRouteDescriptor {
    fn from(value: ForumTopicRouteDescriptor) -> Self {
        Self {
            topic_id: value.topic_id,
            locale: value.locale,
            short_id: value.short_id,
            slug: value.slug,
            path: value.path,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumTopicSlugRename {
    pub topic_id: Uuid,
    pub locale: String,
    pub previous_slug: String,
    pub slug: String,
    pub previous_path: String,
    pub canonical: GqlForumTopicRouteDescriptor,
    pub alias_id: Option<Uuid>,
    pub changed: bool,
}

impl From<ForumTopicSlugRenameResult> for GqlForumTopicSlugRename {
    fn from(value: ForumTopicSlugRenameResult) -> Self {
        Self {
            topic_id: value.topic_id,
            locale: value.locale,
            previous_slug: value.previous_slug,
            slug: value.slug,
            previous_path: value.previous_path,
            canonical: value.canonical.into(),
            alias_id: value.alias_id,
            changed: value.changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::{Permission, has_any_effective_permission};

    #[test]
    fn rename_transport_requires_topic_update_permission() {
        assert!(!has_any_effective_permission(
            &[Permission::FORUM_TOPICS_READ],
            &[Permission::FORUM_TOPICS_UPDATE]
        ));
        assert!(has_any_effective_permission(
            &[Permission::FORUM_TOPICS_UPDATE],
            &[Permission::FORUM_TOPICS_UPDATE]
        ));
    }
}
