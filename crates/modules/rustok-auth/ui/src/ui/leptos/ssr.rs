//! Shared server-side cookie admission and response policy. Not a principal verifier.
use super::ServerAuthSnapshot;
use crate::core::{ADMIN_REFRESH_COOKIE, RefreshCredential, inspect_refresh_cookie_headers};
use axum::{
    Form,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use leptos::prelude::{ServerFnError, use_context};

#[derive(Clone, Copy)]
pub enum SnapshotTenant<'a> {
    CookieScoped,
    RequestScoped { slug: &'a str, id: &'a str },
}

fn credential_from_headers(
    headers: &HeaderMap,
    scope: SnapshotTenant<'_>,
) -> Option<RefreshCredential> {
    if headers.contains_key(header::AUTHORIZATION) {
        return None;
    }
    let values = headers
        .get_all(header::COOKIE)
        .iter()
        .map(|value| value.to_str())
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let credential = inspect_refresh_cookie_headers(values).ok().flatten()?;
    if let SnapshotTenant::RequestScoped { slug, id } = scope
        && (slug != credential.tenant() || !crate::core::canonical_session_id(id))
    {
        return None;
    }
    Some(credential)
}

pub async fn verified_snapshot_from_headers(
    headers: &HeaderMap,
    scope: SnapshotTenant<'_>,
) -> (ServerAuthSnapshot, Option<HeaderValue>) {
    let Some(credential) = credential_from_headers(headers, scope) else {
        return (ServerAuthSnapshot::default(), None);
    };
    let tenant_id = match scope {
        SnapshotTenant::CookieScoped => None,
        SnapshotTenant::RequestScoped { id, .. } => Some(id),
    };
    let Ok((user, session, rotated, expiry)) =
        crate::transport::exchange_refresh_token_ssr(credential, tenant_id).await
    else {
        return (ServerAuthSnapshot::default(), None);
    };
    let Ok(header) = crate::core::refresh_cookie_header(
        &rotated,
        expiry,
        crate::transport::cookie_request_is_secure(headers),
    ) else {
        return (ServerAuthSnapshot::default(), None);
    };
    let Ok(mut cookie) = HeaderValue::from_str(&header) else {
        return (ServerAuthSnapshot::default(), None);
    };
    cookie.set_sensitive(true);
    (
        ServerAuthSnapshot {
            session: Some(session),
            user: Some(user),
        },
        Some(cookie),
    )
}

pub fn is_same_origin_form(headers: &HeaderMap) -> bool {
    let single = |name: &str, expected: &str| {
        let mut values = headers.get_all(name).iter();
        values.next().and_then(|value| value.to_str().ok()) == Some(expected)
            && values.next().is_none()
    };
    !headers.contains_key(header::AUTHORIZATION)
        && single("sec-fetch-site", "same-origin")
        && single("sec-fetch-mode", "navigate")
        && single("sec-fetch-dest", "document")
}

/// The standalone host mounts this owner handler without exchanging a refresh
/// snapshot. A session UUID is a precondition, not authority.
pub const ADMIN_SIGN_OUT_FORM_PATH: &str = "/api/admin/auth/sign-out";
pub const ADMIN_SIGN_OUT_FORM_LIMIT: usize = 1024;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdminSignOutForm {
    tenant: String,
    expected_session_id: String,
}

/// Native document logout uses the same confirmed revocation as the Auth RPC.
/// An unconfirmed outcome never clears the cookie or redirects to sign-in.
pub async fn admin_sign_out_form(
    headers: HeaderMap,
    Form(form): Form<AdminSignOutForm>,
) -> Response {
    if !is_same_origin_form(&headers) {
        return logout_form_failure(StatusCode::FORBIDDEN);
    }
    if !crate::core::canonical_session_id(&form.expected_session_id) {
        return logout_form_failure(StatusCode::BAD_REQUEST);
    }
    let Ok(mut deletion) = HeaderValue::from_str(&crate::core::clear_refresh_cookie_header(
        crate::transport::cookie_request_is_secure(&headers),
    )) else {
        return logout_form_failure(StatusCode::INTERNAL_SERVER_ERROR);
    };
    deletion.set_sensitive(true);
    if crate::transport::revoke_cookie_session(
        &headers,
        &form.tenant,
        Some(&form.expected_session_id),
    )
    .await
    .is_err()
    {
        return logout_form_failure(StatusCode::BAD_GATEWAY);
    }
    let mut response = Redirect::to("/login").into_response();
    response.headers_mut().append(header::SET_COOKIE, deletion);
    mark_private(&mut response);
    response
}

fn logout_form_failure(status: StatusCode) -> Response {
    let mut response = (
        status,
        "Sign-out could not be confirmed. The session may still be active. Return to the admin and try again.",
    )
        .into_response();
    mark_private(&mut response);
    response
}

/// Admit a plain HTML form on the standalone host. Browser Fetch Metadata
/// distinguishes same-origin navigations. Missing or ambiguous metadata fails closed.
pub async fn require_same_origin_form() -> Result<(), ServerFnError> {
    let denied = || ServerFnError::new("A same-origin browser form is required");
    let headers = leptos_axum::extract::<HeaderMap>()
        .await
        .map_err(|_| denied())?;
    is_same_origin_form(&headers)
        .then_some(())
        .ok_or_else(denied)
}

/// The browser origin must be unambiguous before a cookie-changing RPC is admitted.
pub fn is_same_origin_rpc(headers: &HeaderMap) -> bool {
    let mut origin = headers.get_all("sec-fetch-site").iter();
    origin.next().and_then(|value| value.to_str().ok()) == Some("same-origin")
        && origin.next().is_none()
}

/// Fail closed for a state-changing native admin RPC outside the serving browser origin.
pub async fn require_same_origin_rpc() -> Result<(), ServerFnError> {
    let denied = || ServerFnError::new("A same-origin browser request is required");
    let headers = leptos_axum::extract::<HeaderMap>()
        .await
        .map_err(|_| denied())?;
    is_same_origin_rpc(&headers)
        .then_some(())
        .ok_or_else(denied)
}

/// Resolve the verified cookie session after admitting the browser form.
pub async fn same_origin_form_session() -> Result<crate::model::AuthSession, ServerFnError> {
    require_same_origin_form().await?;
    let denied = || ServerFnError::new("An authenticated same-origin form is required");
    let snapshot = use_context::<ServerAuthSnapshot>().ok_or_else(denied)?;
    if snapshot.user.is_none() {
        return Err(denied());
    }
    snapshot.session.ok_or_else(denied)
}

/// Allow a credential-bearing GET only when it is not speculative.
pub fn is_non_speculative_get(method: &Method, headers: &HeaderMap) -> bool {
    method == Method::GET
        && !["purpose", "sec-purpose"].iter().any(|name| {
            headers.get_all(*name).iter().any(|value| {
                value.to_str().ok().is_none_or(|value| {
                    let value = value.to_ascii_lowercase();
                    value.contains("prefetch") || value.contains("prerender")
                })
            })
        })
}

/// Do not consume credentials for HEAD, prefetch or subresources.
pub fn is_document_navigation(method: &Method, headers: &HeaderMap) -> bool {
    if !is_non_speculative_get(method, headers) {
        return false;
    }
    let mut modes = headers.get_all("sec-fetch-mode").iter();
    if let Some(mode) = modes.next()
        && (mode.to_str().ok() != Some("navigate") || modes.next().is_some())
    {
        return false;
    }
    let mut destinations = headers.get_all("sec-fetch-dest").iter();
    if let Some(dest) = destinations.next() {
        return matches!(dest.to_str().ok(), Some("document" | "iframe" | "frame"))
            && destinations.next().is_none();
    }
    headers.get_all(header::ACCEPT).iter().any(|value| {
        value.to_str().ok().is_some_and(|value| {
            value.split(',').any(|part| {
                matches!(
                    part.split(';').next().map(str::trim),
                    Some("text/html" | "application/xhtml+xml")
                )
            })
        })
    })
}

pub fn mark_private(response: &mut Response) {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response.headers_mut().remove(header::ETAG);
    response.headers_mut().remove(header::LAST_MODIFIED);
}

pub fn apply_snapshot_cookie(response: &mut Response, cookie: Option<HeaderValue>) {
    let Some(cookie) = cookie else {
        return;
    };
    mark_private(response);
    let owns_cookie = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .any(|value| {
            value.to_str().ok().is_some_and(|value| {
                value
                    .split_once('=')
                    .is_some_and(|(name, _)| name.trim() == ADMIN_REFRESH_COOKIE)
            })
        });
    if !owns_cookie {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

    #[test]
    fn form_admission_requires_unambiguous_same_origin_navigation() {
        let mut headers = HeaderMap::new();
        headers.insert("sec-fetch-mode", HeaderValue::from_static("navigate"));
        headers.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        assert!(!is_same_origin_form(&headers));
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-site"));
        assert!(!is_same_origin_form(&headers));
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(is_same_origin_form(&headers));
        headers.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(!is_same_origin_form(&headers));
    }
    #[tokio::test]
    async fn document_logout_rejects_unsafe_or_unconfirmed_requests_without_clearing() {
        let valid_id = "a1111111-1111-4111-8111-111111111111";
        let mut headers = HeaderMap::new();
        headers.insert("sec-fetch-mode", HeaderValue::from_static("navigate"));
        headers.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        for (site, id, expected) in [
            ("cross-site", valid_id, StatusCode::FORBIDDEN),
            ("same-origin", "invalid", StatusCode::BAD_REQUEST),
            // A missing cookie does not confirm revocation of this session.
            ("same-origin", valid_id, StatusCode::BAD_GATEWAY),
        ] {
            headers.insert("sec-fetch-site", HeaderValue::from_str(site).unwrap());
            let response = admin_sign_out_form(
                headers.clone(),
                Form(AdminSignOutForm {
                    tenant: "shop".into(),
                    expected_session_id: id.into(),
                }),
            )
            .await;
            assert_eq!(response.status(), expected);
            assert_eq!(
                response.headers()[header::CACHE_CONTROL],
                "private, no-store"
            );
            assert!(!response.headers().contains_key(header::SET_COOKIE));
            assert!(!response.headers().contains_key(header::LOCATION));
        }
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!(
                "{ADMIN_REFRESH_COOKIE}=other.{}.{}",
                "a1".repeat(32),
                "b2".repeat(32)
            ))
            .unwrap(),
        );
        let response = admin_sign_out_form(
            headers,
            Form(AdminSignOutForm {
                tenant: "shop".into(),
                expected_session_id: valid_id.into(),
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
        assert!(!response.headers().contains_key(header::LOCATION));
    }

    #[test]
    fn cookie_rpc_requires_exactly_one_same_origin_fetch_site() {
        let mut headers = HeaderMap::new();
        assert!(!is_same_origin_rpc(&headers));
        for site in [
            "cross-site",
            "same-site",
            "none",
            "same-origin, same-origin",
        ] {
            headers.insert("sec-fetch-site", HeaderValue::from_static(site));
            assert!(!is_same_origin_rpc(&headers), "{site}");
        }
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(is_same_origin_rpc(&headers));
        headers.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(!is_same_origin_rpc(&headers));
    }

    #[test]
    fn tenant_and_bearer_fence_cookie_admission() {
        let mut headers = HeaderMap::new();
        let value = format!(
            "{ADMIN_REFRESH_COOKIE}=shop.{}.{}",
            "a1".repeat(32),
            "b2".repeat(32)
        );
        headers.insert(header::COOKIE, HeaderValue::from_str(&value).unwrap());
        let id = "a1111111-1111-4111-8111-111111111111";
        assert!(
            credential_from_headers(&headers, SnapshotTenant::RequestScoped { slug: "shop", id })
                .is_some()
        );
        assert!(
            credential_from_headers(
                &headers,
                SnapshotTenant::RequestScoped { slug: "other", id }
            )
            .is_none()
        );
        assert!(
            credential_from_headers(
                &headers,
                SnapshotTenant::RequestScoped {
                    slug: "shop",
                    id: ""
                }
            )
            .is_none()
        );
        headers.append(header::COOKIE, HeaderValue::from_str(&value).unwrap());
        assert!(credential_from_headers(&headers, SnapshotTenant::CookieScoped).is_none());
        headers.insert(header::COOKIE, HeaderValue::from_str(&value).unwrap());
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("invalid bearer"),
        );
        assert!(credential_from_headers(&headers, SnapshotTenant::CookieScoped).is_none());
    }

    #[test]
    fn only_document_navigation_consumes_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            HeaderValue::from_static("text/html,application/xhtml+xml"),
        );
        assert!(is_document_navigation(&Method::GET, &headers));
        assert!(!is_document_navigation(&Method::HEAD, &headers));
        assert!(!is_document_navigation(&Method::POST, &headers));
        headers.insert(
            "sec-purpose",
            HeaderValue::from_static("prefetch;prerender"),
        );
        assert!(!is_document_navigation(&Method::GET, &headers));
        headers.remove("sec-purpose");
        headers.insert("sec-fetch-dest", HeaderValue::from_static("script"));
        assert!(!is_document_navigation(&Method::GET, &headers));
        headers.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        assert!(is_document_navigation(&Method::GET, &headers));
    }

    #[test]
    fn document_rotation_rejects_non_navigation_and_ambiguous_fetch_metadata() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
        headers.insert("sec-fetch-mode", HeaderValue::from_static("cors"));
        assert!(!is_document_navigation(&Method::GET, &headers));
        headers.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        assert!(!is_document_navigation(&Method::GET, &headers));

        headers.insert("sec-fetch-mode", HeaderValue::from_static("navigate"));
        for destination in ["document", "iframe", "frame"] {
            headers.insert("sec-fetch-dest", HeaderValue::from_static(destination));
            assert!(is_document_navigation(&Method::GET, &headers));
        }
        headers.append("sec-fetch-dest", HeaderValue::from_static("empty"));
        assert!(!is_document_navigation(&Method::GET, &headers));
        headers.insert(
            "sec-fetch-dest",
            HeaderValue::from_static("document, empty"),
        );
        assert!(!is_document_navigation(&Method::GET, &headers));
        headers.remove("sec-fetch-dest");
        assert!(is_document_navigation(&Method::GET, &headers));

        headers.append("sec-fetch-mode", HeaderValue::from_static("navigate"));
        assert!(!is_document_navigation(&Method::GET, &headers));
    }

    #[test]
    fn explicit_cookie_wins_and_response_is_private() {
        let mut response = "page".into_response();
        response
            .headers_mut()
            .insert(header::ETAG, HeaderValue::from_static("\"public\""));
        response
            .headers_mut()
            .append(header::SET_COOKIE, HeaderValue::from_static("other=1"));
        let mut cookie = HeaderValue::from_static("rustok-admin-refresh-v1=rotated");
        cookie.set_sensitive(true);
        apply_snapshot_cookie(&mut response, Some(cookie.clone()));
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert!(!response.headers().contains_key(header::ETAG));
        assert_eq!(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .count(),
            2
        );
        assert!(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .next_back()
                .unwrap()
                .is_sensitive()
        );
        let mut response = "page".into_response();
        response.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_static("rustok-admin-refresh-v1=; Max-Age=0"),
        );
        apply_snapshot_cookie(&mut response, Some(cookie));
        assert_eq!(
            response
                .headers()
                .get_all(header::SET_COOKIE)
                .iter()
                .count(),
            1
        );
        assert_eq!(
            response.headers()[header::SET_COOKIE],
            "rustok-admin-refresh-v1=; Max-Age=0"
        );
    }
}
