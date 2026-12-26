//! Implementation of the selected portable Content canonical route port.
//!
//! The route namespace selects the owner. Blog and Forum keep their own redirect
//! tables, and canonical routes are derived from owner identity. A route that no
//! owner recognises, or whose target is missing, resolves to `None`. Owner-table
//! errors are returned, and the resolver never falls back to another owner.

use async_trait::async_trait;
#[cfg(any(feature = "mod-blog", feature = "mod-forum"))]
use rustok_api::PortErrorKind;
#[cfg(feature = "mod-forum")]
use rustok_api::locale::resolve_by_locale;
use rustok_api::{PortError, locale::normalize_locale_code};
#[cfg(feature = "mod-blog")]
use rustok_blog::{BLOG_ROUTE_PREFIX, BlogPostRouteOwner, CANONICAL_POST_ROUTE_LOCALE};
use rustok_content::{ContentError, ContentResult};
use rustok_content_ports::{
    CanonicalRouteResolver, ContentRouteResult, ResolvedContentRoute, normalize_route,
};
#[cfg(feature = "mod-forum")]
use rustok_forum::services::topic_routes::{
    FORUM_ROUTE_PREFIX, ForumTopicRouteOwner, forum_topic_route,
};
#[cfg(feature = "mod-forum")]
use rustok_forum::{TopicStatus, forum_topic, forum_topic_translation};
use sea_orm::DatabaseConnection;
#[cfg(feature = "mod-forum")]
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use uuid::Uuid;

#[cfg(feature = "mod-blog")]
use crate::errors::blog_error_to_content_error;
#[cfg(feature = "mod-forum")]
use crate::errors::forum_error_to_content_error;

#[cfg(feature = "mod-blog")]
const BLOG_SLUG_PARAM: &str = "slug=";
#[cfg(feature = "mod-forum")]
const FORUM_TOPIC_PARAM: &str = "topic=";

#[derive(Debug)]
pub struct OwnerCanonicalRouteResolver {
    db: DatabaseConnection,
}

impl OwnerCanonicalRouteResolver {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    #[cfg(feature = "mod-blog")]
    async fn resolve_blog(
        &self,
        tenant_id: Uuid,
        route: &str,
    ) -> ContentResult<Option<ResolvedContentRoute>> {
        if tenant_id.is_nil() {
            return Err(ContentError::validation("tenant_id must not be nil"));
        }
        if let Some(slug) = route
            .strip_prefix(BLOG_ROUTE_PREFIX)
            .and_then(|query| query.strip_prefix(BLOG_SLUG_PARAM))
        {
            let live_post_id = BlogPostRouteOwner::find_live_post_by_slug(
                &self.db,
                rustok_api::StorageScope::try_from(tenant_id)
                    .map_err(|_| ContentError::validation("Invalid Blog storage binding"))?,
                slug,
            )
            .await
            .map_err(blog_error_to_content_error)?;
            if let Some(post_id) = live_post_id {
                return Ok(Some(ResolvedContentRoute {
                    target_kind: "blog_post".to_string(),
                    target_id: post_id,
                    locale: CANONICAL_POST_ROUTE_LOCALE.to_string(),
                    matched_url: route.to_string(),
                    canonical_url: route.to_string(),
                    redirect_required: false,
                }));
            }
        }

        let Some(redirect) = BlogPostRouteOwner::find_redirect(
            &self.db,
            rustok_api::StorageScope::try_from(tenant_id)
                .map_err(|_| ContentError::validation("Invalid Blog storage binding"))?,
            route,
        )
        .await
        .map_err(blog_error_to_content_error)?
        else {
            return Ok(None);
        };
        let Some(canonical) = self
            .canonical_for_target(tenant_id, &redirect.target_kind, redirect.target_id)
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(ResolvedContentRoute {
            target_kind: redirect.target_kind,
            target_id: redirect.target_id,
            locale: CANONICAL_POST_ROUTE_LOCALE.to_string(),
            matched_url: route.to_string(),
            canonical_url: canonical,
            redirect_required: true,
        }))
    }

    #[cfg(feature = "mod-forum")]
    async fn resolve_forum(
        &self,
        tenant_id: Uuid,
        locale: &str,
        route: &str,
    ) -> ContentResult<Option<ResolvedContentRoute>> {
        if tenant_id.is_nil() {
            return Err(ContentError::validation("tenant_id must not be nil"));
        }

        let redirects = ForumTopicRouteOwner::find_redirects(&self.db, tenant_id, route)
            .await
            .map_err(forum_error_to_content_error)?;
        let resolved = resolve_by_locale(&redirects, locale, |redirect| redirect.locale.as_str());
        if let Some(redirect) = resolved.item {
            let Some(canonical) = self
                .canonical_for_target(tenant_id, &redirect.target_kind, redirect.target_id)
                .await?
            else {
                return Ok(None);
            };
            return Ok(Some(ResolvedContentRoute {
                target_kind: redirect.target_kind.clone(),
                target_id: redirect.target_id,
                locale: resolved.effective_locale,
                matched_url: route.to_string(),
                canonical_url: canonical,
                redirect_required: true,
            }));
        }

        if let Some(raw_id) = route
            .strip_prefix(FORUM_ROUTE_PREFIX)
            .and_then(|query| query.strip_prefix(FORUM_TOPIC_PARAM))
            && let Ok(topic_id) = Uuid::parse_str(raw_id)
        {
            if topic_id.is_nil() {
                return Err(ContentError::validation("topic_id must not be nil"));
            }
            let topic_exists = forum_topic::Entity::find_by_id(topic_id)
                .filter(forum_topic::Column::TenantId.eq(tenant_id))
                .filter(forum_topic::Column::Status.ne(TopicStatus::Archived))
                .one(&self.db)
                .await?
                .is_some();
            if topic_exists {
                let translations = forum_topic_translation::Entity::find()
                    .filter(forum_topic_translation::Column::TenantId.eq(tenant_id))
                    .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
                    .all(&self.db)
                    .await?;
                let resolved = resolve_by_locale(&translations, locale, |translation| {
                    translation.locale.as_str()
                });
                if let Some(_translation) = resolved.item {
                    return Ok(Some(ResolvedContentRoute {
                        target_kind: "forum_topic".to_string(),
                        target_id: topic_id,
                        locale: resolved.effective_locale,
                        matched_url: route.to_string(),
                        canonical_url: route.to_string(),
                        redirect_required: false,
                    }));
                }
            }
        }

        Ok(None)
    }

    /// Canonical route of a live target, read from its owner. `None` means the
    /// target is missing, and the caller must not redirect to it.
    async fn canonical_for_target(
        &self,
        tenant_id: Uuid,
        target_kind: &str,
        target_id: Uuid,
    ) -> ContentResult<Option<String>> {
        if tenant_id.is_nil() {
            return Err(ContentError::validation("tenant_id must not be nil"));
        }
        if target_id.is_nil() {
            return Err(ContentError::validation("target_id must not be nil"));
        }
        match target_kind {
            #[cfg(feature = "mod-blog")]
            "blog_post" => {
                let canonical = BlogPostRouteOwner::find_canonical_route_by_post_id(
                    &self.db,
                    rustok_api::StorageScope::try_from(tenant_id)
                        .map_err(|_| ContentError::validation("Invalid Blog storage binding"))?,
                    target_id,
                )
                .await
                .map_err(blog_error_to_content_error)?;
                match canonical {
                    Some(route) => Ok(Some(route)),
                    None => missing_target(target_kind, target_id),
                }
            }
            #[cfg(feature = "mod-forum")]
            "forum_topic" => {
                let exists = forum_topic::Entity::find_by_id(target_id)
                    .filter(forum_topic::Column::TenantId.eq(tenant_id))
                    .one(&self.db)
                    .await?
                    .is_some();
                if exists {
                    Ok(Some(forum_topic_route(target_id)))
                } else {
                    missing_target(target_kind, target_id)
                }
            }
            // Redirect records can outlive an uninstalled destination module.
            // Never probe its tables or advertise a route for an absent owner.
            #[cfg(not(feature = "mod-blog"))]
            "blog_post" => Ok(None),
            #[cfg(not(feature = "mod-forum"))]
            "forum_topic" => Ok(None),
            other => Err(ContentError::validation(format!(
                "unknown canonical route target kind `{other}`"
            ))),
        }
    }
}

fn missing_target(target_kind: &str, target_id: Uuid) -> ContentResult<Option<String>> {
    tracing::warn!(
        target_kind,
        %target_id,
        "canonical route redirects to a missing target; resolving as not found"
    );
    Ok(None)
}

#[cfg(any(feature = "mod-blog", feature = "mod-forum"))]
fn route_provider_error(error: ContentError) -> PortError {
    use rustok_core::Error as CoreError;
    use rustok_core::error::ErrorKind;

    let invalid = || {
        PortError::validation(
            "content.route_invalid",
            "Canonical route request is invalid",
        )
    };
    let forbidden =
        || PortError::forbidden("content.route_forbidden", "Canonical route access denied");
    let missing = || {
        PortError::new(
            PortErrorKind::NotFound,
            "content.route_target_not_found",
            "Canonical route target not found",
            false,
        )
    };
    let unavailable = || {
        PortError::unavailable(
            "content.route_unavailable",
            "Canonical route provider unavailable",
        )
    };
    let conflict =
        || PortError::conflict("content.route_conflict", "Canonical route owner conflict");
    let invariant = || {
        PortError::invariant_violation(
            "content.route_projection_invalid",
            "Canonical route owner contract rejected",
        )
    };
    match error {
        ContentError::Validation(message) => {
            PortError::validation("content.route_invalid", message)
        }
        ContentError::Forbidden(_) => forbidden(),
        ContentError::NodeNotFound(_)
        | ContentError::CategoryNotFound(_)
        | ContentError::TranslationNotFound { .. } => missing(),
        ContentError::Database(_) => unavailable(),
        ContentError::DuplicateSlug { .. } | ContentError::ConcurrentModification { .. } => {
            conflict()
        }
        ContentError::Core(error) => match error {
            CoreError::Database(_) | CoreError::External(_) | CoreError::Cache(_) => unavailable(),
            CoreError::Validation(_) | CoreError::InvalidIdFormat(_) => invalid(),
            CoreError::Auth(_) | CoreError::Forbidden(_) => forbidden(),
            CoreError::NotFound(_) => missing(),
            CoreError::Serialization(_) | CoreError::Scripting(_) | CoreError::Internal(_) => {
                invariant()
            }
        },
        ContentError::Rich(error) => match error.kind {
            ErrorKind::Validation | ErrorKind::BusinessLogic => invalid(),
            ErrorKind::Unauthenticated | ErrorKind::Forbidden => forbidden(),
            ErrorKind::NotFound => missing(),
            ErrorKind::Conflict => conflict(),
            ErrorKind::Database | ErrorKind::ExternalService | ErrorKind::RateLimited => {
                unavailable()
            }
            ErrorKind::Timeout => PortError::timeout(
                "content.route_timeout",
                "Canonical route provider timed out",
            ),
            ErrorKind::Internal => invariant(),
        },
    }
}

#[async_trait]
impl CanonicalRouteResolver for OwnerCanonicalRouteResolver {
    async fn resolve_route(
        &self,
        tenant_id: Uuid,
        locale: &str,
        route: &str,
    ) -> ContentRouteResult<Option<ResolvedContentRoute>> {
        if tenant_id.is_nil() {
            return Err(PortError::validation(
                "content.route_invalid",
                "tenant_id must not be nil",
            ));
        }
        let _effective_locale = normalize_locale_code(locale).ok_or_else(|| {
            PortError::validation(
                "content.route_invalid",
                if locale.trim().is_empty() {
                    "locale must not be empty"
                } else {
                    "locale is invalid"
                },
            )
        })?;
        let route = normalize_route(route)?;

        #[cfg(feature = "mod-blog")]
        if route.starts_with(BLOG_ROUTE_PREFIX) {
            let resolved = self
                .resolve_blog(tenant_id, &route)
                .await
                .map_err(route_provider_error)?;
            if let Some(value) = &resolved {
                value.validate_for_route(&route)?;
            }
            return Ok(resolved);
        }
        #[cfg(feature = "mod-forum")]
        if route.starts_with(FORUM_ROUTE_PREFIX) {
            let resolved = self
                .resolve_forum(tenant_id, &_effective_locale, &route)
                .await
                .map_err(route_provider_error)?;
            if let Some(value) = &resolved {
                value.validate_for_route(&route)?;
            }
            return Ok(resolved);
        }
        Ok(None)
    }
}

#[cfg(all(test, not(all(feature = "mod-blog", feature = "mod-forum"))))]
mod sliced_tests {
    use super::*;

    #[tokio::test]
    async fn absent_route_owner_never_accesses_its_tables() {
        // A database with no owner tables fails any accidental lookup.
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let resolver = OwnerCanonicalRouteResolver::new(db);
        let tenant_id = Uuid::new_v4();
        #[cfg(not(feature = "mod-forum"))]
        let (kind, route) = ("forum_topic", "/modules/forum?topic=deadbeef");
        #[cfg(not(feature = "mod-blog"))]
        let (kind, route) = ("blog_post", "/modules/blog?slug=retired");
        assert!(
            resolver
                .resolve_route(tenant_id, "en", route)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            resolver
                .canonical_for_target(tenant_id, kind, Uuid::new_v4())
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[cfg(all(test, feature = "mod-blog"))]
mod portable_route_error_tests {
    use super::*;

    #[test]
    fn portable_route_errors_do_not_retry_authorization_or_contract_failures() {
        let denied = route_provider_error(ContentError::Core(rustok_core::Error::Forbidden(
            "private detail".into(),
        )));
        assert_eq!(denied.kind, PortErrorKind::Forbidden);
        assert!(!denied.retryable);
        let invalid = route_provider_error(ContentError::Core(rustok_core::Error::Internal(
            "private detail".into(),
        )));
        assert_eq!(invalid.kind, PortErrorKind::InvariantViolation);
        assert!(!invalid.retryable);
        assert!(!invalid.message.contains("private detail"));
    }

    #[tokio::test]
    async fn missing_owner_tables_are_unavailable_and_never_fall_back() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let resolver = OwnerCanonicalRouteResolver::new(db);
        let error = resolver
            .resolve_route(Uuid::from_u128(1), "en", "/modules/blog?slug=missing")
            .await
            .unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert!(error.retryable);
        assert!(!error.message.contains("no such table"));
    }
}
