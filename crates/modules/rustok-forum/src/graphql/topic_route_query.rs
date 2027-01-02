use super::forum_channel_enabled;
use crate::topic_read_transport::validate_forum_read_context;
use async_graphql::{Context, Enum, ErrorExtensions, Object, Result, SimpleObject};
use rustok_api::graphql::require_module_enabled;
use rustok_api::{AuthContext, RequestContext, StorageScope};
use rustok_core::SecurityContext;
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;

use crate::services::ForumTopicRouteTombstoneVisibilityService;
use crate::{
    ForumError, ForumTopicReadOperation, ForumTopicReadTransport, ForumTopicRouteDisposition,
    ForumTopicRouteResolution, ForumTopicRouteService, topic_read_audience_port_context,
};

use super::{ForumGraphqlRuntimeData, GqlForumTopicRouteDescriptor};

const MODULE_SLUG: &str = "forum";

#[derive(Default)]
pub(crate) struct ForumTopicRouteQuery;

#[Object]
impl ForumTopicRouteQuery {
    /// Legacy canonical/redirect-only route query retained for existing clients.
    async fn forum_storefront_topic_route(
        &self,
        ctx: &Context<'_>,
        locale: String,
        short_id: String,
        slug: String,
    ) -> Result<Option<GqlForumStorefrontTopicRouteResolution>> {
        let Some(resolution) =
            resolve_authorized_public_route(ctx, locale, short_id, slug, false).await?
        else {
            return Ok(None);
        };
        map_legacy_public_route_resolution(resolution)
    }

    /// Resolves one storefront topic route and may disclose `GONE` only through the immutable
    /// FORUM-24J public tombstone decision for the current routed channel.
    async fn forum_storefront_topic_route_decision(
        &self,
        ctx: &Context<'_>,
        locale: String,
        short_id: String,
        slug: String,
    ) -> Result<Option<GqlForumStorefrontTopicRouteDecision>> {
        let Some(resolution) =
            resolve_authorized_public_route(ctx, locale, short_id, slug, true).await?
        else {
            return Ok(None);
        };
        map_public_route_decision(resolution).map(Some)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Enum)]
pub enum GqlForumStorefrontTopicRouteDisposition {
    Canonical,
    Redirect,
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumStorefrontTopicRouteResolution {
    pub requested_locale: String,
    pub requested_short_id: String,
    pub requested_slug: String,
    pub disposition: GqlForumStorefrontTopicRouteDisposition,
    pub canonical: GqlForumTopicRouteDescriptor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Enum)]
pub enum GqlForumStorefrontTopicRouteDecisionDisposition {
    Canonical,
    Redirect,
    Gone,
}

#[derive(Clone, Debug, Eq, PartialEq, SimpleObject)]
pub struct GqlForumStorefrontTopicRouteDecision {
    pub requested_locale: String,
    pub requested_short_id: String,
    pub requested_slug: String,
    pub disposition: GqlForumStorefrontTopicRouteDecisionDisposition,
    pub canonical: Option<GqlForumTopicRouteDescriptor>,
}

async fn resolve_authorized_public_route(
    ctx: &Context<'_>,
    locale: String,
    short_id: String,
    slug: String,
    disclose_gone: bool,
) -> Result<Option<ForumTopicRouteResolution>> {
    require_module_enabled(ctx, MODULE_SLUG).await?;

    let db = ctx.data::<DatabaseConnection>()?;
    let (storage, _) = StorageScope::graphql(ctx, None)?;
    validate_forum_read_context(
        storage.for_adapter(),
        ctx.data_opt::<AuthContext>(),
        ctx.data_opt::<RequestContext>(),
    )?;
    let Some(publication) = crate::ForumPublicationLocale::admit_route(
        storage,
        ctx.data_opt::<RequestContext>(),
        ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
        &locale,
    )?
    else {
        return Ok(None);
    };
    let locale = publication.requested().to_owned();
    let default_locale = publication.default_locale();
    if ctx.data_opt::<AuthContext>().is_none()
        && !super::forum_graphql_runtime(ctx)
            .anonymous_reading_allowed(storage.for_adapter())
            .await?
    {
        return Ok(None);
    }
    if !forum_channel_enabled(ctx).await? {
        return Ok(None);
    }

    let route_service = ForumTopicRouteService::new(db.clone());
    let resolution = match route_service
        .resolve(storage, &locale, &short_id, &slug)
        .await
    {
        Ok(resolution) => resolution,
        Err(ForumError::TopicNotFound(_))
        | Err(ForumError::TopicDeleted)
        | Err(ForumError::TopicRouteNotFound) => return Ok(None),
        Err(error) => return Err(error.into()),
    };

    if resolution.disposition == ForumTopicRouteDisposition::Gone {
        if !disclose_gone {
            return Ok(None);
        }
        let topic_id = resolution.requested_topic_id.ok_or_else(|| {
            internal_error(
                "Forum gone route resolution did not provide its historical topic identity",
            )
        })?;
        let disclose = ForumTopicRouteTombstoneVisibilityService::new(db.clone())
            .can_disclose_public_gone(storage, topic_id, public_channel_slug(ctx).as_deref())
            .await?;
        return Ok(disclose.then_some(resolution));
    }

    let Some(resolution) = publication
        .topic_route(&route_service, storage, resolution)
        .await?
    else {
        return Ok(None);
    };
    let canonical = resolution.canonical.as_ref().ok_or_else(|| {
        internal_error("Forum topic route resolution did not provide a canonical target")
    })?;
    let event_bus = ctx.data::<TransactionalEventBus>()?;
    let runtime = ctx
        .data_opt::<ForumGraphqlRuntimeData>()
        .cloned()
        .unwrap_or_default();
    let service = runtime.topic_audience_read_service(db.clone(), event_bus.clone());
    let visible = if let Some(auth) = ctx.data_opt::<AuthContext>() {
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::Graphql,
            ForumTopicReadOperation::SelectedTopic,
            storage.for_adapter(),
            auth,
            ctx.data_opt::<RequestContext>(),
            canonical.locale.as_str(),
        )?;
        service
            .get_authenticated_storefront_visible_with_audience_context(
                storage,
                security,
                audience_context,
                canonical.topic_id,
                Some(default_locale),
            )
            .await
    } else {
        service
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                canonical.topic_id,
                canonical.locale.as_str(),
                Some(default_locale),
                public_channel_slug(ctx).as_deref(),
            )
            .await
    };
    match visible {
        Ok(Some(topic))
            if topic.id == canonical.topic_id
                && topic.effective_locale == canonical.locale
                && publication
                    .matches_canonical(&topic.effective_locale, &topic.available_locales) =>
        {
            Ok(Some(resolution))
        }
        Ok(Some(_)) => Ok(None),
        Ok(None)
        | Err(ForumError::TopicNotFound(_))
        | Err(ForumError::TopicDeleted)
        | Err(ForumError::TopicRouteNotFound) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn map_legacy_public_route_resolution(
    resolution: ForumTopicRouteResolution,
) -> Result<Option<GqlForumStorefrontTopicRouteResolution>> {
    let disposition = match resolution.disposition {
        ForumTopicRouteDisposition::Canonical => GqlForumStorefrontTopicRouteDisposition::Canonical,
        ForumTopicRouteDisposition::Redirect => GqlForumStorefrontTopicRouteDisposition::Redirect,
        ForumTopicRouteDisposition::Gone => return Ok(None),
    };
    let canonical = resolution.canonical.ok_or_else(|| {
        internal_error("Forum topic route resolution did not provide a canonical target")
    })?;

    Ok(Some(GqlForumStorefrontTopicRouteResolution {
        requested_locale: resolution.requested_locale,
        requested_short_id: resolution.requested_short_id,
        requested_slug: resolution.requested_slug,
        disposition,
        canonical: canonical.into(),
    }))
}

fn map_public_route_decision(
    resolution: ForumTopicRouteResolution,
) -> Result<GqlForumStorefrontTopicRouteDecision> {
    let (disposition, canonical) = match resolution.disposition {
        ForumTopicRouteDisposition::Canonical => (
            GqlForumStorefrontTopicRouteDecisionDisposition::Canonical,
            Some(
                resolution
                    .canonical
                    .ok_or_else(|| {
                        internal_error(
                            "Forum topic route resolution did not provide a canonical target",
                        )
                    })?
                    .into(),
            ),
        ),
        ForumTopicRouteDisposition::Redirect => (
            GqlForumStorefrontTopicRouteDecisionDisposition::Redirect,
            Some(
                resolution
                    .canonical
                    .ok_or_else(|| {
                        internal_error(
                            "Forum topic route resolution did not provide a canonical target",
                        )
                    })?
                    .into(),
            ),
        ),
        ForumTopicRouteDisposition::Gone => {
            if resolution.canonical.is_some() {
                return Err(internal_error(
                    "Forum gone route resolution unexpectedly provided a canonical target",
                ));
            }
            (GqlForumStorefrontTopicRouteDecisionDisposition::Gone, None)
        }
    };

    Ok(GqlForumStorefrontTopicRouteDecision {
        requested_locale: resolution.requested_locale,
        requested_short_id: resolution.requested_short_id,
        requested_slug: resolution.requested_slug,
        disposition,
        canonical,
    })
}

fn internal_error(message: &'static str) -> async_graphql::Error {
    async_graphql::Error::new(message)
        .extend_with(|_, extension| extension.set("code", "INTERNAL_SERVER_ERROR"))
}

fn public_channel_slug(ctx: &Context<'_>) -> Option<String> {
    ctx.data_opt::<RequestContext>()
        .and_then(|request| request.channel_slug.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ForumTopicRouteDescriptor;
    use uuid::Uuid;

    fn descriptor() -> ForumTopicRouteDescriptor {
        ForumTopicRouteDescriptor {
            topic_id: Uuid::parse_str("00000000-0000-4000-8000-000000000001").expect("topic id"),
            locale: "en".to_string(),
            short_id: "0000000000000000".to_string(),
            slug: "welcome".to_string(),
            path: "/en/forum/t/0000000000000000/welcome".to_string(),
        }
    }

    fn resolution(
        disposition: ForumTopicRouteDisposition,
        canonical: Option<ForumTopicRouteDescriptor>,
    ) -> ForumTopicRouteResolution {
        ForumTopicRouteResolution {
            requested_locale: "en".to_string(),
            requested_short_id: "0000000000000000".to_string(),
            requested_slug: "old-welcome".to_string(),
            requested_topic_id: Some(
                Uuid::parse_str("00000000-0000-4000-8000-000000000001").expect("topic id"),
            ),
            disposition,
            canonical,
            alias_id: None,
        }
    }

    #[test]
    fn legacy_mapping_keeps_canonical_and_redirect_only() {
        let canonical = map_legacy_public_route_resolution(resolution(
            ForumTopicRouteDisposition::Canonical,
            Some(descriptor()),
        ))
        .expect("canonical mapping")
        .expect("canonical result");
        assert_eq!(
            canonical.disposition,
            GqlForumStorefrontTopicRouteDisposition::Canonical
        );

        assert!(
            map_legacy_public_route_resolution(resolution(ForumTopicRouteDisposition::Gone, None,))
                .expect("gone mapping")
                .is_none()
        );
    }

    #[test]
    fn decision_mapping_exposes_authorized_gone_without_canonical_target() {
        let gone = map_public_route_decision(resolution(ForumTopicRouteDisposition::Gone, None))
            .expect("gone decision");
        assert_eq!(
            gone.disposition,
            GqlForumStorefrontTopicRouteDecisionDisposition::Gone
        );
        assert!(gone.canonical.is_none());
    }

    #[test]
    fn disclosed_nonterminal_decisions_require_canonical_target() {
        assert!(
            map_public_route_decision(resolution(ForumTopicRouteDisposition::Redirect, None,))
                .is_err()
        );
    }
}
