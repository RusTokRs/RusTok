use async_graphql::{Context, InputObject, MaybeUndefined, Object, Result, SimpleObject};
use rustok_api::{
    AuthContext, RequestContext, TenantContext,
    graphql::{require_module_enabled, resolve_graphql_locale},
};
use rustok_core::security_context_from_access_token;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ForumAttachmentRelationRevision, ForumAttachmentRelationService, ForumTopicCoverEdit,
    ForumTopicCoverScope, ForumTopicCoverSnapshot, ForumTopicReadOperation,
    ForumTopicReadTransport, topic_read_audience_port_context,
};

#[derive(SimpleObject)]
struct GqlForumCoverChoice {
    id: Uuid,
    original_name: String,
}

#[derive(SimpleObject)]
struct GqlForumTopicCover {
    media_id: Option<Uuid>,
    cover_url: Option<String>,
    source_revision: String,
    relation_revision: String,
}

impl From<ForumTopicCoverSnapshot> for GqlForumTopicCover {
    fn from(value: ForumTopicCoverSnapshot) -> Self {
        Self {
            media_id: value.media_id,
            cover_url: None,
            source_revision: value.source_revision.to_string(),
            relation_revision: value.relation_revision.value().to_string(),
        }
    }
}

#[derive(SimpleObject)]
struct GqlForumTopicCoverEditor {
    cover: GqlForumTopicCover,
    choices: Vec<GqlForumCoverChoice>,
    can_choose: bool,
}

#[derive(InputObject)]
struct SetForumTopicCoverInput {
    media_id: MaybeUndefined<Uuid>,
    expected_source_revision: String,
    expected_relation_revision: String,
}

impl SetForumTopicCoverInput {
    fn into_edit(self) -> Result<ForumTopicCoverEdit> {
        let media_id = match self.media_id {
            MaybeUndefined::Value(id) if !id.is_nil() => Some(id),
            MaybeUndefined::Null => None,
            _ => {
                return Err(async_graphql::Error::new(
                    "Specify an image or explicit null",
                ));
            }
        };
        let source_revision = self
            .expected_source_revision
            .parse::<u64>()
            .ok()
            .filter(|revision| *revision > 0)
            .ok_or_else(|| async_graphql::Error::new("Invalid topic revision"))?;
        let relation_revision = self
            .expected_relation_revision
            .parse::<i64>()
            .ok()
            .and_then(|revision| ForumAttachmentRelationRevision::new(revision).ok())
            .ok_or_else(|| async_graphql::Error::new("Invalid attachment relation revision"))?;
        Ok(ForumTopicCoverEdit {
            media_id,
            expected_source_revision: source_revision,
            expected_relation_revision: relation_revision,
        })
    }
}

#[derive(Default)]
pub(crate) struct ForumTopicCoverQuery;

#[Object]
impl ForumTopicCoverQuery {
    async fn forum_topic_cover_editor(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,
        locale: String,
    ) -> Result<GqlForumTopicCoverEditor> {
        let (service, scope) = editor(ctx, &locale).await?;
        let cover = service
            .topic_cover_snapshot(&scope, topic_id, &locale)
            .await?;
        let choices = if let Some(provider) = scope.own_images.as_ref() {
            provider
                .0
                .list_own_ready_images(scope.context.clone())
                .await
                .map_err(|_| async_graphql::Error::new("Image selection unavailable"))?
                .into_iter()
                .map(|image| GqlForumCoverChoice {
                    id: image.id,
                    original_name: image.original_name,
                })
                .collect()
        } else {
            Vec::new()
        };
        Ok(GqlForumTopicCoverEditor {
            cover: present_cover(ctx, &scope, cover).await,
            choices,
            can_choose: scope.own_images.is_some(),
        })
    }
}

#[derive(Default)]
pub(crate) struct ForumTopicCoverMutation;

#[Object]
impl ForumTopicCoverMutation {
    async fn set_forum_topic_cover(
        &self,
        ctx: &Context<'_>,
        topic_id: Uuid,
        locale: String,
        input: SetForumTopicCoverInput,
    ) -> Result<GqlForumTopicCover> {
        let (service, scope) = editor(ctx, &locale).await?;
        let snapshot = service
            .set_topic_cover(&scope, topic_id, &locale, input.into_edit()?)
            .await?;
        Ok(present_cover(ctx, &scope, snapshot).await)
    }
}

async fn present_cover(
    ctx: &Context<'_>,
    scope: &ForumTopicCoverScope,
    snapshot: ForumTopicCoverSnapshot,
) -> GqlForumTopicCover {
    let mut result: GqlForumTopicCover = snapshot.into();
    if let Ok(tenant_id) = Uuid::parse_str(&scope.context.tenant_id) {
        result.cover_url = crate::topic_covers::resolve_topic_cover_image(
            super::forum_graphql_runtime(ctx).public_image_provider(),
            tenant_id,
            &scope.context.locale,
            scope.context.channel.as_deref(),
            result.media_id,
        )
        .await;
    }
    result
}

async fn editor(
    ctx: &Context<'_>,
    locale: &str,
) -> Result<(ForumAttachmentRelationService, ForumTopicCoverScope)> {
    require_module_enabled(ctx, "forum").await?;
    require_module_enabled(ctx, "media").await?;
    super::require_public_forum_channel_enabled(ctx).await?;
    let auth = ctx.data::<AuthContext>()?;
    let tenant = ctx.data::<TenantContext>()?;
    if !auth.is_human_user_principal() || auth.tenant_id != tenant.id {
        return Err(async_graphql::Error::new(
            "Topic cover requires a human author",
        ));
    }
    let locale = resolve_graphql_locale(ctx, Some(locale));
    let context = topic_read_audience_port_context(
        ForumTopicReadTransport::Graphql,
        ForumTopicReadOperation::SelectedTopic,
        tenant.id,
        auth,
        ctx.data_opt::<RequestContext>(),
        locale.as_str(),
    )?;
    let security =
        security_context_from_access_token(auth.user_id, &auth.grant_type, &auth.permissions);
    let db = ctx.data::<DatabaseConnection>()?;
    super::forum_graphql_runtime(ctx)
        .topic_cover_editor(db.clone(), security, context)
        .ok_or_else(|| async_graphql::Error::new("Topic cover Media owner unavailable"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_input_requires_explicit_nullable_slot_and_exact_revision_tokens() {
        let input = |media_id| SetForumTopicCoverInput {
            media_id,
            expected_source_revision: "3".to_string(),
            expected_relation_revision: "0".to_string(),
        };
        assert!(input(MaybeUndefined::Undefined).into_edit().is_err());
        let edit = input(MaybeUndefined::Null).into_edit().unwrap();
        assert_eq!(edit.media_id, None);
        assert_eq!(edit.expected_source_revision, 3);
        assert_eq!(
            edit.expected_relation_revision,
            ForumAttachmentRelationRevision::EMPTY
        );
    }
}
