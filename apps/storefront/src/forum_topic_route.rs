use std::collections::HashMap;

use axum::http::StatusCode;
use axum::response::Response;
use rustok_forum_storefront::{
    StorefrontForumTopicRouteDisposition, StorefrontForumTopicRouteResolution,
    core::forum_storefront_topic_feed_href,
};
use rustok_web::CspNonce;

use crate::shared::context::seo_page_context::fetch_seo_page_context;

use super::{
    admit_registered_module_route, private_permanent_redirect, private_status_response,
    render_module_page_with_modules, storefront_html_response,
};

const FORUM_ROUTE_SEGMENT: &str = "forum";

#[derive(Clone, Debug, Eq, PartialEq)]
enum ForumTopicHostAction {
    Render {
        topic_id: String,
        canonical_path: String,
    },
    Redirect(String),
    Gone,
    Invalid,
}

pub(crate) async fn render_forum_topic_route_response(
    requested_path: String,
    locale_path_prefix: String,
    effective_locale: String,
    short_id: String,
    slug: String,
    mut query_params: HashMap<String, String>,
    csp_nonce: Option<&CspNonce>,
) -> Response {
    let enabled_modules = match admit_registered_module_route(
        FORUM_ROUTE_SEGMENT,
        effective_locale.as_str(),
        csp_nonce,
    )
    .await
    {
        Ok(modules) => modules,
        Err(response) => return response,
    };
    let resolution = match rustok_forum_storefront::resolve_storefront_topic_route(
        locale_path_prefix,
        short_id,
        slug,
    )
    .await
    {
        Ok(Some(resolution)) => resolution,
        Ok(None) => {
            return private_status_response(StatusCode::NOT_FOUND, "Forum topic route not found");
        }
        Err(error) => {
            tracing::error!("failed to resolve Forum storefront topic route: {error}");
            return private_status_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "Forum topic route resolution is temporarily unavailable",
            );
        }
    };

    match forum_topic_host_action(requested_path.as_str(), &resolution) {
        ForumTopicHostAction::Redirect(location) => {
            match forum_topic_redirect_location(location, query_params.get("reply")) {
                Ok(location) => {
                    let location = forum_storefront_topic_feed_href(
                        &location,
                        query_params.get("feedCategory").map(String::as_str),
                        query_params.get("feedTag").map(String::as_str),
                        query_params.get("feedSearch").map(String::as_str),
                        query_params.get("feedTab").map(String::as_str),
                    );
                    private_permanent_redirect(crate::locale_urls::presentation_location(
                        &location,
                        &effective_locale,
                    ))
                }
                Err(error) => {
                    tracing::error!("failed to encode Forum reply anchor: {error}");
                    private_status_response(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Forum topic route resolution is temporarily unavailable",
                    )
                }
            }
        }
        ForumTopicHostAction::Gone => private_status_response(
            StatusCode::GONE,
            "This Forum topic route is no longer available",
        ),
        ForumTopicHostAction::Invalid => private_status_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Forum topic route resolution is temporarily unavailable",
        ),
        ForumTopicHostAction::Render {
            topic_id,
            canonical_path: _,
        } => {
            query_params.insert("topic".to_string(), topic_id);
            query_params.remove("category");
            let seo_context = match fetch_seo_page_context(
                effective_locale.as_str(),
                FORUM_ROUTE_SEGMENT,
                &query_params,
            )
            .await
            {
                Ok(context) => context,
                Err(error) => {
                    tracing::warn!("failed to resolve Forum topic SEO context: {error}");
                    None
                }
            };
            storefront_html_response(
                render_module_page_with_modules(
                    effective_locale.as_str(),
                    FORUM_ROUTE_SEGMENT,
                    query_params,
                    seo_context.as_ref(),
                    csp_nonce,
                    None,
                    enabled_modules,
                    None,
                )
                .await,
            )
        }
    }
}

fn safe_route_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment == segment.trim()
        && !matches!(segment, "." | "..")
        && !segment.chars().any(|character| {
            character.is_control()
                || character.is_whitespace()
                || matches!(character, '/' | '\\' | '?' | '#' | '%')
        })
}

fn valid_topic_descriptor(
    canonical: &rustok_forum_storefront::StorefrontForumTopicRouteDescriptor,
) -> bool {
    let locale = canonical.locale.trim();
    let short_id = canonical.short_id.trim();
    let slug = canonical.slug.trim();
    let path = &canonical.path;

    !canonical.topic_id.trim().is_empty()
        && canonical.locale == locale
        && canonical.short_id == short_id
        && canonical.slug == slug
        && rustok_api::normalize_locale_tag(locale).as_deref() == Some(locale)
        && rustok_forum_storefront::core::topic_href(&canonical.topic_id, locale, slug).as_deref()
            == Some(path.as_str())
        && safe_route_segment(slug)
        && !path.starts_with("//")
        && !path.chars().any(char::is_control)
        && canonical.path == format!("/{locale}/forum/t/{short_id}/{slug}")
}

fn forum_topic_redirect_location(
    path: String,
    reply: Option<&String>,
) -> Result<String, serde_urlencoded::ser::Error> {
    match reply {
        Some(reply) => {
            let query = serde_urlencoded::to_string([("reply", reply.as_str())])?;
            Ok(format!("{path}?{query}"))
        }
        None => Ok(path),
    }
}

fn forum_topic_host_action(
    requested_path: &str,
    resolution: &StorefrontForumTopicRouteResolution,
) -> ForumTopicHostAction {
    match (resolution.disposition, resolution.canonical.as_ref()) {
        (StorefrontForumTopicRouteDisposition::Gone, None) => ForumTopicHostAction::Gone,
        (StorefrontForumTopicRouteDisposition::Gone, Some(_))
        | (StorefrontForumTopicRouteDisposition::Canonical, None)
        | (StorefrontForumTopicRouteDisposition::Redirect, None) => ForumTopicHostAction::Invalid,
        (StorefrontForumTopicRouteDisposition::Redirect, Some(canonical))
            if valid_topic_descriptor(canonical) =>
        {
            ForumTopicHostAction::Redirect(canonical.path.clone())
        }
        (StorefrontForumTopicRouteDisposition::Canonical, Some(canonical))
            if valid_topic_descriptor(canonical) && requested_path != canonical.path =>
        {
            ForumTopicHostAction::Redirect(canonical.path.clone())
        }
        (StorefrontForumTopicRouteDisposition::Canonical, Some(canonical))
            if valid_topic_descriptor(canonical) =>
        {
            ForumTopicHostAction::Render {
                topic_id: canonical.topic_id.clone(),
                canonical_path: canonical.path.clone(),
            }
        }
        _ => ForumTopicHostAction::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_forum_storefront::StorefrontForumTopicRouteDescriptor;

    fn descriptor() -> StorefrontForumTopicRouteDescriptor {
        StorefrontForumTopicRouteDescriptor {
            topic_id: "12345678-9abc-4def-8123-456789abcdef".to_string(),
            locale: "en".to_string(),
            short_id: "123456789abc4def".to_string(),
            slug: "welcome".to_string(),
            path: "/en/forum/t/123456789abc4def/welcome".to_string(),
        }
    }

    fn resolution(
        disposition: StorefrontForumTopicRouteDisposition,
        canonical: Option<StorefrontForumTopicRouteDescriptor>,
    ) -> StorefrontForumTopicRouteResolution {
        StorefrontForumTopicRouteResolution {
            requested_locale: "en".to_string(),
            requested_short_id: "123456789abc4def".to_string(),
            requested_slug: "welcome".to_string(),
            disposition,
            canonical,
        }
    }

    #[test]
    fn canonical_exact_path_renders_owner_topic_identity() {
        assert_eq!(
            forum_topic_host_action(
                "/en/forum/t/123456789abc4def/welcome",
                &resolution(
                    StorefrontForumTopicRouteDisposition::Canonical,
                    Some(descriptor()),
                ),
            ),
            ForumTopicHostAction::Render {
                topic_id: "12345678-9abc-4def-8123-456789abcdef".to_string(),
                canonical_path: "/en/forum/t/123456789abc4def/welcome".to_string(),
            }
        );
    }

    #[test]
    fn alias_and_noncanonical_raw_paths_redirect_to_owner_path() {
        for (requested_path, disposition) in [
            (
                "/en/forum/t/123456789abc4def/old-welcome",
                StorefrontForumTopicRouteDisposition::Redirect,
            ),
            (
                "/EN/forum/t/123456789ABC4DEF/welcome",
                StorefrontForumTopicRouteDisposition::Canonical,
            ),
            (
                "/en/forum/t/123456789abc4def/%77elcome",
                StorefrontForumTopicRouteDisposition::Canonical,
            ),
        ] {
            assert_eq!(
                forum_topic_host_action(
                    requested_path,
                    &resolution(disposition, Some(descriptor())),
                ),
                ForumTopicHostAction::Redirect("/en/forum/t/123456789abc4def/welcome".to_string())
            );
        }
    }

    #[test]
    fn redirect_preserves_only_the_encoded_reply_anchor() {
        let path = descriptor().path;
        let reply = "12345678-9abc-4def-8123-456789abcdef".to_string();
        assert_eq!(
            forum_topic_redirect_location(path.clone(), Some(&reply)).unwrap(),
            format!("{path}?reply={reply}")
        );
        let hostile = "reply&topic=other#fragment".to_string();
        assert_eq!(
            forum_topic_redirect_location(path.clone(), Some(&hostile)).unwrap(),
            format!("{path}?reply=reply%26topic%3Dother%23fragment")
        );
        assert_eq!(
            forum_topic_redirect_location(path.clone(), None).unwrap(),
            path
        );
    }

    #[test]
    fn authorized_gone_has_terminal_host_action() {
        assert_eq!(
            forum_topic_host_action(
                "/en/forum/t/123456789abc4def/retired-topic",
                &resolution(StorefrontForumTopicRouteDisposition::Gone, None),
            ),
            ForumTopicHostAction::Gone
        );
    }

    #[test]
    fn malformed_transport_shapes_fail_closed() {
        let mut external = descriptor();
        external.path = "https://example.invalid/topic".to_string();
        let mut protocol_relative = descriptor();
        protocol_relative.path = "//example.invalid/topic".to_string();
        let mut header_injection = descriptor();
        header_injection.path =
            "/en/forum/t/123456789abc4def/welcome\r\nX-Test: injected".to_string();
        let mut missing_identity = descriptor();
        missing_identity.topic_id.clear();
        let mut internal_target = descriptor();
        internal_target.path = "/admin".to_string();
        let mut mismatched_slug = descriptor();
        mismatched_slug.path = "/en/forum/t/123456789abc4def/another-topic".to_string();
        let mut query_target = descriptor();
        query_target.path = "/en/forum/t/123456789abc4def/welcome?preview=true".to_string();
        let mut invalid_locale = descriptor();
        invalid_locale.locale = "EN".to_string();
        invalid_locale.path = "/EN/forum/t/123456789abc4def/welcome".to_string();
        let mut uppercase_short_id = descriptor();
        uppercase_short_id.short_id = "123456789ABC4DEF".to_string();
        uppercase_short_id.path = "/en/forum/t/123456789ABC4DEF/welcome".to_string();
        let mut short_short_id = descriptor();
        short_short_id.short_id = "1234".to_string();
        short_short_id.path = "/en/forum/t/1234/welcome".to_string();
        let mut stale_short_id = descriptor();
        stale_short_id.short_id = "123456789abc".to_string();
        stale_short_id.path = "/en/forum/t/123456789abc/welcome".to_string();
        let mut foreign_short_id = descriptor();
        foreign_short_id.short_id = "123456789abc4dee".to_string();
        foreign_short_id.path = "/en/forum/t/123456789abc4dee/welcome".to_string();
        let mut invalid_slug = descriptor();
        invalid_slug.slug = "../admin".to_string();
        invalid_slug.path = "/en/forum/t/123456789abc4def/../admin".to_string();

        for resolution in [
            resolution(
                StorefrontForumTopicRouteDisposition::Gone,
                Some(descriptor()),
            ),
            resolution(StorefrontForumTopicRouteDisposition::Canonical, None),
            resolution(StorefrontForumTopicRouteDisposition::Redirect, None),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(external),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(protocol_relative),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(header_injection),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Canonical,
                Some(missing_identity),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(internal_target),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(mismatched_slug),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(query_target),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(invalid_locale),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(uppercase_short_id),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(short_short_id),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(stale_short_id),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(foreign_short_id),
            ),
            resolution(
                StorefrontForumTopicRouteDisposition::Redirect,
                Some(invalid_slug),
            ),
        ] {
            assert_eq!(
                forum_topic_host_action("/en/forum/t/123456789abc4def/welcome", &resolution,),
                ForumTopicHostAction::Invalid
            );
        }
    }
}
