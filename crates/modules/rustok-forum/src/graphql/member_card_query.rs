use async_graphql::{Context, FieldError, Object, Result, SimpleObject};
use rustok_api::{
    AuthContext, Permission, RequestContext, StorageScope,
    graphql::{GraphQLError, require_module_enabled},
    has_any_effective_permission,
};
use rustok_profiles_ports::{GqlProfileSummary, ProfileSummaryAudience};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::services::user_stats::{ForumMemberCard, ForumMemberCardService, ForumMemberStats};

pub use crate::services::user_stats::MAX_FORUM_MEMBER_CARD_USER_IDS;

const MODULE_SLUG: &str = "forum";

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumMemberStats {
    pub topic_count: i32,
    pub reply_count: i32,
    pub solution_count: i32,
}

#[derive(Clone, Debug, SimpleObject)]
pub struct GqlForumMemberCard {
    pub user_id: Uuid,
    pub profile: GqlProfileSummary,
    pub forum_stats: GqlForumMemberStats,
    pub avatar_url: Option<String>,
}

#[derive(Default)]
pub struct ForumMemberCardQuery;

#[Object]
impl ForumMemberCardQuery {
    async fn forum_member_cards(
        &self,
        ctx: &Context<'_>,
        user_ids: Vec<Uuid>,
        locale: Option<String>,
    ) -> Result<Vec<GqlForumMemberCard>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        require_member_card_permission(ctx)?;

        let db = ctx.data::<DatabaseConnection>()?;
        let (storage, _) = StorageScope::graphql(ctx, None)?;
        let request = ctx.data_opt::<RequestContext>();
        crate::topic_read_transport::validate_forum_read_context(
            storage.for_adapter(),
            ctx.data_opt::<AuthContext>(),
            request,
        )?;
        let Some(publication) = crate::ForumPublicationLocale::admit(
            storage,
            request,
            ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
            locale.as_deref(),
        ) else {
            return Ok(Vec::new());
        };
        super::require_public_forum_channel_enabled(ctx).await?;
        let service = super::forum_graphql_runtime(ctx).member_card_service(db.clone());
        let requested_user_ids = ForumMemberCardService::normalize_user_ids(&user_ids)?;
        if requested_user_ids.is_empty() {
            return Ok(Vec::new());
        }

        // The host binds the trusted request audience; detached schemas may
        // only ask for anonymous presentation.
        let audience = ctx
            .data_opt::<ProfileSummaryAudience>()
            .copied()
            .unwrap_or(ProfileSummaryAudience::Anonymous);
        if audience.actor_id().is_some_and(|actor| {
            ctx.data_opt::<AuthContext>()
                .is_none_or(|auth| auth.user_id != actor)
        }) {
            return Err(
                crate::ForumError::forbidden("Forum member-card audience actor mismatch").into(),
            );
        }
        let cards = service
            .read_for_audience(storage, audience, &requested_user_ids, &publication)
            .await?;

        Ok(cards.into_iter().map(map_member_card).collect())
    }
}

fn require_member_card_permission(ctx: &Context<'_>) -> Result<()> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    if !has_any_effective_permission(&auth.permissions, &[Permission::FORUM_TOPICS_READ]) {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Permission denied: forum_topics:read required for member cards",
        ));
    }
    Ok(())
}

fn map_member_card(card: ForumMemberCard) -> GqlForumMemberCard {
    GqlForumMemberCard {
        user_id: card.user_id,
        profile: card.profile.into(),
        forum_stats: map_member_stats(card.forum_stats),
        avatar_url: card.avatar_url,
    }
}

fn map_member_stats(stats: ForumMemberStats) -> GqlForumMemberStats {
    GqlForumMemberStats {
        topic_count: stats.topic_count,
        reply_count: stats.reply_count,
        solution_count: stats.solution_count,
    }
}
