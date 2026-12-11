use async_graphql::{Context, Enum, InputObject, Object, Result, SimpleObject};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{Permission, TenantContext};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::topic_read_transport::{
    ForumTopicReadOperation, ForumTopicReadTransport, topic_read_audience_port_context,
};
use crate::{
    ForumQuoteReferenceInput, ForumQuoteTargetKindInput, ForumRelationSnapshotResponse,
    SetForumQuotesInput,
};

const MODULE_SLUG: &str = "forum";

#[derive(Enum, Copy, Clone, Eq, PartialEq)]
pub enum GqlForumQuoteTargetKind {
    Topic,
    Reply,
}

#[derive(InputObject)]
pub struct GqlForumQuoteReferenceInput {
    pub target_kind: GqlForumQuoteTargetKind,
    pub target_id: Uuid,
    pub revision_id: i64,
}

#[derive(InputObject)]
pub struct SetForumQuoteRelationsInput {
    pub locale: String,
    pub quotes: Vec<GqlForumQuoteReferenceInput>,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumRelationQuote {
    pub target_kind: String,
    pub target_id: Uuid,
    pub revision_id: i64,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumRelationSnapshot {
    pub revision_id: i64,
    pub target_kind: String,
    pub target_id: Uuid,
    pub locale: String,
    pub user_ids: Vec<Uuid>,
    pub audiences: Vec<String>,
    pub quotes: Vec<GqlForumRelationQuote>,
    pub created_at: String,
}

#[derive(Default)]
pub struct ForumQuoteCommandMutation;

#[Object]
impl ForumQuoteCommandMutation {
    async fn set_forum_topic_quotes(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        topic_id: Uuid,
        input: SetForumQuoteRelationsInput,
    ) -> Result<GqlForumRelationSnapshot> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_TOPICS_UPDATE],
            "Permission denied: forum_topics:update required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = super::resolve_tenant_scope(tenant, tenant_id)?;
        let request = ctx.data_opt::<rustok_api::RequestContext>();
        let quote_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::QuoteTarget,
            tenant_id,
            auth,
            request,
            request
                .map(|r| r.locale.as_str())
                .filter(|l| !l.trim().is_empty())
                .unwrap_or(tenant.default_locale.as_str()),
        )?;
        let response = super::forum_graphql_runtime(ctx)
            .quote_command_service(db.clone())
            .with_quote_audience_context(quote_context)
            .set_topic_quotes(
                tenant_id,
                topic_id,
                rustok_core::SecurityContext::from_permission_snapshot(
                    Some(auth.user_id),
                    &auth.permissions,
                ),
                map_input(input),
            )
            .await?;
        Ok(map_response(response))
    }

    async fn set_forum_reply_quotes(
        &self,
        ctx: &Context<'_>,
        tenant_id: Option<Uuid>,
        reply_id: Uuid,
        input: SetForumQuoteRelationsInput,
    ) -> Result<GqlForumRelationSnapshot> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let auth = super::require_forum_permission(
            ctx,
            &[Permission::FORUM_REPLIES_UPDATE],
            "Permission denied: forum_replies:update required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let tenant_id = super::resolve_tenant_scope(tenant, tenant_id)?;
        let request = ctx.data_opt::<rustok_api::RequestContext>();
        let quote_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::QuoteTarget,
            tenant_id,
            auth,
            request,
            request
                .map(|r| r.locale.as_str())
                .filter(|l| !l.trim().is_empty())
                .unwrap_or(tenant.default_locale.as_str()),
        )?;
        let response = super::forum_graphql_runtime(ctx)
            .quote_command_service(db.clone())
            .with_quote_audience_context(quote_context)
            .set_reply_quotes(
                tenant_id,
                reply_id,
                rustok_core::SecurityContext::from_permission_snapshot(
                    Some(auth.user_id),
                    &auth.permissions,
                ),
                map_input(input),
            )
            .await?;
        Ok(map_response(response))
    }
}

fn map_input(input: SetForumQuoteRelationsInput) -> SetForumQuotesInput {
    SetForumQuotesInput {
        locale: input.locale,
        quotes: input
            .quotes
            .into_iter()
            .map(|quote| ForumQuoteReferenceInput {
                target_kind: match quote.target_kind {
                    GqlForumQuoteTargetKind::Topic => ForumQuoteTargetKindInput::Topic,
                    GqlForumQuoteTargetKind::Reply => ForumQuoteTargetKindInput::Reply,
                },
                target_id: quote.target_id,
                revision_id: quote.revision_id,
            })
            .collect(),
    }
}

fn map_response(response: ForumRelationSnapshotResponse) -> GqlForumRelationSnapshot {
    GqlForumRelationSnapshot {
        revision_id: response.revision_id,
        target_kind: response.target_kind,
        target_id: response.target_id,
        locale: response.locale,
        user_ids: response.user_ids,
        audiences: response.audiences,
        quotes: response
            .quotes
            .into_iter()
            .map(|quote| GqlForumRelationQuote {
                target_kind: quote.target_kind,
                target_id: quote.target_id,
                revision_id: quote.revision_id,
            })
            .collect(),
        created_at: response.created_at,
    }
}
