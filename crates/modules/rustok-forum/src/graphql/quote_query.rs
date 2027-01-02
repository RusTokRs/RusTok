use async_graphql::{Context, Object, Result, SimpleObject};
use rustok_api::{
    AuthContext, Permission, RequestContext, graphql::require_module_enabled, normalize_locale_tag,
};
use rustok_core::security_context_from_access_token;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::topic_read_transport::{
    ForumTopicReadOperation, ForumTopicReadTransport, topic_read_audience_port_context,
    validate_quote_read_context,
};
use crate::{ForumContentTarget, ForumQuoteContentResponse};

use super::GqlForumQuoteTargetKind;

const MODULE_SLUG: &str = "forum";

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumQuoteContent {
    pub target_kind: String,
    pub target_id: Uuid,
    pub revision_id: String,
    pub snapshot_id: String,
    pub locale: String,
    pub title: Option<String>,
    pub content: String,
    pub content_html: String,
    pub content_plain_text: String,
}

impl From<ForumQuoteContentResponse> for GqlForumQuoteContent {
    fn from(value: ForumQuoteContentResponse) -> Self {
        Self {
            target_kind: value.target_kind,
            target_id: value.target_id,
            revision_id: value.revision_id.to_string(),
            snapshot_id: value.snapshot_id.to_string(),
            locale: value.locale,
            title: value.title,
            content: value.content,
            content_html: value.content_html,
            content_plain_text: value.content_plain_text,
        }
    }
}

#[derive(Default)]
pub struct ForumQuoteContentQuery;

#[Object]
impl ForumQuoteContentQuery {
    /// Public/storefront quote resolution. Authenticated viewers still pass
    /// through the same current audience and route-channel checks.
    async fn forum_quote_content(
        &self,
        ctx: &Context<'_>,
        target_kind: GqlForumQuoteTargetKind,
        target_id: Uuid,
        revision_id: String,
        locale: String,
    ) -> Result<Option<GqlForumQuoteContent>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let tenant_id = storage.for_adapter();
        let revision_id = parse_quote_revision_id(&revision_id)?;
        let locale = normalize_locale_tag(&locale)
            .ok_or_else(|| crate::ForumError::Validation("Invalid quote content locale".into()))?;
        let target = content_target(target_kind, target_id);
        let runtime = super::forum_graphql_runtime(ctx);
        let request = ctx.data_opt::<RequestContext>();
        let auth = ctx.data_opt::<AuthContext>();
        validate_quote_read_context(tenant_id, auth, request)?;
        super::require_public_forum_channel_enabled(ctx).await?;
        let Some(publication) = crate::ForumPublicationLocale::admit(
            storage,
            request,
            ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
            Some(&locale),
        ) else {
            return Ok(None);
        };
        let service = runtime
            .quote_content_read_service(db.clone())
            .with_publication_locales(publication.policy());

        let response = if let Some(auth) = auth {
            let context = topic_read_audience_port_context(
                ForumTopicReadTransport::Graphql,
                ForumTopicReadOperation::QuoteTarget,
                tenant_id,
                auth,
                request,
                &locale,
            )?;
            service
                .resolve_authenticated_storefront_visible(
                    tenant_id,
                    security_context_from_access_token(
                        auth.user_id,
                        &auth.grant_type,
                        &auth.permissions,
                    ),
                    context,
                    target,
                    revision_id,
                    &locale,
                )
                .await?
        } else {
            service
                .resolve_public_storefront_visible(
                    tenant_id,
                    target,
                    revision_id,
                    &locale,
                    request.and_then(|request| request.channel_slug.as_deref()),
                )
                .await?
        };
        Ok(response.map(GqlForumQuoteContent::from))
    }

    /// Owner quote resolution for authors and moderators. Historical content
    /// is returned only after current owner visibility has been established.
    async fn forum_quote_content_owner(
        &self,
        ctx: &Context<'_>,
        target_kind: GqlForumQuoteTargetKind,
        target_id: Uuid,
        revision_id: String,
        locale: String,
    ) -> Result<Option<GqlForumQuoteContent>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let db = ctx.data::<DatabaseConnection>()?;
        let (storage, _) = rustok_api::StorageScope::graphql(ctx, None)?;
        let tenant_id = storage.for_adapter();
        let target = content_target(target_kind, target_id);
        let auth = match target_kind {
            GqlForumQuoteTargetKind::Topic => super::require_forum_permission(
                ctx,
                &[Permission::FORUM_TOPICS_READ],
                "Permission denied: forum topic read permission required",
            )?,
            GqlForumQuoteTargetKind::Reply => {
                let auth = super::require_forum_permission(
                    ctx,
                    &[Permission::FORUM_REPLIES_READ],
                    "Permission denied: forum reply read permission required",
                )?;
                super::require_forum_permission(
                    ctx,
                    &[Permission::FORUM_TOPICS_READ],
                    "Permission denied: parent topic read permission required",
                )?;
                auth
            }
        };
        let revision_id = parse_quote_revision_id(&revision_id)?;
        let locale = normalize_locale_tag(&locale)
            .ok_or_else(|| crate::ForumError::Validation("Invalid quote content locale".into()))?;
        let request = ctx.data_opt::<RequestContext>();
        validate_quote_read_context(tenant_id, Some(auth), request)?;
        let context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::QuoteTarget,
            tenant_id,
            auth,
            request,
            &locale,
        )?;
        let response = super::forum_graphql_runtime(ctx)
            .quote_content_read_service(db.clone())
            .resolve_authenticated_owner_visible(
                tenant_id,
                security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                context,
                target,
                revision_id,
                &locale,
            )
            .await?;
        Ok(response.map(GqlForumQuoteContent::from))
    }
}

fn content_target(kind: GqlForumQuoteTargetKind, target_id: Uuid) -> ForumContentTarget {
    match kind {
        GqlForumQuoteTargetKind::Topic => ForumContentTarget::topic(target_id),
        GqlForumQuoteTargetKind::Reply => ForumContentTarget::reply(target_id),
    }
}

fn parse_quote_revision_id(value: &str) -> crate::error::ForumResult<i64> {
    let invalid = || crate::ForumError::Validation("Invalid quote revision ID".into());
    let revision = value.parse::<i64>().map_err(|_| invalid())?;
    if revision <= 0 || revision.to_string() != value {
        return Err(invalid());
    }
    Ok(revision)
}

#[cfg(test)]
mod tests {
    use super::parse_quote_revision_id;

    #[test]
    fn exact_quote_read_accepts_full_positive_i64_decimal_range() {
        assert_eq!(
            parse_quote_revision_id("9223372036854775807").unwrap(),
            i64::MAX
        );
        for invalid in ["", "0", "-1", "+1", "01", " 1", "9223372036854775808"] {
            assert!(parse_quote_revision_id(invalid).is_err(), "{invalid}");
        }
    }
}
