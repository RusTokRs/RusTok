use async_graphql::{Context, InputObject, Object, Result, SimpleObject};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{AuthContext, Permission, StorageScope};
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{ForkForumReplyBranchInput, ForumTopicForkResult, ForumTopicForkService};

const MODULE_SLUG: &str = "forum";

#[derive(Default)]
pub(crate) struct ForumTopicForkMutation;

#[Object]
impl ForumTopicForkMutation {
    async fn fork_forum_topic_reply_branch(
        &self,
        ctx: &Context<'_>,
        source_topic_id: Uuid,
        input: ForkForumTopicReplyBranchGraphqlInput,
    ) -> Result<GqlForumTopicFork> {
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

        execute_fork_forum_topic_reply_branch(
            runtime,
            db,
            event_bus,
            storage,
            auth,
            source_topic_id,
            input,
        )
        .await
    }
}

async fn execute_fork_forum_topic_reply_branch(
    runtime: &super::ForumGraphqlRuntimeData,
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    storage: StorageScope,
    auth: &AuthContext,
    source_topic_id: Uuid,
    input: ForkForumTopicReplyBranchGraphqlInput,
) -> Result<GqlForumTopicFork> {
    let result = ForumTopicForkService::new(db.clone(), event_bus.clone())
        .with_taxonomy_port(runtime.taxonomy_port())
        .with_flex_runtime(runtime.flex_runtime())
        .fork_reply_branch(
            storage,
            source_topic_id,
            rustok_core::SecurityContext::from_permission_snapshot(
                Some(auth.user_id),
                &auth.permissions,
            ),
            ForkForumReplyBranchInput {
                operation_id: input.operation_id,
                target_topic_id: input.target_topic_id,
                root_reply_id: input.root_reply_id,
                locale: input.locale,
                title: input.title,
                slug: input.slug,
                reason: input.reason,
            },
        )
        .await?;

    Ok(result.into())
}

#[derive(Clone, Debug, Eq, PartialEq, InputObject)]
pub struct ForkForumTopicReplyBranchGraphqlInput {
    pub operation_id: Uuid,
    pub target_topic_id: Uuid,
    pub root_reply_id: Uuid,
    pub locale: String,
    pub title: String,
    pub slug: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumTopicFork {
    pub operation_id: Uuid,
    pub event_id: Uuid,
    pub source_topic_id: Uuid,
    pub target_topic_id: Uuid,
    pub root_reply_id: Uuid,
    pub category_id: Uuid,
    pub actor_id: Uuid,
    pub reason: String,
    pub copied_reply_count: i32,
    pub copied_published_reply_count: i32,
    pub copied_body_count: i32,
    pub copied_reply_revision_count: i32,
    pub copied_relation_revision_count: i32,
    pub copied_mention_count: i32,
    pub copied_quote_count: i32,
    pub forked_at: String,
}

impl From<ForumTopicForkResult> for GqlForumTopicFork {
    fn from(value: ForumTopicForkResult) -> Self {
        Self {
            operation_id: value.operation_id,
            event_id: value.event_id,
            source_topic_id: value.source_topic_id,
            target_topic_id: value.target_topic_id,
            root_reply_id: value.root_reply_id,
            category_id: value.category_id,
            actor_id: value.actor_id,
            reason: value.reason,
            copied_reply_count: value.copied_reply_count,
            copied_published_reply_count: value.copied_published_reply_count,
            copied_body_count: value.copied_body_count,
            copied_reply_revision_count: value.copied_reply_revision_count,
            copied_relation_revision_count: value.copied_relation_revision_count,
            copied_mention_count: value.copied_mention_count,
            copied_quote_count: value.copied_quote_count,
            forked_at: value.forked_at.to_rfc3339(),
        }
    }
}

#[cfg(test)]
mod tests {
    use rustok_api::{Permission, has_any_effective_permission};

    #[test]
    fn fork_transport_requires_topic_manage_permission() {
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
