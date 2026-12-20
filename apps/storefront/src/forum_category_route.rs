use std::collections::HashMap;

use axum::http::StatusCode;
use axum::response::Response;
use rustok_forum_storefront::{
    StorefrontForumCategoryRouteDisposition, StorefrontForumCategoryRouteResolution,
    core::{
        forum_query_uuid, forum_storefront_feed_tab_href, forum_storefront_search_href,
        forum_storefront_tag_href,
    },
};
use rustok_web::CspNonce;

use crate::shared::context::seo_page_context::fetch_seo_page_context;

use super::{
    admit_registered_module_route, private_permanent_redirect, private_status_response,
    render_module_page_with_modules, storefront_html_response,
};

const FORUM_ROUTE_SEGMENT: &str = "forum";

#[derive(Clone, Debug, Eq, PartialEq)]
enum ForumCategoryHostAction {
    Render { category_id: String },
    Redirect(String),
    Invalid,
}

pub(crate) async fn render_forum_category_route_response(
    requested_path: String,
    locale_path_prefix: String,
    effective_locale: String,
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
    let resolution =
        match rustok_forum_storefront::resolve_storefront_category_route(locale_path_prefix, slug)
            .await
        {
            Ok(Some(resolution)) => resolution,
            Ok(None) => {
                return private_status_response(
                    StatusCode::NOT_FOUND,
                    "Forum category route not found",
                );
            }
            Err(error) => {
                tracing::error!("failed to resolve Forum storefront category route: {error}");
                return private_status_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Forum category route resolution is temporarily unavailable",
                );
            }
        };

    match forum_category_host_action(requested_path.as_str(), &resolution) {
        ForumCategoryHostAction::Redirect(location) => {
            let tag_id = query_params
                .get("tag")
                .and_then(|tag| forum_query_uuid(tag));
            let location = forum_storefront_tag_href(&location, tag_id);
            let location = forum_storefront_search_href(
                &location,
                query_params.get("search").map(String::as_str),
            );
            let location = forum_storefront_feed_tab_href(
                &location,
                query_params.get("tab").map(String::as_str),
            );
            private_permanent_redirect(crate::locale_urls::presentation_location(
                &location,
                &effective_locale,
            ))
        }
        ForumCategoryHostAction::Invalid => private_status_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Forum category route resolution is temporarily unavailable",
        ),
        ForumCategoryHostAction::Render { category_id } => {
            query_params.insert("category".to_string(), category_id);
            query_params.remove("topic");
            let seo_context = match fetch_seo_page_context(
                effective_locale.as_str(),
                FORUM_ROUTE_SEGMENT,
                &query_params,
            )
            .await
            {
                Ok(context) => context,
                Err(error) => {
                    tracing::warn!("failed to resolve Forum category SEO context: {error}");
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

fn valid_category_descriptor(
    canonical: &rustok_forum_storefront::StorefrontForumCategoryRouteDescriptor,
) -> bool {
    let locale = canonical.locale.trim();
    let slug = canonical.slug.trim();

    !canonical.category_id.trim().is_empty()
        && canonical.locale == locale
        && canonical.slug == slug
        && rustok_api::normalize_locale_tag(locale).as_deref() == Some(locale)
        && safe_route_segment(slug)
        && canonical.path == format!("/{locale}/forum/c/{slug}")
}

fn forum_category_host_action(
    requested_path: &str,
    resolution: &StorefrontForumCategoryRouteResolution,
) -> ForumCategoryHostAction {
    let canonical = &resolution.canonical;
    if !valid_category_descriptor(canonical) {
        return ForumCategoryHostAction::Invalid;
    }

    match resolution.disposition {
        StorefrontForumCategoryRouteDisposition::Redirect => {
            ForumCategoryHostAction::Redirect(canonical.path.clone())
        }
        StorefrontForumCategoryRouteDisposition::Canonical if requested_path != canonical.path => {
            ForumCategoryHostAction::Redirect(canonical.path.clone())
        }
        StorefrontForumCategoryRouteDisposition::Canonical => ForumCategoryHostAction::Render {
            category_id: canonical.category_id.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_forum_storefront::StorefrontForumCategoryRouteDescriptor;

    fn descriptor() -> StorefrontForumCategoryRouteDescriptor {
        StorefrontForumCategoryRouteDescriptor {
            category_id: "12345678-9abc-4def-8123-456789abcdef".to_string(),
            locale: "en".to_string(),
            slug: "general".to_string(),
            path: "/en/forum/c/general".to_string(),
        }
    }

    fn resolution(
        disposition: StorefrontForumCategoryRouteDisposition,
    ) -> StorefrontForumCategoryRouteResolution {
        StorefrontForumCategoryRouteResolution {
            requested_locale: "en".to_string(),
            requested_slug: "general".to_string(),
            disposition,
            canonical: descriptor(),
        }
    }

    #[test]
    fn canonical_exact_path_renders_owner_category_identity() {
        assert_eq!(
            forum_category_host_action(
                "/en/forum/c/general",
                &resolution(StorefrontForumCategoryRouteDisposition::Canonical),
            ),
            ForumCategoryHostAction::Render {
                category_id: "12345678-9abc-4def-8123-456789abcdef".to_string(),
            }
        );
    }

    #[test]
    fn alias_and_noncanonical_raw_paths_redirect_to_owner_path() {
        for (requested_path, disposition) in [
            (
                "/en/forum/c/old-general",
                StorefrontForumCategoryRouteDisposition::Redirect,
            ),
            (
                "/EN/forum/c/general",
                StorefrontForumCategoryRouteDisposition::Canonical,
            ),
            (
                "/en/forum/c/%67eneral",
                StorefrontForumCategoryRouteDisposition::Canonical,
            ),
        ] {
            assert_eq!(
                forum_category_host_action(requested_path, &resolution(disposition)),
                ForumCategoryHostAction::Redirect("/en/forum/c/general".to_string())
            );
        }
    }

    #[test]
    fn malformed_transport_shapes_fail_closed() {
        let mut missing_path = resolution(StorefrontForumCategoryRouteDisposition::Canonical);
        missing_path.canonical.path.clear();
        let mut missing_identity = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        missing_identity.canonical.category_id.clear();
        let mut external_target = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        external_target.canonical.path = "https://example.invalid/forum".to_string();
        let mut protocol_relative = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        protocol_relative.canonical.path = "//example.invalid/forum".to_string();
        let mut header_injection = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        header_injection.canonical.path = "/en/forum/c/general\r\nX-Test: injected".to_string();
        let mut internal_target = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        internal_target.canonical.path = "/admin".to_string();
        let mut mismatched_slug = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        mismatched_slug.canonical.path = "/en/forum/c/another-category".to_string();
        let mut query_target = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        query_target.canonical.path = "/en/forum/c/general?preview=true".to_string();
        let mut invalid_locale = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        invalid_locale.canonical.locale = "EN".to_string();
        invalid_locale.canonical.path = "/EN/forum/c/general".to_string();
        let mut invalid_slug = resolution(StorefrontForumCategoryRouteDisposition::Redirect);
        invalid_slug.canonical.slug = "../admin".to_string();
        invalid_slug.canonical.path = "/en/forum/c/../admin".to_string();

        for resolution in [
            missing_path,
            missing_identity,
            external_target,
            protocol_relative,
            header_injection,
            internal_target,
            mismatched_slug,
            query_target,
            invalid_locale,
            invalid_slug,
        ] {
            assert_eq!(
                forum_category_host_action("/en/forum/c/general", &resolution),
                ForumCategoryHostAction::Invalid
            );
        }
    }
}
