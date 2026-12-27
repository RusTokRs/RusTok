mod author_profiles;
mod category_command_mutation;
mod category_lifecycle_mutation;
mod category_policy;
mod category_route_query;
mod category_tree_query;
mod category_visuals;
mod connection;
mod content_commands;
mod error_extension;
mod member_card_query;
mod mention_reconciliation_query;
mod mutation;
#[path = "query_runtime.rs"]
mod query;
mod quote_commands;
mod quote_query;
mod read_state;
mod reconciliation_query;
mod reply_audience_query;
mod runtime_data;
mod storefront_audience_topic;
mod storefront_audience_topics;
mod storefront_read_state;
mod subscription_reconciliation_query;
mod topic_cover_editor;
mod topic_fork_mutation;
mod topic_merge_mutation;
mod topic_move_mutation;
mod topic_reply_range_move_mutation;
mod topic_route_query;
mod topic_slug_rename_mutation;
mod topic_split_mutation;
mod types;

use async_graphql::{ErrorExtensions, MergedObject};

pub use category_command_mutation::{
    GqlForumCategoryMove, GqlForumCategoryPlacement, GqlForumCategorySiblingOrder,
    MoveForumCategoryInput, ReorderForumCategorySiblingsInput,
};
pub use category_lifecycle_mutation::GqlForumCategorySubtreeLifecycle;
pub use category_policy::{GqlForumCategoryTopicPolicy, UpdateForumCategoryTopicPolicyInput};
pub use category_route_query::{
    GqlForumStorefrontCategoryRouteDescriptor, GqlForumStorefrontCategoryRouteDisposition,
    GqlForumStorefrontCategoryRouteResolution,
};
pub use category_tree_query::{
    GqlForumCategoryBreadcrumb, GqlForumCategoryTree, GqlForumCategoryTreeNode,
};
pub use connection::*;
pub use content_commands::{
    CreateForumReplyWithQuotesInput, CreateForumTopicWithQuotesInput,
    UpdateForumReplyWithQuotesInput, UpdateForumTopicWithQuotesInput,
};
pub use error_extension::ForumGraphqlErrorExtension;
pub use member_card_query::{
    GqlForumMemberCard, GqlForumMemberStats, MAX_FORUM_MEMBER_CARD_USER_IDS,
};
pub use mention_reconciliation_query::{GqlForumMentionDrift, GqlForumMentionReconciliationReport};
pub use quote_commands::{
    GqlForumQuoteReferenceInput, GqlForumQuoteTargetKind, GqlForumRelationQuote,
    GqlForumRelationSnapshot, SetForumQuoteRelationsInput,
};
pub use quote_query::GqlForumQuoteContent;
pub use read_state::*;
pub use reconciliation_query::{
    GqlForumAttachmentHoldDrift, GqlForumAttachmentHoldReconciliationReport, GqlForumCounterDrift,
    GqlForumCounterReconciliationReport, GqlForumNotificationReconciliationStatus,
    GqlForumSolutionDrift, GqlForumSolutionReconciliationReport,
};
pub use runtime_data::{ForumGraphqlRuntimeData, ForumGraphqlRuntimeError, attach_schema_data};
pub use storefront_read_state::*;
pub use subscription_reconciliation_query::{
    GqlForumSubscriptionCursor, GqlForumSubscriptionDrift, GqlForumSubscriptionReconciliationReport,
};
pub use topic_fork_mutation::{ForkForumTopicReplyBranchGraphqlInput, GqlForumTopicFork};
pub use topic_merge_mutation::{
    GqlForumTopicMerge, GqlForumTopicMergeSolutionResolution, MergeForumTopicGraphqlInput,
    ResolveForumTopicMergeSolutionGraphqlInput,
};
pub use topic_move_mutation::{GqlForumTopicMove, MoveForumTopicGraphqlInput};
pub use topic_reply_range_move_mutation::{
    GqlForumReplyRangeMove, MoveForumTopicReplyRangeGraphqlInput,
};
pub use topic_route_query::{
    GqlForumStorefrontTopicRouteDecision, GqlForumStorefrontTopicRouteDecisionDisposition,
    GqlForumStorefrontTopicRouteDisposition, GqlForumStorefrontTopicRouteResolution,
};
pub use topic_slug_rename_mutation::{
    GqlForumTopicRouteDescriptor, GqlForumTopicSlugRename, RenameForumTopicSlugGraphqlInput,
};
pub use topic_split_mutation::{GqlForumTopicSplit, SplitForumTopicRepliesGraphqlInput};
pub use types::*;

#[derive(MergedObject, Default)]
pub struct ForumQuery(
    query::ForumContentQuery,
    category_tree_query::ForumCategoryTreeQuery,
    category_policy::ForumCategoryTopicPolicyQuery,
    category_visuals::ForumCategoryVisualQuery,
    category_route_query::ForumCategoryRouteQuery,
    read_state::ForumReadStateQuery,
    reconciliation_query::ForumReconciliationQuery,
    subscription_reconciliation_query::ForumSubscriptionReconciliationQuery,
    mention_reconciliation_query::ForumMentionReconciliationQuery,
    member_card_query::ForumMemberCardQuery,
    reply_audience_query::ForumReplyAudienceQuery,
    storefront_read_state::ForumStorefrontReadStateQuery,
    storefront_audience_topic::ForumStorefrontAudienceTopicQuery,
    topic_cover_editor::ForumTopicCoverQuery,
    storefront_audience_topics::ForumStorefrontAudienceTopicsQuery,
    topic_route_query::ForumTopicRouteQuery,
    quote_query::ForumQuoteContentQuery,
);

#[derive(MergedObject, Default)]
pub struct ForumMutation(
    mutation::ForumContentMutation,
    category_command_mutation::ForumCategoryCommandMutation,
    category_visuals::ForumCategoryVisualMutation,
    category_lifecycle_mutation::ForumCategoryLifecycleMutation,
    category_policy::ForumCategoryTopicPolicyMutation,
    quote_commands::ForumQuoteCommandMutation,
    content_commands::ForumContentCommandMutation,
    read_state::ForumReadStateMutation,
    storefront_read_state::ForumStorefrontReadStateMutation,
    topic_cover_editor::ForumTopicCoverMutation,
    topic_fork_mutation::ForumTopicForkMutation,
    topic_merge_mutation::ForumTopicMergeMutation,
    topic_move_mutation::ForumTopicMoveMutation,
    topic_reply_range_move_mutation::ForumTopicReplyRangeMoveMutation,
    topic_slug_rename_mutation::ForumTopicSlugRenameMutation,
    topic_split_mutation::ForumTopicSplitMutation,
);

pub(crate) fn forum_graphql_runtime(ctx: &async_graphql::Context<'_>) -> ForumGraphqlRuntimeData {
    ctx.data_opt::<ForumGraphqlRuntimeData>()
        .cloned()
        .unwrap_or_default()
        .with_request_event_bus(ctx.data_opt::<rustok_core::events::TransactionalEventBus>())
}

pub(crate) fn require_forum_permission<'a>(
    ctx: &'a async_graphql::Context<'_>,
    permissions: &[rustok_api::Permission],
    message: &str,
) -> async_graphql::Result<&'a rustok_api::AuthContext> {
    let auth = rustok_api::graphql::require_graphql_auth(ctx, permissions, message)?;
    if auth.tenant_id.is_nil() {
        return Err(
            async_graphql::Error::new("Unauthenticated: tenant ID must not be nil")
                .extend_with(|_, ext| ext.set("code", "UNAUTHENTICATED")),
        );
    }
    if auth.user_id.is_nil() {
        return Err(
            async_graphql::Error::new("Unauthenticated: user ID must not be nil")
                .extend_with(|_, ext| ext.set("code", "UNAUTHENTICATED")),
        );
    }
    Ok(auth)
}

pub(crate) fn resolve_tenant_scope(
    tenant: &rustok_api::TenantContext,
    requested_tenant_id: Option<uuid::Uuid>,
) -> async_graphql::Result<uuid::Uuid> {
    if tenant.id.is_nil() {
        return Err(
            async_graphql::Error::new("Invalid tenant ID: tenant ID must not be nil")
                .extend_with(|_, ext| ext.set("code", "BAD_USER_INPUT")),
        );
    }
    match requested_tenant_id {
        Some(requested_tenant_id) if requested_tenant_id.is_nil() => Err(
            async_graphql::Error::new("Invalid tenant ID: tenant ID must not be nil")
                .extend_with(|_, ext| ext.set("code", "BAD_USER_INPUT")),
        ),
        Some(requested_tenant_id) if requested_tenant_id != tenant.id => Err(
            async_graphql::Error::new("Permission denied: tenant scope mismatch")
                .extend_with(|_, ext| ext.set("code", "FORBIDDEN")),
        ),
        Some(requested_tenant_id) => Ok(requested_tenant_id),
        None => Ok(tenant.id),
    }
}

/// Preserve the published UUID argument errors before platform admission.
fn engagement_storage<'a>(
    ctx: &'a async_graphql::Context<'_>,
    hint: uuid::Uuid,
) -> async_graphql::Result<(rustok_api::StorageScope, &'a str)> {
    request_storage(ctx, Some(hint))
}

fn request_storage<'a>(
    ctx: &'a async_graphql::Context<'_>,
    hint: Option<uuid::Uuid>,
) -> async_graphql::Result<(rustok_api::StorageScope, &'a str)> {
    let active = ctx.data::<rustok_api::TenantContext>()?;
    resolve_tenant_scope(active, hint)?;
    rustok_api::StorageScope::graphql(ctx, hint)
}

/// Resolve the Channel-owned storefront decision from the same host inputs
/// as other owner providers. Route queries turn a denial into absence; content
/// and read-state handlers reject it explicitly, for guests and signed-in users.
pub(crate) async fn forum_channel_enabled(
    ctx: &async_graphql::Context<'_>,
) -> async_graphql::Result<bool> {
    let Some(request) = ctx.data_opt::<rustok_api::RequestContext>() else {
        return Ok(true);
    };
    let tenant = ctx.data::<rustok_api::TenantContext>()?;
    let channels = ctx
        .data_opt::<rustok_api::graphql::GraphqlRuntimeInputs>()
        .map(|inputs| crate::ForumChannelAvailability::from_host(inputs.host()))
        .unwrap_or_default();
    channels
        .for_request(tenant.id, request)
        .await
        .map_err(|error| {
            tracing::warn!(code = %error.code, "forum GraphQL channel admission failed");
            async_graphql::Error::new("Forum channel availability is temporarily unavailable")
                .extend_with(|_, extension| extension.set("code", "INTERNAL_SERVER_ERROR"))
        })
}

pub(crate) async fn require_public_forum_channel_enabled(
    ctx: &async_graphql::Context<'_>,
) -> async_graphql::Result<()> {
    if forum_channel_enabled(ctx).await? {
        Ok(())
    } else {
        Err(
            async_graphql::Error::new("The current Forum channel is unavailable")
                .extend_with(|_, extension| extension.set("code", "FORBIDDEN")),
        )
    }
}
