use async_graphql::{Context, InputObject, Object, Result, SimpleObject};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{Permission, StorageScope};
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{ForumReplyRangeMoveResult, ForumReplyRangeMoveService, MoveForumReplyRangeInput};

const MODULE_SLUG: &str = "forum";

#[derive(Default)]
pub(crate) struct ForumTopicReplyRangeMoveMutation;

#[Object]
impl ForumTopicReplyRangeMoveMutation {
    async fn move_forum_topic_reply_range(
        &self,
        ctx: &Context<'_>,
        source_topic_id: Uuid,
        input: MoveForumTopicReplyRangeGraphqlInput,
    ) -> Result<GqlForumReplyRangeMove> {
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
        let result = ForumReplyRangeMoveService::new(db.clone(), event_bus.clone(), storage)
            .with_taxonomy_port(runtime.taxonomy_port())
            .move_reply_range(
                source_topic_id,
                rustok_core::SecurityContext::from_permission_snapshot(
                    Some(auth.user_id),
                    &auth.permissions,
                ),
                MoveForumReplyRangeInput {
                    operation_id: input.operation_id,
                    target_topic_id: input.target_topic_id,
                    start_position: input.start_position,
                    end_position: input.end_position,
                    reason: input.reason,
                },
            )
            .await?;

        Ok(result.into())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, InputObject)]
pub struct MoveForumTopicReplyRangeGraphqlInput {
    pub operation_id: Uuid,
    pub target_topic_id: Uuid,
    pub start_position: i64,
    pub end_position: i64,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumReplyRangeMove {
    pub operation_id: Uuid,
    pub event_id: Uuid,
    pub source_topic_id: Uuid,
    pub target_topic_id: Uuid,
    pub source_category_id: Uuid,
    pub target_category_id: Uuid,
    pub actor_id: Uuid,
    pub reason: String,
    pub source_start_position: i64,
    pub source_end_position: i64,
    pub target_start_position: i64,
    pub target_end_position: i64,
    pub moved_reply_count: i32,
    pub moved_published_reply_count: i32,
    pub source_resulting_published_reply_count: i32,
    pub target_resulting_published_reply_count: i32,
    pub moved_solution_reply_id: Option<Uuid>,
    pub source_resulting_solution_reply_id: Option<Uuid>,
    pub target_resulting_solution_reply_id: Option<Uuid>,
    pub moved_at: String,
}

impl From<ForumReplyRangeMoveResult> for GqlForumReplyRangeMove {
    fn from(value: ForumReplyRangeMoveResult) -> Self {
        Self {
            operation_id: value.operation_id,
            event_id: value.event_id,
            source_topic_id: value.source_topic_id,
            target_topic_id: value.target_topic_id,
            source_category_id: value.source_category_id,
            target_category_id: value.target_category_id,
            actor_id: value.actor_id,
            reason: value.reason,
            source_start_position: value.source_start_position,
            source_end_position: value.source_end_position,
            target_start_position: value.target_start_position,
            target_end_position: value.target_end_position,
            moved_reply_count: value.moved_reply_count,
            moved_published_reply_count: value.moved_published_reply_count,
            source_resulting_published_reply_count: value.source_resulting_published_reply_count,
            target_resulting_published_reply_count: value.target_resulting_published_reply_count,
            moved_solution_reply_id: value.moved_solution_reply_id,
            source_resulting_solution_reply_id: value.source_resulting_solution_reply_id,
            target_resulting_solution_reply_id: value.target_resulting_solution_reply_id,
            moved_at: value.moved_at.to_rfc3339(),
        }
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::{Permission, has_any_effective_permission};

    #[test]
    fn reply_range_transport_requires_topic_manage_permission() {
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
