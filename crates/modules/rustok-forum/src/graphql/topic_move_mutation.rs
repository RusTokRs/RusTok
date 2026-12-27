use async_graphql::{Context, InputObject, Object, Result, SimpleObject};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{Permission, StorageScope};
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{ForumTopicMoveResult, ForumTopicMoveService, MoveForumTopicInput};

const MODULE_SLUG: &str = "forum";

#[derive(Default)]
pub(crate) struct ForumTopicMoveMutation;

#[Object]
impl ForumTopicMoveMutation {
    async fn move_forum_topic(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,
        input: MoveForumTopicGraphqlInput,
    ) -> Result<GqlForumTopicMove> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let event_bus = ctx.data::<TransactionalEventBus>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_MANAGE],
            "Permission denied: forum_topics:manage required",
        )?;
        let (storage, _) = StorageScope::graphql(ctx, None)?;
        let runtime = ctx.data::<super::ForumGraphqlRuntimeData>()?;
        let result = ForumTopicMoveService::new(db.clone(), event_bus.clone(), storage)
            .with_taxonomy_port(runtime.taxonomy_port())
            .move_topic(
                topic_id,
                rustok_core::SecurityContext::from_permission_snapshot(
                    Some(auth.user_id),
                    &auth.permissions,
                ),
                MoveForumTopicInput {
                    operation_id: input.operation_id,
                    target_category_id: input.target_category_id,
                    reason: input.reason,
                },
            )
            .await?;

        Ok(result.into())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, InputObject)]
pub struct MoveForumTopicGraphqlInput {
    pub operation_id: Uuid,
    pub target_category_id: Uuid,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumTopicMove {
    pub operation_id: Uuid,
    pub event_id: Uuid,
    pub topic_id: Uuid,
    pub source_category_id: Uuid,
    pub target_category_id: Uuid,
    pub actor_id: Uuid,
    pub reason: String,
    pub published_reply_count: i32,
    pub moved_at: String,
}

impl From<ForumTopicMoveResult> for GqlForumTopicMove {
    fn from(value: ForumTopicMoveResult) -> Self {
        Self {
            operation_id: value.operation_id,
            event_id: value.event_id,
            topic_id: value.topic_id,
            source_category_id: value.source_category_id,
            target_category_id: value.target_category_id,
            actor_id: value.actor_id,
            reason: value.reason,
            published_reply_count: value.published_reply_count,
            moved_at: value.moved_at.to_rfc3339(),
        }
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::{Permission, has_any_effective_permission};

    #[test]
    fn move_transport_requires_topic_manage_permission() {
        assert!(!has_any_effective_permission(
            &[Permission::FORUM_TOPICS_READ],
            &[Permission::FORUM_TOPICS_MANAGE]
        ));
        assert!(has_any_effective_permission(
            &[Permission::FORUM_TOPICS_MANAGE],
            &[Permission::FORUM_TOPICS_MANAGE]
        ));
    }
}
