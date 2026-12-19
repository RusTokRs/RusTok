//! Standalone document preferences. These cookies carry presentation state only.
use axum::{
    Form,
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header, request::Parts},
    response::{IntoResponse, Redirect, Response},
};
use leptos::prelude::use_context;
use rustok_auth_ui::ui::leptos::ssr::{is_same_origin_form, mark_private};

pub const PREFERENCES_PATH: &str = "/api/admin/preferences";
pub const PREFERENCES_FORM_LIMIT: usize = 16 * 1024;

const LOCALE_COOKIE: &str = "rustok-admin-locale";
const THEME_COOKIE: &str = "rustok-admin-theme";
const SIDEBAR_COOKIE: &str = "rustok-admin-sidebar";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DocumentPreferences {
    pub locale: Option<&'static str>,
    pub dark: bool,
    pub sidebar_hidden: bool,
}

fn unique_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut found = None;
    for header in headers.get_all(header::COOKIE).iter() {
        for pair in header.to_str().ok()?.split(';') {
            if let Some((key, value)) = pair.trim().split_once('=')
                && key == name
            {
                if found.replace(value).is_some() {
                    return None;
                }
            }
        }
    }
    found
}

impl DocumentPreferences {
    fn from_headers(headers: &HeaderMap) -> Self {
        Self {
            locale: match unique_cookie(headers, LOCALE_COOKIE) {
                Some("en") => Some("en"),
                Some("ru") => Some("ru"),
                _ => None,
            },
            dark: unique_cookie(headers, THEME_COOKIE) == Some("dark"),
            sidebar_hidden: unique_cookie(headers, SIDEBAR_COOKIE) == Some("hidden"),
        }
    }
}

/// Only the standalone document host consumes these cookies. Embedded hydration
/// and CSR retain their existing browser preference storage.
pub fn request_preferences() -> DocumentPreferences {
    use_context::<Parts>()
        .map(|parts| DocumentPreferences::from_headers(&parts.headers))
        .unwrap_or_default()
}

pub fn standalone_document() -> bool {
    use_context::<rustok_ui_transport::UiTransportPath>()
        == Some(rustok_ui_transport::UiTransportPath::Graphql)
}

/// Admit only an origin-relative document address. Never treat a submitted
/// redirect as a URL authority, API request, or percent-encoded path separator.
fn document_target(value: &str) -> Option<&str> {
    if value.len() > 4096
        || !value.starts_with('/')
        || value.starts_with("//")
        || value.contains('\\')
        || value.chars().any(char::is_control)
    {
        return None;
    }
    let uri = value.parse::<Uri>().ok()?;
    if uri.scheme().is_some() || uri.authority().is_some() || value.contains('#') {
        return None;
    }
    let path = uri.path();
    if path.contains('%')
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || ["/api", "/assets", "/pkg", "/richtext"]
            .iter()
            .any(|prefix| {
                path == *prefix
                    || path
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
    {
        return None;
    }
    Some(value)
}

pub fn request_return_to() -> String {
    use_context::<Parts>()
        .and_then(|parts| {
            parts
                .uri
                .path_and_query()
                .and_then(|target| document_target(target.as_str()))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "/".to_owned())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreferenceForm {
    preference: String,
    value: String,
    return_to: String,
}

fn preference_cookie(preference: &str, value: &str) -> Option<String> {
    let name = match (preference, value) {
        ("locale", "en" | "ru") => LOCALE_COOKIE,
        ("theme", "light" | "dark") => THEME_COOKIE,
        ("sidebar", "visible" | "hidden") => SIDEBAR_COOKIE,
        _ => return None,
    };
    Some(format!(
        "{name}={value}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax"
    ))
}

pub async fn update_preferences(headers: HeaderMap, Form(form): Form<PreferenceForm>) -> Response {
    let mut response = if !is_same_origin_form(&headers) {
        (StatusCode::FORBIDDEN, "Same-origin document form required").into_response()
    } else if let (Some(target), Some(cookie)) = (
        document_target(&form.return_to),
        preference_cookie(&form.preference, &form.value),
    ) {
        // The outer host security middleware applies its existing Secure policy.
        match HeaderValue::from_str(&cookie) {
            Ok(cookie) => {
                let mut response = Redirect::to(target).into_response();
                response.headers_mut().append(header::SET_COOKIE, cookie);
                response
            }
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    } else {
        (StatusCode::BAD_REQUEST, "Invalid interface preference").into_response()
    };
    mark_private(&mut response);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_read_only_canonical_unambiguous_values() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static(
                "rustok-admin-locale=ru; rustok-admin-theme=dark; rustok-admin-sidebar=hidden",
            ),
        );
        assert_eq!(
            DocumentPreferences::from_headers(&headers),
            DocumentPreferences {
                locale: Some("ru"),
                dark: true,
                sidebar_hidden: true,
            }
        );
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("rustok-admin-locale=en; rustok-admin-theme=light"),
        );
        assert_eq!(
            DocumentPreferences::from_headers(&headers),
            DocumentPreferences {
                locale: None,
                dark: false,
                sidebar_hidden: true,
            }
        );
    }

    #[test]
    fn redirect_keeps_owner_query_and_rejects_ambiguous_paths() {
        for target in [
            "/",
            "/login",
            "/modules/pages?page_id=a%26b",
            "/accept-invite?token=a%2Fb",
        ] {
            assert_eq!(document_target(target), Some(target));
        }
        for target in [
            "",
            "https://other.test/",
            "//other.test/",
            "/\\other.test/",
            "/%2fother.test",
            "/a/../api/admin/preferences",
            "/api/admin/preferences",
            "/pkg/app.js",
            "/foo#fragment",
            "/foo\nbar",
        ] {
            assert_eq!(document_target(target), None, "{target:?}");
        }
    }

    #[tokio::test]
    async fn update_sets_only_the_selected_preference_and_redirects_after_post() {
        let mut headers = HeaderMap::new();
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        headers.insert("sec-fetch-mode", HeaderValue::from_static("navigate"));
        headers.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        let form = |value: &str| {
            Form(PreferenceForm {
                preference: "locale".into(),
                value: value.into(),
                return_to: "/modules/pages?page_id=abc".into(),
            })
        };
        let response = update_preferences(headers.clone(), form("ru")).await;
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers()[header::LOCATION],
            "/modules/pages?page_id=abc"
        );
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert_eq!(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .count(),
            1
        );
        assert!(
            response.headers()[header::SET_COOKIE]
                .to_str()
                .unwrap()
                .starts_with("rustok-admin-locale=ru;")
        );
        let invalid = update_preferences(headers.clone(), form("xx")).await;
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        assert!(!invalid.headers().contains_key(header::SET_COOKIE));
        headers.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        let denied = update_preferences(headers, form("ru")).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert!(!denied.headers().contains_key(header::SET_COOKIE));
        assert!(!denied.headers().contains_key(header::LOCATION));
    }
}
