use axum::Extension;
use axum::Router as AxumRouter;
use axum::middleware as axum_middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
#[cfg(any(feature = "embed-admin", feature = "embed-storefront"))]
use axum::routing::post;
#[cfg(any(feature = "embed-admin", feature = "embed-storefront"))]
use leptos::prelude::provide_context;
#[cfg(any(feature = "embed-admin", feature = "embed-storefront"))]
use leptos_axum::handle_server_fns_with_context;
use rustok_api::HostRuntimeContext;
use rustok_index::admin_http::IndexAdminReplayStop;

use std::sync::Arc;

use tower::ServiceExt;

#[cfg(feature = "embed-admin")]
use rustok_admin as _;
#[cfg(feature = "embed-storefront")]
use rustok_storefront as _;

#[cfg(feature = "embed-admin-assets")]
use crate::common::http_entity_tags::entity_tag_condition_matches;
#[cfg(feature = "embed-admin")]
use crate::common::http_entity_tags::entity_tag_field;
use crate::common::settings::RustokSettings;
use crate::error::{Error, Result};
use crate::middleware;
use crate::middleware::rate_limit::rate_limit_for_paths;
use crate::services::app_runtime::AppRuntimeBootstrap;
use crate::services::effective_module_policy::{
    ServerEffectiveModulePolicyReader, ServerStaticModuleLifecycleReader,
};
use crate::services::host_runtime::host_runtime_context_from_context;
use crate::services::platform_composition::ServerStaticInstalledModuleReader;
use crate::services::server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext};
use crate::services::static_module_registry::static_module_registry_reader_from_context;

#[cfg(feature = "embed-admin-hydrate")]
mod admin_document;
mod index_http;

pub(crate) mod routes_codegen {
    include!(concat!(env!("OUT_DIR"), "/app_routes_codegen.rs"));
}

#[cfg(feature = "embed-admin-assets")]
use axum::{
    http::header::{
        ACCEPT_ENCODING, ALLOW, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, ETAG, IF_MATCH,
        IF_NONE_MATCH, VARY,
    },
    response::Response as AxumResponse,
};
#[cfg(feature = "embed-admin-assets")]
use rust_embed::RustEmbed;
#[cfg(feature = "embed-admin-assets")]
use rustok_web::CspNonce;

#[cfg(feature = "embed-admin")]
#[derive(RustEmbed)]
#[folder = "../../apps/admin/dist"]
struct AdminAssets;

#[cfg(feature = "embed-admin-assets")]
#[derive(Clone)]
struct AdminAsset {
    bytes: std::borrow::Cow<'static, [u8]>,
    digest: [u8; 32],
}

#[cfg(feature = "embed-admin")]
impl From<rust_embed::EmbeddedFile> for AdminAsset {
    fn from(file: rust_embed::EmbeddedFile) -> Self {
        Self {
            bytes: file.data,
            digest: file.metadata.sha256_hash(),
        }
    }
}

#[cfg(feature = "embed-admin")]
fn is_admin_static_asset_path(path: &str) -> bool {
    // SPA routes get index.html, but missing JS/CSS/fonts/images must be 404,
    // not a successful HTML response that breaks client asset loading.
    if path.starts_with("pkg/") || path.starts_with("assets/") || path.starts_with("static/") {
        return true;
    }
    let Some((_, extension)) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "js" | "mjs"
            | "css"
            | "wasm"
            | "map"
            | "json"
            | "webmanifest"
            | "svg"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "avif"
            | "ico"
            | "woff"
            | "woff2"
            | "ttf"
            | "otf"
    )
}

#[cfg(feature = "embed-admin")]
pub fn build_admin_router() -> AxumRouter {
    #[cfg(feature = "embed-admin-hydrate")]
    rustok_admin::app::hydration::init_executor();
    AxumRouter::new().fallback(move |request: axum::extract::Request| async move {
        if request.method() != axum::http::Method::GET
            && request.method() != axum::http::Method::HEAD
        {
            return (
                axum::http::StatusCode::METHOD_NOT_ALLOWED,
                [(ALLOW, "GET, HEAD")],
                "Method Not Allowed",
            )
                .into_response();
        }

        let is_head = request.method() == axum::http::Method::HEAD;

        let path = request.uri().path().trim_start_matches('/');
        let path = if path.is_empty() { "index.html" } else { path };
        let csp_nonce = request.extensions().get::<CspNonce>().cloned();

        #[cfg(feature = "embed-admin-hydrate")]
        if path == "index.html" || !is_admin_static_asset_path(path) {
            let mut response = if admin_subresource_navigation(request.headers()) {
                (axum::http::StatusCode::NOT_FOUND, "Admin asset not found").into_response()
            } else if let Some(package_dir) = admin_hydration_package_dir() {
                rustok_admin::app::hydration::render_document(request, package_dir).await
            } else {
                (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    "Admin hydration assets are not bundled",
                )
                    .into_response()
            };
            response
                .headers_mut()
                .append(VARY, axum::http::HeaderValue::from_static("Sec-Fetch-Dest"));
            return response;
        }

        match AdminAssets::get(path) {
            Some(content) => admin_asset_http_response(
                path,
                content.into(),
                csp_nonce.as_ref(),
                request.headers(),
                is_head,
            ),
            None if is_admin_static_asset_path(path) => {
                (axum::http::StatusCode::NOT_FOUND, "Admin asset not found").into_response()
            }
            None => {
                admin_spa_fallback(request.headers(), || match AdminAssets::get("index.html") {
                    Some(content) => admin_asset_http_response(
                        "index.html",
                        content.into(),
                        csp_nonce.as_ref(),
                        request.headers(),
                        is_head,
                    ),
                    None => {
                        (axum::http::StatusCode::NOT_FOUND, "Admin UI not bundled").into_response()
                    }
                })
            }
        }
    })
}

#[cfg(feature = "embed-admin-hydrate")]
fn admin_hydration_package_dir() -> Option<String> {
    // Read only the small embedded manifest. Existence checks use names;
    // don't decompress a WASM-sized asset to decide whether to serve SSR.
    let manifest = AdminAssets::get("pkg/hydration-bundle.txt");
    hydration_package_dir(
        manifest.as_ref().map(|asset| asset.data.as_ref()),
        cfg!(debug_assertions),
        |path| AdminAssets::iter().any(|name| name.as_ref() == path),
    )
}

#[cfg(feature = "embed-admin-assets")]
fn is_hydration_bundle_fingerprint(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[cfg(any(
    feature = "embed-admin-hydrate",
    all(test, feature = "embed-admin-assets")
))]
fn hydration_package_dir(
    manifest: Option<&[u8]>,
    allow_debug_fixture: bool,
    has_asset: impl Fn(&str) -> bool,
) -> Option<String> {
    let package = match manifest {
        Some(bytes) => {
            let fingerprint = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
            if !is_hydration_bundle_fingerprint(fingerprint) {
                return None;
            }
            format!("pkg/{fingerprint}")
        }
        // The unoptimized fixed-name fixture is not a production release.
        None if allow_debug_fixture => "pkg".to_owned(),
        None => return None,
    };
    (has_asset("output.css")
        && has_asset(&format!("{package}/rustok-admin.js"))
        && has_asset(&format!("{package}/rustok-admin_bg.wasm")))
    .then_some(package)
}

#[cfg(feature = "embed-admin")]
fn admin_spa_fallback(
    headers: &axum::http::HeaderMap,
    navigation: impl FnOnce() -> AxumResponse,
) -> AxumResponse {
    let subresource = admin_subresource_navigation(headers);
    // Known subresource requests must not receive the SPA document even
    // when an extensionless name looked like a client-side route. Ignore
    // absent or unsupported metadata; it is not an authorization signal.
    let mut response = if subresource {
        (axum::http::StatusCode::NOT_FOUND, "Admin asset not found").into_response()
    } else {
        navigation()
    };
    response
        .headers_mut()
        .append(VARY, axum::http::HeaderValue::from_static("Sec-Fetch-Dest"));
    response
}

#[cfg(feature = "embed-admin")]
fn admin_subresource_navigation(headers: &axum::http::HeaderMap) -> bool {
    headers.get("sec-fetch-dest").is_some_and(|destination| {
        matches!(
            destination.as_bytes(),
            b"audio"
                | b"audioworklet"
                | b"embed"
                | b"font"
                | b"image"
                | b"manifest"
                | b"object"
                | b"paintworklet"
                | b"script"
                | b"serviceworker"
                | b"sharedworker"
                | b"style"
                | b"track"
                | b"video"
                | b"worker"
                | b"xslt"
        )
    })
}

#[cfg(feature = "embed-admin")]
fn admin_asset_http_response(
    path: &str,
    asset: AdminAsset,
    csp_nonce: Option<&CspNonce>,
    request_headers: &axum::http::HeaderMap,
    is_head: bool,
) -> AxumResponse {
    // If-Match is evaluated first and requires a strong validator. Admin
    // assets only expose weak validators, so only "*" can match an existing
    // representation. A malformed field is ignored rather than matched.
    let if_match_failed = entity_tag_field(request_headers, IF_MATCH)
        .and_then(|value| entity_tag_condition_matches(&value, None))
        == Some(false);
    let condition = if if_match_failed {
        None
    } else {
        entity_tag_field(request_headers, IF_NONE_MATCH)
    };
    let mut response = admin_asset_response(path, asset, csp_nonce, condition.as_deref(), is_head);
    if if_match_failed && response.status().is_success() {
        return axum::http::StatusCode::PRECONDITION_FAILED.into_response();
    }
    if is_head && response.status() == axum::http::StatusCode::OK {
        // The compression layer sees an empty HEAD body, so it cannot
        // determine the same metadata it would for a dynamically encoded GET.
        // Never send the identity length when encoding can be negotiated.
        if request_headers.contains_key(ACCEPT_ENCODING) {
            response.headers_mut().remove(CONTENT_LENGTH);
        }
        if !response.headers().contains_key(VARY) {
            response.headers_mut().insert(
                VARY,
                axum::http::HeaderValue::from_static("Accept-Encoding"),
            );
        }
    }
    response
}

#[cfg(feature = "embed-admin-assets")]
fn admin_if_none_match_matches(value: &[u8], opaque_tag: &[u8]) -> bool {
    entity_tag_condition_matches(value, Some(opaque_tag)).unwrap_or(false)
}

#[cfg(feature = "embed-admin-assets")]
fn header_value(raw: &str, fallback: &'static str) -> axum::http::HeaderValue {
    axum::http::HeaderValue::from_str(raw)
        .or_else(|_| axum::http::HeaderValue::from_str(fallback))
        .unwrap_or_else(|_| axum::http::HeaderValue::from_static("application/octet-stream"))
}

#[cfg(feature = "embed-admin-assets")]
fn is_content_fingerprinted_asset(path: &str) -> bool {
    // The release hydration packer fingerprints the complete JS/WASM/snippet
    // directory, not each stable wasm-bindgen basename.
    if path
        .strip_prefix("pkg/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(fingerprint, file)| {
            is_hydration_bundle_fingerprint(fingerprint) && !file.is_empty()
        })
    {
        return true;
    }
    let Some(file_name) = path.rsplit('/').next() else {
        return false;
    };
    let Some((stem, extension)) = file_name.rsplit_once('.') else {
        return false;
    };
    if extension.is_empty() {
        return false;
    }

    stem.split(['-', '_', '.'])
        .any(|segment| segment.len() >= 8 && segment.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[cfg(feature = "embed-admin-assets")]
fn admin_asset_response(
    path: &str,
    asset: AdminAsset,
    csp_nonce: Option<&CspNonce>,
    if_none_match: Option<&[u8]>,
    is_head: bool,
) -> AxumResponse {
    let AdminAsset { bytes, digest } = asset;
    let is_document = path.ends_with("index.html");
    let response_bytes = if is_document && let Some(nonce) = csp_nonce {
        match std::str::from_utf8(bytes.as_ref()) {
            Ok(html) => {
                std::borrow::Cow::Owned(nonce_trusted_admin_elements(html, nonce).into_bytes())
            }
            Err(error) => {
                tracing::error!(
                    %error,
                    path_group = crate::middleware::http_stack::trace_path_family(path),
                    "Embedded admin document is not valid UTF-8"
                );
                return (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "Admin UI document is invalid",
                )
                    .into_response();
            }
        }
    } else {
        bytes
    };

    // Serving a static asset must never panic on a malformed header value.
    // `mime_guess` only yields valid ASCII types and `cache_control` is one of
    // the two constants below, so these are defensive fallbacks rather than an
    // expected branch.

    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache_control = if is_document || !is_content_fingerprinted_asset(path) {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };

    let length = response_bytes.len();
    // The bundled digest identifies decoded asset bytes. Do not hash the
    // asset again for each GET or HEAD; the HTML document has no validator.
    let opaque_tag = (!is_document).then(|| format!("\"{}\"", hex::encode(digest)));
    let not_modified = opaque_tag.as_deref().is_some_and(|tag| {
        if_none_match.is_some_and(|value| admin_if_none_match_matches(value, tag.as_bytes()))
    });
    let mut response = if not_modified {
        axum::http::StatusCode::NOT_MODIFIED.into_response()
    } else {
        admin_asset_body(response_bytes, is_head).into_response()
    };
    let headers = response.headers_mut();
    let mime_fallback = if is_document {
        "text/html; charset=utf-8"
    } else {
        "application/octet-stream"
    };
    headers.insert(CONTENT_TYPE, header_value(mime.as_ref(), mime_fallback));
    headers.insert(CACHE_CONTROL, header_value(cache_control, "no-cache"));
    if !not_modified {
        headers.insert(CONTENT_LENGTH, header_value(&length.to_string(), "0"));
    }
    if let Some(tag) = opaque_tag {
        headers.insert(ETAG, header_value(&format!("W/{tag}"), "W/\"0\""));
        headers.insert(
            VARY,
            axum::http::HeaderValue::from_static("Accept-Encoding"),
        );
    }
    response
}

#[cfg(feature = "embed-admin-assets")]
fn admin_asset_body(bytes: std::borrow::Cow<'static, [u8]>, is_head: bool) -> axum::body::Body {
    if is_head {
        return axum::body::Body::empty();
    }
    // Keep bytes from the release bundle borrowed. HEAD and revalidation
    // responses never need an owned copy, and GET can reference the bundle.
    let bytes = match bytes {
        std::borrow::Cow::Borrowed(bytes) => bytes::Bytes::from_static(bytes),
        std::borrow::Cow::Owned(bytes) => bytes::Bytes::from(bytes),
    };
    axum::body::Body::from(bytes)
}

#[cfg(feature = "embed-admin-assets")]
fn nonce_trusted_admin_elements(html: &str, csp_nonce: &CspNonce) -> String {
    // This transformation is intentionally limited to the immutable bundled index document. It
    // must never be applied to tenant or user-authored HTML because that would authorize injected
    // script or style elements.
    let script_opening = format!(r#"<script nonce="{}""#, csp_nonce.as_str());
    let style_opening = format!(r#"<style nonce="{}""#, csp_nonce.as_str());
    html.replace("<script", script_opening.as_str())
        .replace("<style", style_opening.as_str())
}

#[cfg(not(feature = "embed-admin"))]
pub fn build_admin_router() -> AxumRouter {
    AxumRouter::new().fallback(|| async {
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "Admin UI is disabled. Rebuild server with feature `embed-admin` and prepare apps/admin/dist artifacts.",
        )
    })
}

#[cfg(feature = "embed-storefront")]
pub fn build_storefront_router(runtime: HostRuntimeContext) -> AxumRouter {
    let router = rustok_storefront::router(runtime);
    #[cfg(feature = "richtext-assets")]
    let router = router.merge(rustok_web::richtext_assets::router());
    router
}

#[cfg(not(feature = "embed-storefront"))]
pub fn build_storefront_router(_runtime: HostRuntimeContext) -> AxumRouter {
    AxumRouter::new().fallback(|| async {
        (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "Storefront UI is disabled. Rebuild server with feature `embed-storefront`.",
        )
    })
}

#[cfg(feature = "richtext-assets")]
fn mount_admin_only_richtext_assets(
    router: AxumRouter,
    embed_admin: bool,
    embed_storefront: bool,
) -> AxumRouter {
    // The embedded admin shell references the shared frame path from the site
    // root. When there is no storefront router to contribute the shared
    // editor frame routes, mount them here exactly once.
    if embed_admin && !embed_storefront {
        router.merge(rustok_web::richtext_assets::router())
    } else {
        router
    }
}

pub fn mount_application_shell(
    router: AxumRouter,
    admin_router: Option<axum::Router>,
    storefront_router: Option<AxumRouter>,
) -> AxumRouter {
    let storefront_admin = admin_router.clone();
    let router = if let Some(admin_router) = admin_router {
        let admin_for_root = admin_router.clone();
        let router = router
            .route(
                "/admin",
                get({
                    let admin_router = admin_for_root.clone();
                    move |request: axum::extract::Request| {
                        let admin_router = admin_router.clone();
                        async move { dispatch_embedded_admin_fallback(admin_router, request).await }
                    }
                })
                .head({
                    let admin_router = admin_for_root.clone();
                    move |request: axum::extract::Request| {
                        let admin_router = admin_router.clone();
                        async move { dispatch_embedded_admin_fallback(admin_router, request).await }
                    }
                }),
            )
            .route(
                "/admin/",
                get({
                    let admin_router = admin_for_root.clone();
                    move |request: axum::extract::Request| {
                        let admin_router = admin_router.clone();
                        async move { dispatch_embedded_admin_fallback(admin_router, request).await }
                    }
                })
                .head({
                    let admin_router = admin_for_root;
                    move |request: axum::extract::Request| {
                        let admin_router = admin_router.clone();
                        async move { dispatch_embedded_admin_fallback(admin_router, request).await }
                    }
                }),
            );

        router.fallback(move |request: axum::extract::Request| {
            let admin_router = admin_router.clone();
            async move { dispatch_embedded_admin_fallback(admin_router, request).await }
        })
    } else {
        router.fallback(crate::routes::not_found_fallback)
    };

    if let Some(storefront_router) = storefront_router {
        router.merge(storefront_router.layer(axum_middleware::from_fn_with_state(
            storefront_admin,
            reserve_server_shell_paths,
        )))
    } else {
        router
    }
}

async fn reserve_server_shell_paths(
    axum::extract::State(admin_router): axum::extract::State<Option<AxumRouter>>,
    mut request: axum::extract::Request,
    next: axum_middleware::Next,
) -> Response {
    // Locale routes can also match a reserved first segment. Handle them
    // before storefront SSR, without wrapping explicit server routes.
    let first_segment = request.uri().path().split('/').nth(1);
    let is_admin = first_segment == Some("admin");
    if matches!(first_segment, Some("api" | "graphql" | "admin")) {
        crate::middleware::http_stack::discard_http_route_match(&mut request);
        if is_admin && let Some(admin_router) = admin_router {
            return dispatch_embedded_admin_fallback(admin_router, request).await;
        }
        return crate::routes::not_found_fallback(request.uri().clone())
            .await
            .into_response();
    }
    next.run(request).await
}

async fn dispatch_embedded_admin_fallback(
    admin_router: axum::Router,
    mut request: axum::extract::Request,
) -> Response {
    let original_path = request.uri().path();
    let Some(stripped) = original_path.strip_prefix("/admin") else {
        return crate::error::Error::NotFound.into_response();
    };
    if !(stripped.is_empty() || stripped.starts_with('/')) {
        return crate::error::Error::NotFound.into_response();
    }

    let rewritten_path = if stripped.is_empty() {
        "/".to_string()
    } else {
        stripped.to_string()
    };
    let rewritten_uri = match request.uri().query() {
        Some(query) => format!("{rewritten_path}?{query}").parse::<axum::http::Uri>(),
        None => rewritten_path.parse::<axum::http::Uri>(),
    };

    let Ok(rewritten_uri) = rewritten_uri else {
        tracing::error!(
            path_group = crate::middleware::http_stack::trace_path_family(original_path),
            "Failed to rewrite embedded admin request URI"
        );
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Admin UI routing failed",
        )
            .into_response();
    };

    *request.uri_mut() = rewritten_uri;

    match admin_router.oneshot(request).await {
        Ok(response) => response,
        Err(error) => match error {},
    }
}

/// Enforce the original HTTP admission before exposing request parts to
/// Leptos. Public functions keep anonymous access, while authenticated
/// functions retain the middleware's existing task-local RBAC state.
async fn native_server_fn_authority(
    axum::extract::State(runtime): axum::extract::State<ServerAuthRuntime>,
    request: axum::extract::Request,
    next: axum_middleware::Next,
) -> Response {
    let (mut parts, body) = request.into_parts();
    match crate::extractors::auth::validate_native_http_admission(&mut parts, &runtime).await {
        Ok(true) => {
            parts.extensions.insert(
                rustok_api::request::NativeReadAuthority::authenticated_http(Arc::new(
                    crate::extractors::auth::NativeHttpReadAuthority(runtime),
                )),
            );
            next.run(axum::http::Request::from_parts(parts, body)).await
        }
        Ok(false) => {
            parts
                .extensions
                .insert(rustok_api::request::NativeReadAuthority::http());
            crate::services::rbac_request_scope::with_rbac_request_scope(
                None,
                next.run(axum::http::Request::from_parts(parts, body)),
            )
            .await
        }
        Err((status, _)) => rustok_web::HttpError::new(
            status,
            "native_request_authority_unavailable",
            "Native request authority is unavailable",
        )
        .into_response(),
    }
}

pub fn compose_application_router(
    router: AxumRouter,
    middleware_runtime_ctx: ServerRuntimeContext,
    auth_runtime: ServerAuthRuntime,
    settings_snapshot: serde_json::Value,
    runtime: AppRuntimeBootstrap,
    rustok_settings: &RustokSettings,
) -> Result<AxumRouter> {
    middleware_runtime_ctx.require_matching_settings(rustok_settings)?;
    if !middleware_runtime_ctx.same_runtime(auth_runtime.runtime_ctx()) {
        return Err(Error::BadRequest(
            "Router authentication context belongs to a different runtime".into(),
        ));
    }
    let settings = middleware_runtime_ctx.settings_arc();
    if settings.runtime.serves_http() && !settings.runtime.is_registry_only() {
        crate::services::artifact_initial_admission::initialize(&middleware_runtime_ctx)?;
    }
    if runtime.rate_limit_state.request_trust != settings.runtime.request_trust
        || runtime.rate_limit_state.trusted_auth_dimensions
            != settings.rate_limit.trusted_auth_dimensions
    {
        return Err(Error::BadRequest(
            "Router rate-limit policy does not match the runtime context".into(),
        ));
    }
    let settings_snapshot =
        middleware_runtime_ctx.bind_router_settings_snapshot(settings_snapshot)?;

    // Observability and global registry boundaries are not tied to a particular
    // deployment profile. Install them before profile-specific middleware
    // diverges so registry-only cannot bypass the same guards.
    let router = router
        .layer(axum_middleware::from_fn(
            middleware::metrics_auth::require_bearer,
        ))
        .layer(axum_middleware::from_fn_with_state(
            middleware_runtime_ctx.clone(),
            middleware::registry_artifact_access::enforce,
        ))
        .layer(axum_middleware::from_fn_with_state(
            middleware_runtime_ctx.clone(),
            middleware::registry_remote_claim::claim_atomic,
        ));

    // Release binaries retain production security gates even with a staging/development label.
    let is_production = crate::common::is_production_security_mode();
    let cookie_security = (settings.runtime.request_trust.clone(), is_production);
    let settings_origins = settings_snapshot
        .pointer("/rustok/cors/allowed_origins")
        .map(|value| {
            value
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default()
        });
    let allowed_origins = middleware::cors::resolve_cors_allowed_origins(settings_origins);
    let timeout_seconds = middleware::http_stack::resolve_http_timeout_seconds();

    // Keep CSP reporting unauthenticated and tenant-independent, but behind the public API
    // rate limiter. The report gate therefore sits outside auth/tenant and inside rate limiting.
    if !settings.runtime.serves_http() {
        let router = router
            .layer(Extension(runtime.registry))
            .layer(axum_middleware::from_fn_with_state(
                middleware_runtime_ctx.clone(),
                middleware::locale::resolve_locale,
            ))
            .layer(axum_middleware::from_fn_with_state(
                auth_runtime,
                middleware::auth_context::resolve_optional,
            ))
            .layer(axum_middleware::from_fn(middleware::locale::prepare_locale))
            .layer(axum_middleware::from_fn(
                middleware::security_headers::handle_csp_report,
            ))
            .layer(axum_middleware::from_fn_with_state(
                runtime.rate_limit_state,
                rate_limit_for_paths,
            ));
        // Security headers wrap the complete edge stack so timeout/CORS short-circuits receive
        // the same response security baseline as normal application responses.
        let router = middleware::http_stack::apply_http_edge_stack(
            router,
            is_production,
            allowed_origins.as_deref(),
            timeout_seconds,
        )
        .layer(axum_middleware::from_fn_with_state(
            cookie_security,
            crate::common::request_trust::enforce_response_cookie_security,
        ))
        .layer(axum_middleware::from_fn(
            middleware::security_headers::security_headers,
        ));
        return Ok(router);
    }

    let graphql_schema = runtime.graphql_schema.ok_or_else(|| {
        Error::Message("Serving host requires a composed GraphQL schema".to_string())
    })?;
    let effective_policy_reader = ServerEffectiveModulePolicyReader::shared(
        middleware_runtime_ctx.db_clone(),
        runtime.registry.clone(),
    );
    let static_module_lifecycle_reader = ServerStaticModuleLifecycleReader::shared(
        middleware_runtime_ctx.db_clone(),
        runtime.registry.clone(),
    );
    let static_installed_module_reader =
        ServerStaticInstalledModuleReader::shared(middleware_runtime_ctx.db_clone());
    let static_module_registry_reader = static_module_registry_reader_from_context(
        &middleware_runtime_ctx,
        runtime.registry.clone(),
    );
    #[cfg(feature = "mod-alloy")]
    if middleware_runtime_ctx
        .shared_get::<alloy::SharedAlloyRuntime>()
        .is_some()
        && middleware_runtime_ctx
            .shared_get::<rustok_storage::StorageRuntime>()
            .is_none()
    {
        return Err(Error::Message(
            "Alloy published-release import requires initialized durable storage".to_string(),
        ));
    }
    let stop = crate::services::stop_handle::StopHandle::ensure(&middleware_runtime_ctx);
    let server_fn_runtime_ctx = host_runtime_context_from_context(&middleware_runtime_ctx)?
        .with_shared_value(IndexAdminReplayStop::new(move || stop.is_stopping()))
        .with_shared_value(rustok_api::SharedEventDeliveryControl(Arc::new(
            crate::services::event_delivery_control_adapter::ServerEventDeliveryControl::new(
                middleware_runtime_ctx.clone(),
            ),
        )))
        .with_shared_value(rustok_iggy_connector_ports::SharedIggyConnectorControl(Arc::new(
            crate::services::iggy_connector_control_adapter::ServerIggyConnectorControl::new(
                middleware_runtime_ctx.clone(),
            ),
        )))
        .with_shared_value(effective_policy_reader)
        .with_shared_value(static_module_lifecycle_reader)
        .with_shared_value(
            crate::services::static_module_settings_admin::ServerStaticModuleSettingsAdminReader::shared(
                middleware_runtime_ctx.db_clone(),
                runtime.registry.clone(),
            ),
        )
        .with_shared_value(static_installed_module_reader)
        .with_shared_value(static_module_registry_reader)
        .with_shared_value(crate::services::email_admin_settings::shared(&middleware_runtime_ctx));
    #[cfg(feature = "mod-seo")]
    let server_fn_runtime_ctx = server_fn_runtime_ctx.with_shared_value(
        crate::services::static_module_settings_admin::ServerSeoDefaultsAdminWriter::shared(
            middleware_runtime_ctx.db_clone(),
            runtime.registry.clone(),
            crate::services::event_bus::transactional_event_bus_from_context(
                &middleware_runtime_ctx,
            ),
        ),
    );
    let server_fn_runtime_ctx = if let Some(build_control) =
        middleware_runtime_ctx.shared_get::<rustok_build::SharedBuildControl>()
    {
        server_fn_runtime_ctx.with_shared_value(build_control)
    } else {
        server_fn_runtime_ctx
    };
    #[cfg(feature = "mod-digiseller_connector")]
    let server_fn_runtime_ctx = if runtime.registry.get("digiseller_connector").is_some() {
        super::digiseller_supplier::compose(server_fn_runtime_ctx, auth_runtime.clone())?
    } else {
        server_fn_runtime_ctx
    };
    #[cfg(any(feature = "embed-admin", feature = "embed-storefront"))]
    let server_fn_registry = runtime.registry.clone();
    let server_fn_runtime_ctx =
        match crate::graphql::search_rate_limit::search_rate_limiter_from_context(
            &middleware_runtime_ctx,
        ) {
            Some(limiter) => server_fn_runtime_ctx.with_shared_value(limiter),
            None => server_fn_runtime_ctx,
        };
    let storefront_runtime_ctx = server_fn_runtime_ctx.clone();
    #[cfg(feature = "embed-admin-hydrate")]
    let admin_runtime_ctx = server_fn_runtime_ctx.clone();

    let router =
        routes_codegen::append_optional_module_axum_routers(router, &server_fn_runtime_ctx)
            .map_err(|error| {
                Error::BadRequest(format!(
                    "Failed to compose optional module Axum routes: {error}"
                ))
            })?;

    #[cfg(feature = "richtext-assets")]
    let router = mount_admin_only_richtext_assets(
        router,
        runtime.deployment_surfaces.embed_admin,
        runtime.deployment_surfaces.embed_storefront,
    );

    let router = router.merge(
        index_http::routes(server_fn_runtime_ctx.clone()).route_layer(
            axum_middleware::from_fn_with_state(auth_runtime.clone(), native_server_fn_authority),
        ),
    );
    #[cfg(any(feature = "embed-admin", feature = "embed-storefront"))]
    let router = router.route(
        "/api/fn/{*fn_name}",
        post(move |req| {
            let runtime_ctx = server_fn_runtime_ctx.clone();
            let registry = server_fn_registry.clone();
            async move {
                handle_server_fns_with_context(
                    move || {
                        provide_context(runtime_ctx.clone());
                        provide_context(registry.clone());
                    },
                    req,
                )
                .await
            }
        })
        .layer(axum_middleware::from_fn_with_state(
            auth_runtime.clone(),
            native_server_fn_authority,
        )),
    );

    let admin_router = runtime.deployment_surfaces.embed_admin.then(|| {
        let router = build_admin_router();
        #[cfg(feature = "embed-admin-hydrate")]
        let router = admin_document::with_document_authority(
            router,
            auth_runtime.clone(),
            admin_runtime_ctx,
        );
        router
    });
    let router = mount_application_shell(
        router,
        admin_router,
        runtime
            .deployment_surfaces
            .embed_storefront
            .then(|| build_storefront_router(storefront_runtime_ctx)),
    )
    .layer(Extension(runtime.registry))
    .layer(Extension(graphql_schema));
    #[cfg(feature = "mod-cart")]
    let router = router.layer(axum_middleware::from_fn(
        rustok_cart::guest_access_http::resolve,
    ));

    #[cfg(feature = "mcp-host")]
    let router = router.layer(axum_middleware::from_fn(
        middleware::mcp_scaffold_workspace::authorize_workspace,
    ));
    let router = router
        .layer(axum_middleware::from_fn_with_state(
            middleware_runtime_ctx.clone(),
            middleware::locale::resolve_locale,
        ))
        .layer(axum_middleware::from_fn_with_state(
            middleware_runtime_ctx.clone(),
            middleware::channel::resolve,
        ))
        .layer(axum_middleware::from_fn_with_state(
            auth_runtime.clone(),
            middleware::invite_accept::consume_once,
        ))
        .layer(axum_middleware::from_fn_with_state(
            auth_runtime,
            middleware::auth_context::resolve_optional,
        ))
        .layer(axum_middleware::from_fn(middleware::locale::prepare_locale))
        .layer(axum_middleware::from_fn_with_state(
            middleware_runtime_ctx,
            middleware::tenant::resolve,
        ))
        .layer(axum_middleware::from_fn(
            middleware::security_headers::handle_csp_report,
        ))
        .layer(axum_middleware::from_fn_with_state(
            runtime.rate_limit_state,
            rate_limit_for_paths,
        ));

    let router = middleware::http_stack::apply_http_edge_stack(
        router,
        is_production,
        allowed_origins.as_deref(),
        timeout_seconds,
    );
    Ok(router
        .layer(axum_middleware::from_fn_with_state(
            cookie_security,
            crate::common::request_trust::enforce_response_cookie_security,
        ))
        .layer(axum_middleware::from_fn(
            middleware::security_headers::security_headers,
        )))
}

#[cfg(all(test, feature = "embed-admin"))]
mod admin_asset_path_tests {
    use super::is_admin_static_asset_path;

    #[test]
    fn extensionless_admin_subresources_do_not_receive_the_spa_document() {
        use super::admin_spa_fallback;
        use axum::{
            http::{HeaderMap, HeaderValue, StatusCode, header::VARY},
            response::IntoResponse,
        };

        let mut headers = HeaderMap::new();
        for destination in ["script", "style", "manifest"] {
            headers.insert("sec-fetch-dest", HeaderValue::from_static(destination));
            let response =
                admin_spa_fallback(&headers, || panic!("asset request entered SPA fallback"));
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert_eq!(response.headers()[VARY], "Sec-Fetch-Dest");
        }
        for destination in [None, Some("empty"), Some("document"), Some("iframe")] {
            headers.remove("sec-fetch-dest");
            if let Some(destination) = destination {
                headers.insert("sec-fetch-dest", HeaderValue::from_static(destination));
            }
            let response = admin_spa_fallback(&headers, || {
                ([(VARY, "Accept-Encoding")], "admin document").into_response()
            });
            assert_eq!(response.status(), StatusCode::OK);
            let vary: Vec<_> = response
                .headers()
                .get_all(VARY)
                .iter()
                .map(|value| value.as_bytes())
                .collect();
            assert_eq!(
                vary,
                [b"Accept-Encoding".as_slice(), b"Sec-Fetch-Dest".as_slice()]
            );
        }
    }

    #[test]
    fn spa_navigation_paths_remain_spa_routes_but_missing_assets_do_not() {
        for asset in [
            "pkg/app-0123456789abcdef.js",
            "pkg/app_bg.wasm",
            "assets/logo.svg",
            "favicon.ico",
            "styles/site.CSS",
            "site.webmanifest",
            "nested/fonts/ui.woff2",
        ] {
            assert!(is_admin_static_asset_path(asset), "{asset}");
        }
        for route in [
            "",
            "dashboard",
            "users/john.doe",
            "posts/new",
            "settings/account",
        ] {
            assert!(!is_admin_static_asset_path(route), "{route}");
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "richtext-assets")]
    use super::mount_admin_only_richtext_assets;
    use super::mount_application_shell;
    use axum::Router as AxumRouter;
    use axum::body::{Body, to_bytes};
    use axum::http::{Request, StatusCode};
    use axum::routing::get;
    use tower::ServiceExt;

    #[cfg(not(feature = "embed-admin"))]
    use super::build_admin_router;
    #[cfg(feature = "embed-admin-assets")]
    use super::nonce_trusted_admin_elements;
    #[cfg(feature = "embed-admin-assets")]
    use rustok_web::CspNonce;

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn hydration_release_requires_a_complete_fingerprinted_bundle() {
        let digest = "a".repeat(64);
        let manifest = format!("{digest}\n");
        let dir = format!("pkg/{digest}");
        let all = |path: &str| {
            path == "output.css"
                || path == format!("{dir}/rustok-admin.js")
                || path == format!("{dir}/rustok-admin_bg.wasm")
        };
        assert_eq!(
            super::hydration_package_dir(Some(manifest.as_bytes()), false, all),
            Some(dir.clone())
        );
        assert!(super::hydration_package_dir(Some(b"../bad\n"), true, |_| true).is_none());
        assert!(super::hydration_package_dir(None, false, |_| true).is_none());
        assert_eq!(
            super::hydration_package_dir(None, true, |_| true).as_deref(),
            Some("pkg")
        );
        assert!(
            super::hydration_package_dir(Some(manifest.as_bytes()), false, |path| path
                .ends_with(".js"))
            .is_none()
        );
        assert!(super::is_content_fingerprinted_asset(&format!(
            "{dir}/rustok-admin.js"
        )));
        assert!(super::is_content_fingerprinted_asset(&format!(
            "{dir}/snippets/host/module.js"
        )));
        assert!(!super::is_content_fingerprinted_asset(
            "pkg/rustok-admin_bg.wasm"
        ));
        assert!(!super::is_content_fingerprinted_asset("output.css"));
    }

    #[cfg(feature = "embed-admin-assets")]
    fn fixture_asset(bytes: &'static [u8]) -> super::AdminAsset {
        use sha2::{Digest, Sha256};

        super::AdminAsset {
            bytes: std::borrow::Cow::Borrowed(bytes),
            digest: Sha256::digest(bytes).into(),
        }
    }

    #[cfg(feature = "richtext-assets")]
    #[tokio::test]
    async fn admin_only_profile_serves_root_richtext_frame_assets() {
        use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};

        // The CI profile declares expected membership independently of the
        // compiled feature closure, so a hidden dependency cannot pass.
        let registry = crate::modules::build_registry();
        if let Ok(expected) = std::env::var("RUSTOK_EXPECT_CONTENT_OWNER") {
            assert!(matches!(expected.as_str(), "0" | "1"));
            assert_eq!(registry.contains("content"), expected == "1");
        }
        assert_eq!(registry.contains("content"), cfg!(feature = "mod-content"));

        #[cfg(feature = "embed-admin")]
        if let Ok(expected) = std::env::var("RUSTOK_EXPECT_SEO_OWNER") {
            assert!(matches!(expected.as_str(), "0" | "1"));
            assert_eq!(registry.contains("seo"), expected == "1");
            assert_eq!(
                rustok_admin::app::modules::module_navigation_entries()
                    .iter()
                    .any(|entry| entry.module_slug == "seo"),
                expected == "1",
                "embedded Admin must expose SEO only in its selected composition"
            );
        }

        let app = mount_admin_only_richtext_assets(AxumRouter::new(), true, false);
        let frame = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/richtext/frame")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(frame.status(), StatusCode::OK);
        assert_eq!(
            frame
                .headers()
                .get(CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
        let frame_bytes = axum::body::to_bytes(frame.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let html = std::str::from_utf8(&frame_bytes).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../packages/richtext/dist/asset-manifest.json"
        ))
        .unwrap();
        for (name, mime, policy) in [
            (
                "leptos_adapter",
                "text/javascript; charset=utf-8",
                "public, max-age=0, must-revalidate",
            ),
            (
                "script",
                "text/javascript; charset=utf-8",
                "public, max-age=31536000, immutable",
            ),
            (
                "style",
                "text/css; charset=utf-8",
                "public, max-age=31536000, immutable",
            ),
        ] {
            let path = format!("/richtext/frame/{}", manifest[name].as_str().unwrap());
            if name != "leptos_adapter" {
                assert!(
                    html.contains(&path),
                    "editor frame must reference the mounted asset"
                );
            }
            let asset = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(path.as_str())
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(asset.status(), StatusCode::OK);
            assert_eq!(
                asset
                    .headers()
                    .get(CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok()),
                Some(mime)
            );
            assert_eq!(
                asset
                    .headers()
                    .get(CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok()),
                Some(policy)
            );
            let etag = asset.headers().get(ETAG).unwrap().clone();
            assert!(
                !axum::body::to_bytes(asset.into_body(), 16 * 1024 * 1024)
                    .await
                    .unwrap()
                    .is_empty()
            );
            let unchanged = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(path.as_str())
                        .header(IF_NONE_MATCH, etag)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(unchanged.status(), StatusCode::NOT_MODIFIED);
            assert_eq!(
                unchanged
                    .headers()
                    .get(CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok()),
                Some(policy)
            );
        }
    }

    #[tokio::test]
    async fn router_rejects_foreign_auth_context_and_mismatched_rate_limit_policy() {
        use super::{AppRuntimeBootstrap, RustokSettings, ServerAuthRuntime, ServerRuntimeContext};
        use crate::graphql::schema::{Mutation, Query, Subscription};
        use crate::middleware::rate_limit::PathRateLimitMiddlewareState;
        use crate::modules::DeploymentSurfaceContract;
        use std::sync::Arc;

        let settings = RustokSettings::default();
        let ctx =
            ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings.clone());
        let other =
            ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings.clone());
        let runtime = |trust_matches: bool| AppRuntimeBootstrap {
            deployment_surfaces: DeploymentSurfaceContract {
                profile: rustok_build::DeploymentProfile::HeadlessApi,
                embed_admin: false,
                embed_storefront: false,
            },
            registry: rustok_core::ModuleRegistry::new(),
            graphql_schema: Some(Arc::new(
                async_graphql::Schema::build(
                    Query::default(),
                    Mutation::default(),
                    Subscription::default(),
                )
                .finish(),
            )),
            rate_limit_state: PathRateLimitMiddlewareState {
                policies: Arc::new(Vec::new()),
                auth_config: None,
                trusted_auth_dimensions: if trust_matches {
                    settings.rate_limit.trusted_auth_dimensions
                } else {
                    !settings.rate_limit.trusted_auth_dimensions
                },
                request_trust: settings.runtime.request_trust.clone(),
            },
        };

        let error = super::compose_application_router(
            AxumRouter::new(),
            ctx.clone(),
            ServerAuthRuntime::without_auth(other),
            serde_json::json!({}),
            runtime(true),
            &settings,
        )
        .expect_err("foreign auth context must be rejected");
        assert!(error.to_string().contains("different runtime"));

        let error = super::compose_application_router(
            AxumRouter::new(),
            ctx.clone(),
            ServerAuthRuntime::without_auth(ctx.clone()),
            serde_json::json!({}),
            runtime(false),
            &settings,
        )
        .expect_err("mismatched rate-limit policy must be rejected");
        assert!(error.to_string().contains("rate-limit policy"));
        assert!(!ctx.shared_contains::<rustok_core::ModuleRegistry>());
    }

    #[tokio::test]
    async fn native_dispatch_requires_explicit_coherent_http_admission() {
        use super::{RustokSettings, ServerAuthRuntime, ServerRuntimeContext};
        use crate::extractors::auth::HttpUserAdmission;
        use axum::{middleware as axum_middleware, routing::post};
        use rustok_api::{AuthContext, AuthContextExtension};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use uuid::Uuid;

        let runtime = ServerAuthRuntime::without_auth(ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        ));
        let calls = Arc::new(AtomicUsize::new(0));
        let app = AxumRouter::new().route(
            "/api/fn/test",
            post({
                let calls = calls.clone();
                move |scope: rustok_api::request::NativeReadScope| {
                    let calls = calls.clone();
                    async move {
                        scope
                            .read(async move {
                                calls.fetch_add(1, Ordering::SeqCst);
                                StatusCode::OK
                            })
                            .await
                            .expect("coherent native HTTP admission")
                    }
                }
            })
            .layer(axum_middleware::from_fn_with_state(
                runtime,
                super::native_server_fn_authority,
            )),
        );
        let make_request = || {
            Request::builder()
                .method("POST")
                .uri("/api/fn/test")
                .body(Body::empty())
                .unwrap()
        };
        let response = app.clone().oneshot(make_request()).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

        let mut injected = make_request();
        injected
            .extensions_mut()
            .insert(HttpUserAdmission::Anonymous);
        injected
            .headers_mut()
            .insert("authorization", "Bearer injected".parse().unwrap());
        assert_eq!(
            app.clone().oneshot(injected).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );

        let mut partial = make_request();
        partial
            .extensions_mut()
            .insert(HttpUserAdmission::Anonymous);
        partial
            .extensions_mut()
            .insert(AuthContextExtension(AuthContext {
                tenant_id: Uuid::new_v4(),
                user_id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                permissions: vec![],
                client_id: None,
                scopes: vec![],
                grant_type: "direct".into(),
            }));
        assert_eq!(
            app.clone().oneshot(partial).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let mut anonymous = make_request();
        anonymous
            .extensions_mut()
            .insert(HttpUserAdmission::Anonymous);
        assert_eq!(
            app.oneshot(anonymous).await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn index_native_json_routes_enforce_request_scope_without_embedded_admin() {
        use rustok_api::{
            AuthContext, AuthContextExtension, Permission, TenantContext, TenantContextExtension,
        };
        use uuid::Uuid;

        let app = super::index_http::routes(rustok_api::HostRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
        ))
        .route(
            "/api/fn/{*fn_name}",
            axum::routing::post(|| async { "embedded UI dispatcher" }),
        );
        let tenant_id = Uuid::new_v4();
        let tenant = TenantContext {
            id: tenant_id,
            slug: "fixture".into(),
            name: "Fixture".into(),
            domain: None,
            default_locale: "en".into(),
            settings: serde_json::json!({}),
            is_active: true,
        };
        let reader = AuthContext {
            tenant_id,
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            permissions: vec![Permission::SETTINGS_READ],
            client_id: None,
            scopes: vec![],
            grant_type: "user".into(),
        };
        let mut operator = reader.clone();
        operator.permissions.push(Permission::MODULES_MANAGE);
        let mut wrong_tenant = operator.clone();
        wrong_tenant.tenant_id = Uuid::new_v4();
        for (path, json, auth, expected) in [
            ("bootstrap", "{}", None, "Authentication required"),
            (
                "bootstrap",
                "{}",
                Some(&wrong_tenant),
                "Index admin access is denied",
            ),
            (
                "trigger-replay",
                r#"{"input":{"schema_module":"fixture","schema_entity":"record","schema_version":1,"locale":null}}"#,
                Some(&reader),
                "modules:manage required",
            ),
            (
                "cancel-job",
                r#"{"input":{"job_id":"malformed"}}"#,
                Some(&reader),
                "modules:manage required",
            ),
            (
                "retry-job",
                r#"{"input":{"job_id":"malformed","kind":"replay","reason":"reviewed"}}"#,
                Some(&operator),
                "Index replay runtime is unavailable",
            ),
        ] {
            let mut request = Request::builder()
                .method("POST")
                .uri(format!("/api/fn/index/{path}"))
                .header("content-type", "application/json")
                .header("accept", "application/json")
                .body(Body::from(json))
                .unwrap();
            request
                .extensions_mut()
                .insert(TenantContextExtension(tenant.clone()));
            if let Some(auth) = auth {
                request
                    .extensions_mut()
                    .insert(AuthContextExtension(auth.clone()));
            }
            let response = app.clone().oneshot(request).await.unwrap();
            assert!(!response.status().is_success());
            let body = to_bytes(response.into_body(), 4096).await.unwrap();
            assert!(
                String::from_utf8_lossy(&body).contains(expected),
                "{path}: {body:?}"
            );
        }
    }

    #[tokio::test]
    async fn index_standalone_relay_preserves_scope_and_exact_recovery_kind() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use axum::{Json, http::HeaderMap, routing::post};
        use rustok_index_admin::transport::IndexAdminUpstream;
        use serde_json::{Value, json};

        const PATH: &str = "/api/fn/index/retry-job";
        const JOB: &str = "a11c2db0-e2fd-417e-9199-f0cb11d4276c";
        let body =
            json!({"input": {"job_id": JOB, "kind": "reconciliation", "reason": "Reviewed"}});
        let received = Arc::new(AtomicUsize::new(0));
        let api = AxumRouter::new().route(
            PATH,
            post({
                let received = received.clone();
                let body = body.clone();
                move |headers: HeaderMap, Json(payload): Json<Value>| {
                    let (received, body) = (received.clone(), body.clone());
                    async move {
                        received.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(headers["authorization"], "Bearer fixture-token");
                        assert_eq!(headers["x-tenant-slug"], "fixture");
                        assert_eq!(headers["x-tenant-id"], "fixture");
                        assert_eq!(headers["x-rustok-index-relay"], "1");
                        assert!(!headers.contains_key("cookie"));
                        assert_eq!(payload, body);
                        Json(json!({"job_id": JOB, "outcome": "REQUEUED", "retry_epoch": 3}))
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream =
            IndexAdminUpstream::new(&format!("http://{}", listener.local_addr().unwrap()));
        let api_task = tokio::spawn(async move { axum::serve(listener, api).await.unwrap() });
        let standalone = AxumRouter::new().route(
            PATH,
            post(move |req| {
                let upstream = upstream.clone();
                async move {
                    leptos_axum::handle_server_fns_with_context(
                        move || leptos::prelude::provide_context(upstream.clone()),
                        req,
                    )
                    .await
                }
            }),
        );
        let request = |tenant_id: &str| {
            Request::builder()
                .method("POST")
                .uri(PATH)
                .header("content-type", "application/json")
                .header("accept", "application/json")
                .header("authorization", "Bearer fixture-token")
                .header("x-tenant-slug", "fixture")
                .header("x-tenant-id", tenant_id)
                .header("cookie", "not-forwarded=fixture")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        let denied = standalone
            .clone()
            .oneshot(request("other-tenant"))
            .await
            .unwrap();
        assert!(!denied.status().is_success());
        assert_eq!(received.load(Ordering::SeqCst), 0);
        let response = standalone.oneshot(request("fixture")).await.unwrap();
        api_task.abort();
        assert!(api_task.await.unwrap_err().is_cancelled());
        assert_eq!(received.load(Ordering::SeqCst), 1);
        assert!(response.status().is_success());
        let data: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(
            data,
            json!({"job_id": JOB, "outcome": "REQUEUED", "retry_epoch": 3})
        );
    }

    #[tokio::test]
    async fn mount_application_shell_routes_requests_to_nested_routers() {
        let admin_router = AxumRouter::new().route("/dashboard", get(|| async { "admin" }));
        let storefront_router = AxumRouter::new().route("/", get(|| async { "storefront" }));

        let app = mount_application_shell(
            AxumRouter::new(),
            Some(admin_router),
            Some(storefront_router),
        );

        let admin_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/dashboard")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(admin_response.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(admin_response.into_body(), usize::MAX)
                .await
                .unwrap(),
            "admin"
        );

        let storefront_response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(storefront_response.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(storefront_response.into_body(), usize::MAX)
                .await
                .unwrap(),
            "storefront"
        );
    }

    #[tokio::test]
    async fn mount_application_shell_skips_admin_and_storefront_for_headless_profile() {
        let app = mount_application_shell(AxumRouter::new(), None, None);

        let root_response = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(root_response.status(), StatusCode::NOT_FOUND);

        let admin_response = app
            .oneshot(
                Request::builder()
                    .uri("/admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(admin_response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn embedded_admin_fallback_does_not_conflict_with_existing_admin_routes() {
        let api_router = AxumRouter::new().route("/admin/orders", get(|| async { "commerce" }));
        let admin_router = AxumRouter::new().fallback(|| async { "admin-ui" });

        let app = mount_application_shell(api_router, Some(admin_router), None);

        let existing_admin_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/orders")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(existing_admin_response.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(existing_admin_response.into_body(), usize::MAX)
                .await
                .unwrap(),
            "commerce"
        );

        let embedded_admin_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/missing-route")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(embedded_admin_response.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(embedded_admin_response.into_body(), usize::MAX)
                .await
                .unwrap(),
            "admin-ui"
        );

        let unrelated_response = app
            .oneshot(
                Request::builder()
                    .uri("/unrelated")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unrelated_response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn mount_application_shell_supports_server_with_admin_profile() {
        let admin_router = AxumRouter::new().route("/dashboard", get(|| async { "admin" }));
        let app = mount_application_shell(AxumRouter::new(), Some(admin_router), None);

        let admin_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin/dashboard")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(admin_response.status(), StatusCode::OK);

        let root_response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(root_response.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn mount_application_shell_prioritizes_admin_root_over_storefront_wildcard_locale() {
        let admin_router = AxumRouter::new().fallback(|| async { "admin-root" });
        let storefront_router = AxumRouter::new()
            .route("/", get(|| async { "storefront-root" }))
            .route(
                "/{locale}",
                get(
                    |axum::extract::Path(loc): axum::extract::Path<String>| async move {
                        format!("storefront-{loc}")
                    },
                ),
            );

        let app = mount_application_shell(
            AxumRouter::new(),
            Some(admin_router),
            Some(storefront_router),
        );

        let admin_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/admin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(admin_response.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(admin_response.into_body(), usize::MAX)
                .await
                .unwrap(),
            "admin-root"
        );

        let storefront_response = app
            .oneshot(Request::builder().uri("/en").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(storefront_response.status(), StatusCode::OK);
        assert_eq!(
            to_bytes(storefront_response.into_body(), usize::MAX)
                .await
                .unwrap(),
            "storefront-en"
        );
    }

    #[tokio::test]
    async fn storefront_locale_routes_do_not_consume_nested_admin_paths() {
        let server = AxumRouter::new().route("/admin/blog/server", get(|| async { "server" }));
        let storefront =
            AxumRouter::new().route("/{locale}/blog/{slug}", get(|| async { "storefront" }));
        let admin = AxumRouter::new().fallback(|uri: axum::http::Uri| async move {
            uri.path_and_query().unwrap().as_str().to_owned()
        });
        let enabled =
            mount_application_shell(server.clone(), Some(admin), Some(storefront.clone()));
        let request = |path| Request::builder().uri(path).body(Body::empty()).unwrap();
        for (path, expected) in [
            ("/admin/blog/article?tab=edit", "/blog/article?tab=edit"),
            ("/admin/blog/server", "server"),
            ("/en/blog/article", "storefront"),
        ] {
            let response = enabled.clone().oneshot(request(path)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(
                to_bytes(response.into_body(), 4096).await.unwrap(),
                expected
            );
        }

        let disabled = mount_application_shell(server, None, Some(storefront));
        let response = disabled
            .oneshot(request("/admin/blog/article"))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        let error: rustok_web::ErrorBody = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(error.code, "not_found");
    }

    #[tokio::test]
    async fn bypassed_storefront_matches_do_not_supply_http_metric_labels() {
        const STOREFRONT_TEMPLATE: &str = "/{locale}/route-attribution-check/{slug}";
        let storefront =
            AxumRouter::new().route(STOREFRONT_TEMPLATE, get(|| async { "storefront document" }));
        let admin = AxumRouter::new().fallback(|| async { "admin document" });
        let app = mount_application_shell(AxumRouter::new(), Some(admin), Some(storefront));
        let app = crate::middleware::http_stack::apply_http_edge_stack(app, false, None, 10);
        let request = |path| Request::builder().uri(path).body(Body::empty()).unwrap();

        for (path, status, expected_bucket) in [
            (
                "/admin/route-attribution-check/a",
                StatusCode::OK,
                "/admin/:unmatched",
            ),
            (
                "/api/route-attribution-check/a",
                StatusCode::NOT_FOUND,
                "/api/:not_found",
            ),
        ] {
            let status_code = status.as_str();
            let wrong = rustok_telemetry::HTTP_REQUESTS_TOTAL.with_label_values(&[
                "GET",
                STOREFRONT_TEMPLATE,
                status_code,
            ]);
            let right = rustok_telemetry::HTTP_REQUESTS_TOTAL.with_label_values(&[
                "GET",
                expected_bucket,
                status_code,
            ]);
            let (wrong_before, right_before) = (wrong.get(), right.get());

            let response = app.clone().oneshot(request(path)).await.unwrap();
            assert_eq!(response.status(), status, "{path}");
            assert_eq!(wrong.get(), wrong_before, "{path}");
            assert!(right.get() > right_before, "{path}");
        }
    }

    #[tokio::test]
    async fn storefront_locale_routes_do_not_consume_unmatched_server_api_paths() {
        let api = AxumRouter::new().route("/api/known", get(|| async { "real API" }));
        let storefront = AxumRouter::new()
            .route("/{locale}", get(|| async { "storefront document" }))
            .route(
                "/{locale}/blog/{slug}",
                get(|| async { "storefront article" }),
            );
        let admin = AxumRouter::new().fallback(|| async { "admin document" });
        let app = mount_application_shell(api, Some(admin), Some(storefront));

        for path in ["/api", "/api/blog/article", "/graphql"] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            let error: rustok_web::ErrorBody = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(error.code, "not_found", "{path}");
        }

        for (path, expected) in [
            ("/api/known", "real API"),
            ("/en/blog/article", "storefront article"),
            ("/apiary", "storefront document"),
            ("/admin", "admin document"),
        ] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(
                to_bytes(response.into_body(), 4096).await.unwrap(),
                expected
            );
        }
    }

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn admin_asset_response_supports_if_none_match() {
        use super::admin_asset_response;
        use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG};

        let content = b"console.log('asset');";
        let ok_res = admin_asset_response(
            "pkg/app-0123456789abcdef.js",
            fixture_asset(content),
            None,
            None,
            false,
        );
        assert_eq!(ok_res.status(), StatusCode::OK);
        let etag = ok_res.headers().get(ETAG).unwrap().to_str().unwrap();

        let not_modified_res = admin_asset_response(
            "pkg/app-0123456789abcdef.js",
            fixture_asset(content),
            None,
            Some(etag.as_bytes()),
            false,
        );
        assert_eq!(not_modified_res.status(), StatusCode::NOT_MODIFIED);
        // Both responses must carry the caching contract a CDN relies on: a
        // content type, an immutable cache policy for hashed assets and a
        // validator. Before the header helper existed these were `expect()`
        // calls on the request path.
        for response in [&ok_res, &not_modified_res] {
            let headers = response.headers();
            assert!(headers.get(CONTENT_TYPE).is_some());
            assert_eq!(
                headers.get(CACHE_CONTROL).unwrap().to_str().unwrap(),
                "public, max-age=31536000, immutable"
            );
            assert_eq!(headers.get(ETAG).unwrap().to_str().unwrap(), etag);
        }
    }

    #[cfg(feature = "embed-admin")]
    #[test]
    fn admin_asset_condition_combines_repeated_header_fields() {
        use axum::http::{HeaderMap, HeaderValue, header::IF_NONE_MATCH};

        let mut headers = HeaderMap::new();
        assert!(super::entity_tag_field(&headers, IF_NONE_MATCH).is_none());
        headers.append(IF_NONE_MATCH, HeaderValue::from_static("\"old\""));
        headers.append(IF_NONE_MATCH, HeaderValue::from_static("W/\"current\""));
        assert_eq!(
            super::entity_tag_field(&headers, IF_NONE_MATCH).as_deref(),
            Some(b"\"old\",W/\"current\"".as_slice())
        );
    }

    #[cfg(feature = "embed-admin")]
    #[test]
    fn admin_asset_revalidates_mixed_opaque_byte_tags_across_field_lines() {
        use axum::http::{
            HeaderMap, HeaderValue,
            header::{ETAG, IF_NONE_MATCH},
        };

        let content = fixture_asset(b"cached asset".as_slice());
        let current = super::admin_asset_response("asset.js", content.clone(), None, None, false);
        let mut headers = HeaderMap::new();
        headers.append(
            IF_NONE_MATCH,
            HeaderValue::from_bytes(b"\"\xff,other\"").unwrap(),
        );
        headers.append(IF_NONE_MATCH, current.headers()[ETAG].clone());
        let condition = super::entity_tag_field(&headers, IF_NONE_MATCH);

        let response =
            super::admin_asset_response("asset.js", content, None, condition.as_deref(), false);
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    }

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn admin_asset_condition_respects_opaque_tag_boundaries() {
        use super::admin_if_none_match_matches as matches;

        assert!(matches(b" \t* \t", b"\"current\""));
        assert!(matches(b", \"other,tag\", W/\"current\",", b"\"current\""));
        assert!(!matches(b"\"other,current\"", b"\"current\""));
        assert!(!matches(b"\"current\", *", b"\"current\""));
        assert!(!matches(b"\"current\" \"bad\"", b"\"current\""));
    }

    #[cfg(feature = "embed-admin")]
    #[test]
    fn admin_asset_if_match_has_precedence_over_cache_revalidation() {
        use axum::http::{
            HeaderMap, HeaderValue,
            header::{CACHE_CONTROL, ETAG, IF_MATCH, IF_NONE_MATCH, VARY},
        };

        let content = fixture_asset(b"cached admin asset".as_slice());
        let mut headers = HeaderMap::new();
        let initial =
            super::admin_asset_http_response("asset.js", content.clone(), None, &headers, false);
        let weak = &initial.headers()[ETAG];
        let strong = weak.to_str().unwrap().strip_prefix("W/").unwrap();
        headers.insert(IF_NONE_MATCH, weak.clone());
        for candidate in [weak.clone(), HeaderValue::from_str(strong).unwrap()] {
            headers.insert(IF_MATCH, candidate);
            for head in [false, true] {
                let failed = super::admin_asset_http_response(
                    "asset.js",
                    content.clone(),
                    None,
                    &headers,
                    head,
                );
                assert_eq!(failed.status(), StatusCode::PRECONDITION_FAILED);
            }
        }
        headers.insert(IF_MATCH, HeaderValue::from_static("*"));
        let revalidated =
            super::admin_asset_http_response("asset.js", content, None, &headers, true);
        assert_eq!(revalidated.status(), StatusCode::NOT_MODIFIED);
        for name in [CACHE_CONTROL, ETAG, VARY] {
            assert_eq!(
                revalidated.headers().get(&name),
                initial.headers().get(&name)
            );
        }
    }

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn admin_asset_validators_are_weak_and_preserve_encoding_variance() {
        use super::admin_asset_response;
        use axum::http::header::{ETAG, VARY};

        let response = |condition: Option<&str>, is_head| {
            admin_asset_response(
                "output.css",
                fixture_asset(b"body { color: red; }"),
                None,
                condition.map(str::as_bytes),
                is_head,
            )
        };
        let initial = response(None, false);
        let tag = initial.headers().get(ETAG).unwrap().to_str().unwrap();
        let strong_form = tag.strip_prefix("W/").expect("weak content validator");
        assert_eq!(strong_form.len(), 66); // quoted full SHA-256 digest
        let list = format!("\"old\", {strong_form}");

        for condition in [tag, strong_form, list.as_str(), "*"] {
            for is_head in [false, true] {
                let revalidated = response(Some(condition), is_head);
                assert_eq!(revalidated.status(), StatusCode::NOT_MODIFIED);
                assert_eq!(revalidated.headers().get(ETAG), initial.headers().get(ETAG));
                assert_eq!(revalidated.headers().get(VARY).unwrap(), "Accept-Encoding");
            }
        }
        let stale = response(Some("W/\"old\""), false);
        assert_eq!(stale.status(), StatusCode::OK);
        assert_eq!(stale.headers().get(VARY).unwrap(), "Accept-Encoding");
        let updated = admin_asset_response(
            "output.css",
            fixture_asset(b"body { color: blue; }"),
            None,
            Some(tag.as_bytes()),
            false,
        );
        assert_eq!(updated.status(), StatusCode::OK);
        assert_ne!(updated.headers().get(ETAG), initial.headers().get(ETAG));
    }

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn admin_asset_validator_uses_the_bundle_digest() {
        use axum::http::header::ETAG;

        let mut asset = fixture_asset(b"fixture bytes");
        asset.digest = [0x12; 32];
        let response = super::admin_asset_response("app.js", asset, None, None, false);
        assert_eq!(
            response.headers()[ETAG].to_str().unwrap(),
            format!("W/\"{}\"", "12".repeat(32))
        );
    }

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn stable_name_admin_assets_are_revalidated_after_deployments() {
        use super::admin_asset_response;
        use axum::http::header::{CACHE_CONTROL, ETAG};

        let content = b"stable asset";
        for path in [
            "output.css",
            "richtext/frame/leptos-adapter.mjs",
            "richtext/frame/asset-manifest.json",
        ] {
            let response = admin_asset_response(path, fixture_asset(content), None, None, false);
            let headers = response.headers();
            assert_eq!(
                headers
                    .get(CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok()),
                Some("no-cache"),
                "{path}"
            );
            let etag = headers
                .get(ETAG)
                .and_then(|value| value.to_str().ok())
                .expect("stable assets retain a content validator");
            let revalidated = admin_asset_response(
                path,
                fixture_asset(content),
                None,
                Some(etag.as_bytes()),
                false,
            );
            assert_eq!(revalidated.status(), StatusCode::NOT_MODIFIED, "{path}");
            assert_eq!(
                revalidated
                    .headers()
                    .get(CACHE_CONTROL)
                    .and_then(|value| value.to_str().ok()),
                Some("no-cache"),
                "{path}"
            );
        }
    }

    #[cfg(feature = "embed-admin-assets")]
    #[tokio::test]
    async fn embedded_admin_get_reuses_borrowed_asset_bytes() {
        use http_body::Body as _;
        use std::{future::poll_fn, pin::Pin};

        static BUNDLE_BYTES: &[u8] = b"embedded JavaScript bundle";
        let response = super::admin_asset_response(
            "pkg/admin-1234abcd.js",
            fixture_asset(BUNDLE_BYTES),
            None,
            None,
            false,
        );
        let mut body = response.into_body();
        let data = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx))
            .await
            .expect("asset frame")
            .expect("asset body succeeds")
            .into_data()
            .expect("asset data");
        assert_eq!(data.as_ref(), BUNDLE_BYTES);
        assert_eq!(data.as_ptr(), BUNDLE_BYTES.as_ptr());
    }

    #[cfg(feature = "embed-admin")]
    #[tokio::test]
    async fn embedded_admin_head_with_encoding_does_not_advertise_the_identity_length() {
        use axum::{
            Router,
            body::{Body, to_bytes},
            extract::Request,
            http::{
                Method,
                header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, ETAG, VARY},
            },
        };
        use tower::ServiceExt;

        static ASSET: [u8; 1024] = [b'a'; 1024];
        let router = Router::new()
            .route("/unused", axum::routing::get(|| async {}))
            .fallback(|request: Request| async move {
                super::admin_asset_http_response(
                    "app.js",
                    fixture_asset(&ASSET),
                    None,
                    request.headers(),
                    request.method() == Method::HEAD,
                )
            });
        let router = crate::middleware::http_stack::apply_http_edge_stack(router, false, None, 10);
        let request = |method, encoded| {
            let mut builder = Request::builder().method(method).uri("/app.js");
            if encoded {
                builder = builder.header(ACCEPT_ENCODING, "gzip");
            }
            builder.body(Body::empty()).unwrap()
        };
        let get = router
            .clone()
            .oneshot(request(Method::GET, true))
            .await
            .unwrap();
        let head = router
            .clone()
            .oneshot(request(Method::HEAD, true))
            .await
            .unwrap();
        let identity = router.oneshot(request(Method::HEAD, false)).await.unwrap();

        assert_eq!(get.headers()[CONTENT_ENCODING], "gzip");
        assert!(!head.headers().contains_key(CONTENT_LENGTH));
        assert_eq!(head.headers()[ETAG], get.headers()[ETAG]);
        assert!(
            head.headers()
                .get_all(VARY)
                .iter()
                .any(|value| { value.as_bytes().eq_ignore_ascii_case(b"accept-encoding") })
        );
        assert_eq!(identity.headers()[CONTENT_LENGTH], "1024");
        assert!(to_bytes(head.into_body(), 32).await.unwrap().is_empty());
    }

    #[cfg(feature = "embed-admin-assets")]
    #[tokio::test]
    async fn admin_asset_head_response_preserves_get_length_without_a_body() {
        use super::admin_asset_response;
        use axum::http::header::CONTENT_LENGTH;

        let content = b"console.log('head');";
        let get_response = admin_asset_response(
            "pkg/app-0123456789abcdef.js",
            fixture_asset(content),
            None,
            None,
            false,
        );
        let head_response = admin_asset_response(
            "pkg/app-0123456789abcdef.js",
            fixture_asset(content),
            None,
            None,
            true,
        );
        let expected_length = content.len().to_string();

        assert_eq!(head_response.status(), StatusCode::OK);
        assert_eq!(
            head_response.headers().get(CONTENT_LENGTH),
            get_response.headers().get(CONTENT_LENGTH)
        );
        assert_eq!(
            head_response
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok()),
            Some(expected_length.as_str())
        );
        let body = to_bytes(head_response.into_body(), 64)
            .await
            .expect("read HEAD response body");
        assert!(body.is_empty());
    }

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn document_asset_response_is_never_cached_and_typed_as_html() {
        use super::admin_asset_response;
        use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG};

        let response = admin_asset_response(
            "index.html",
            fixture_asset(b"<html></html>".as_slice()),
            None,
            None,
            false,
        );

        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert!(
            headers
                .get(CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        assert_eq!(
            headers.get(CACHE_CONTROL).unwrap().to_str().unwrap(),
            "no-cache"
        );
        // Documents are revalidated on every load and carry no content hash.
        assert!(headers.get(ETAG).is_none());
    }

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn malformed_header_input_falls_back_instead_of_panicking() {
        use super::header_value;

        // A CR/LF inside a header value is invalid; the helper must return a
        // usable value rather than unwinding on the request path.
        let value = header_value("text/plain\r\nX-Injected: 1", "application/octet-stream");
        assert_eq!(value.to_str().unwrap(), "application/octet-stream");

        let valid = header_value("text/css", "application/octet-stream");
        assert_eq!(valid.to_str().unwrap(), "text/css");
    }

    #[cfg(feature = "embed-admin-assets")]
    #[test]
    fn trusted_admin_asset_scripts_and_styles_receive_csp_nonce() {
        let nonce = CspNonce::generate();
        let html = r#"<style>.app{display:block}</style><script src="/pkg/app.js"></script><script>bootstrap()</script>"#;

        let rendered = nonce_trusted_admin_elements(html, &nonce);

        assert_eq!(
            rendered,
            format!(
                r#"<style nonce="{0}">.app{{display:block}}</style><script nonce="{0}" src="/pkg/app.js"></script><script nonce="{0}">bootstrap()</script>"#,
                nonce.as_str()
            )
        );
    }

    #[cfg(not(feature = "embed-admin"))]
    #[tokio::test]
    async fn disabled_admin_router_reports_the_actual_enablement_feature() {
        let response = build_admin_router()
            .oneshot(Request::builder().uri("/any").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let message = String::from_utf8(body.to_vec()).unwrap();
        assert!(message.contains("feature `embed-admin`"));
        assert!(!message.contains("feature `embed-admin-assets`"));
    }

    #[cfg(not(feature = "embed-admin"))]
    #[tokio::test]
    async fn disabled_admin_router_returns_service_unavailable() {
        let response = build_admin_router()
            .oneshot(Request::builder().uri("/any").body(Body::empty()).unwrap())
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[cfg(feature = "mod-translation")]
    mod translation {
        use std::sync::Arc;

        use axum::{
            Router,
            body::{Body, to_bytes},
            http::{Request, StatusCode, header},
        };
        use chrono::{Duration, Utc};
        use rustok_api::{Action, Resource};
        use rustok_build::DeploymentProfile;
        use rustok_cache::CacheService;
        use rustok_channel::ChannelService;
        use rustok_core::{UserRole, events::EventTransport};
        use rustok_outbox::{OutboxTransport, SysEventsMigration};
        use rustok_tenant::{
            PortActor, PortContext, TenantLocalePolicyPort, TenantService, entities::tenant_locale,
        };
        use sea_orm::{ActiveModelTrait, EntityTrait, Set};
        use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
        use tower::ServiceExt;
        use uuid::Uuid;

        // Link the owner-owned server-function inventory into this isolated host profile.
        use rustok_translation_admin as _;

        use super::super::compose_application_router;
        use crate::{
            auth::encode_access_token,
            common::settings::{RuntimeHostMode, RustokSettings},
            graphql::schema::{Mutation, Query, Subscription},
            middleware::{
                rate_limit::{
                    PathRateLimitMiddlewareState, PathRateLimitPolicy, RateLimitConfig, RateLimiter,
                },
                tenant,
            },
            models::{
                _entities::{permissions, role_permissions, roles, user_roles},
                sessions, tenants, users,
            },
            modules::{DeploymentSurfaceContract, build_registry},
            services::{
                app_runtime::AppRuntimeBootstrap,
                server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext},
            },
        };

        const EXECUTE_PATH: &str = "/api/fn/translation-admin/execute";
        const READ_POLICY_BODY: &str = "operation%5Boperation%5D=read_policy";

        async fn setup_database() -> sea_orm::DatabaseConnection {
            const PLATFORM_MIGRATIONS: &[&str] = &[
                "m20250101_000001_create_tenants",
                "m20250101_000002_create_users",
                "m20250101_000004_create_sessions",
                "m20250101_000005_create_roles_and_permissions",
                "m20250130_000004_create_tenant_locales",
                "m20261025_000001_add_user_login_lockout",
                "m20261025_000003_add_session_reuse_detection",
                "m20261101_000001_add_user_password_changed_at",
            ];
            const CHANNEL_MIGRATIONS: &[&str] = &[
                "m20260325_000001_create_channels",
                "m20260327_000006_add_channels_is_default",
                "m20260327_000007_create_channel_resolution_policy_sets",
                "m20260327_000008_create_channel_resolution_policy_rules",
            ];

            let database = rustok_test_utils::db::setup_test_db().await;
            let manager = SchemaManager::new(&database);

            for migration in rustok_migrations::Migrator::migrations() {
                if PLATFORM_MIGRATIONS.contains(&migration.name().to_string().as_str()) {
                    migration
                        .up(&manager)
                        .await
                        .expect("migrate platform request boundary");
                }
            }
            for migration in rustok_tenant::migrations::migrations() {
                migration
                    .up(&manager)
                    .await
                    .expect("migrate tenant locale policy");
            }
            for migration in rustok_channel::migrations::migrations() {
                if CHANNEL_MIGRATIONS.contains(&migration.name().to_string().as_str()) {
                    migration
                        .up(&manager)
                        .await
                        .expect("migrate channel request boundary");
                }
            }
            SysEventsMigration
                .up(&manager)
                .await
                .expect("migrate transactional outbox");
            for migration in rustok_translation::migrations::migrations() {
                migration.up(&manager).await.expect("migrate Translation");
            }

            database
        }

        async fn insert_tenant(
            database: &sea_orm::DatabaseConnection,
            slug: &str,
        ) -> tenants::Model {
            tenants::ActiveModel::new("Translation router tenant", slug)
                .insert(database)
                .await
                .expect("insert tenant")
        }

        async fn insert_reader(
            database: &sea_orm::DatabaseConnection,
            tenant_id: Uuid,
        ) -> (users::Model, Uuid) {
            let user = users::ActiveModel::new(
                tenant_id,
                "translation-router@example.com",
                "not-used-by-token-validation",
            )
            .insert(database)
            .await
            .expect("insert user");
            let session_id = Uuid::new_v4();
            let mut session = sessions::ActiveModel::new(
                tenant_id,
                user.id,
                "translation-router-refresh-token".to_string(),
                Utc::now() + Duration::hours(1),
                None,
                None,
            );
            session.id = Set(session_id);
            session.insert(database).await.expect("insert session");

            let now = Utc::now().fixed_offset();
            let role_id = Uuid::new_v4();
            roles::Entity::insert(roles::ActiveModel {
                id: Set(role_id),
                tenant_id: Set(tenant_id),
                name: Set("Translation reader".to_string()),
                slug: Set("translation_reader".to_string()),
                description: Set(Some(
                    "Application-router Translation evidence role".to_string(),
                )),
                is_system: Set(false),
                created_at: Set(now),
                updated_at: Set(now),
            })
            .exec(database)
            .await
            .expect("insert role");

            let permission_id = Uuid::new_v4();
            permissions::Entity::insert(permissions::ActiveModel {
                id: Set(permission_id),
                tenant_id: Set(tenant_id),
                resource: Set(Resource::Translations.to_string()),
                action: Set(Action::Read.to_string()),
                description: Set(Some("Read Translation policy".to_string())),
                created_at: Set(now),
            })
            .exec(database)
            .await
            .expect("insert permission");
            role_permissions::Entity::insert(role_permissions::ActiveModel {
                id: Set(Uuid::new_v4()),
                role_id: Set(role_id),
                permission_id: Set(permission_id),
            })
            .exec(database)
            .await
            .expect("bind role permission");
            user_roles::Entity::insert(user_roles::ActiveModel {
                id: Set(Uuid::new_v4()),
                user_id: Set(user.id),
                role_id: Set(role_id),
            })
            .exec(database)
            .await
            .expect("bind user role");

            (user, session_id)
        }

        async fn insert_locales(database: &sea_orm::DatabaseConnection, tenant_id: Uuid) {
            let now = Utc::now().fixed_offset();
            for (locale, name, is_default, fallback_locale) in [
                ("en", "English", true, None),
                ("de-DE", "Deutsch", false, Some("en")),
            ] {
                tenant_locale::Entity::insert(tenant_locale::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    tenant_id: Set(tenant_id),
                    locale: Set(locale.to_string()),
                    name: Set(name.to_string()),
                    native_name: Set(name.to_string()),
                    is_default: Set(is_default),
                    is_enabled: Set(true),
                    fallback_locale: Set(fallback_locale.map(str::to_string)),
                    policy_revision: Set(0),
                    created_at: Set(now),
                    updated_at: Set(now),
                })
                .exec(database)
                .await
                .expect("insert tenant locale");
            }
        }

        fn request(tenant_id: Uuid, access_token: &str) -> Request<Body> {
            Request::builder()
                .method("POST")
                .uri(EXECUTE_PATH)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::ACCEPT, "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
                .header("X-Tenant-ID", tenant_id.to_string())
                .header(header::ACCEPT_LANGUAGE, "de-DE,de;q=0.9")
                .body(Body::from(READ_POLICY_BODY))
                .expect("build Translation server-function request")
        }

        #[tokio::test]
        async fn application_router_executes_authenticated_server_function() {
            let database = setup_database().await;
            let tenant = insert_tenant(&database, "translation-router").await;
            let other_tenant = insert_tenant(&database, "translation-router-other").await;
            insert_locales(&database, tenant.id).await;
            let (user, session_id) = insert_reader(&database, tenant.id).await;
            TenantService::new(database.clone())
                .read_locale_policy(
                    PortContext::new(
                        tenant.id.to_string(),
                        PortActor::service("rustok-server.translation-router-test"),
                        "de-DE",
                        "translation-router-locale-preflight",
                    )
                    .with_deadline(std::time::Duration::from_secs(2)),
                )
                .await
                .expect("read tenant locale policy through production port");
            let channels = ChannelService::new(database.clone());
            channels
                .list_active_resolution_rules(tenant.id)
                .await
                .expect("read channel resolution policies");
            channels
                .get_default_channel(tenant.id)
                .await
                .expect("read default channel");

            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = RuntimeHostMode::Api;
            let runtime_context = ServerRuntimeContext::new(database.clone(), settings.clone());
            let cache = CacheService::from_url(None);
            tenant::init_tenant_cache_infrastructure(&runtime_context, &cache)
                .await
                .expect("tenant cache infrastructure");
            runtime_context.shared_insert(cache);
            let event_transport: Arc<dyn EventTransport> =
                Arc::new(OutboxTransport::new(database.clone()));
            runtime_context.shared_insert(event_transport);
            runtime_context.shared_insert(
                crate::services::event_bus::transactional_event_bus_from_context(&runtime_context),
            );
            // Production initializes a filesystem/S3 storage backend at
            // this point (`init_storage`); module routes only need the
            // handle to exist, so the in-memory backend keeps the
            // fixture hermetic.
            runtime_context.shared_insert(rustok_storage::StorageRuntime::in_memory());

            let auth_config = crate::auth::test_auth_config(
                "translation-router-test-secret-with-32-bytes".to_string(),
            );
            // Mirror production host composition (`app_runtime` bootstrap):
            // build the real shared runtime extensions for the generated
            // registry so optional module routers find the provider
            // handles they hard-require.
            let registry = build_registry();
            let runtime_extensions = crate::services::module_event_dispatcher::build_shared_runtime_extensions_with_host_providers(
                &registry,
                &settings,
                runtime_context.clone(),
                auth_config.clone(),
            )
            .expect("build shared runtime extensions");
            runtime_context.shared_insert(runtime_extensions.clone());
            // Deliberately unlike production, the registry is not inserted
            // into the server runtime context: that activates dormant-grant
            // filtering in the auth extractor, which resolves the tenant's
            // effective module policy from platform-composition tables this
            // minimal fixture does not migrate. The native server-function
            // context still receives a minimal immutable host snapshot.
            let host = runtime_extensions.apply_to_host_runtime(
                rustok_api::HostRuntimeContext::new(runtime_context.db_clone())
                    .with_shared_value(
                        crate::services::event_bus::transactional_event_bus_from_context(
                            &runtime_context,
                        ),
                    )
                    .with_shared_value(registry.clone())
                    .with_shared_value(
                        runtime_context
                            .shared_get::<rustok_storage::StorageRuntime>()
                            .expect("test storage runtime"),
                    ),
            );
            let host =
                crate::services::commerce_provider_runtime::attach_commerce_provider_registries(
                    host,
                    &runtime_context,
                )
                .expect("compose test commerce providers");
            runtime_context.shared_insert(crate::services::host_runtime::SharedHostRuntimeContext(
                host.with_shared_value(runtime_extensions),
            ));
            let access_token = encode_access_token(
                &auth_config,
                user.id,
                tenant.id,
                UserRole::Customer,
                session_id,
            )
            .expect("encode access token");
            let rate_limit_state = PathRateLimitMiddlewareState {
                policies: Arc::new(vec![PathRateLimitPolicy {
                    limiter: Arc::new(RateLimiter::new(RateLimitConfig::disabled())),
                    paths: crate::middleware::rate_limit::RateLimitPaths::Prefixes(vec!["/api/"]),
                }]),
                auth_config: Some(auth_config.clone()),
                trusted_auth_dimensions: settings.rate_limit.trusted_auth_dimensions,
                request_trust: settings.runtime.request_trust.clone(),
            };
            let runtime = AppRuntimeBootstrap {
                deployment_surfaces: DeploymentSurfaceContract {
                    profile: DeploymentProfile::HeadlessApi,
                    embed_admin: false,
                    embed_storefront: false,
                },
                registry,
                graphql_schema: Some(Arc::new(
                    async_graphql::Schema::build(
                        Query::default(),
                        Mutation::default(),
                        Subscription::default(),
                    )
                    .finish(),
                )),
                rate_limit_state,
            };
            let app = compose_application_router(
                Router::new(),
                runtime_context.clone(),
                ServerAuthRuntime::new(runtime_context, auth_config),
                serde_json::json!({}),
                runtime,
                &settings,
            )
            .expect("compose application router");

            let response = app
                .clone()
                .oneshot(request(tenant.id, &access_token))
                .await
                .expect("execute Translation request");
            let status = response.status();
            let headers = response.headers().clone();
            let body = to_bytes(response.into_body(), 1024 * 1024)
                .await
                .expect("read Translation response");
            assert_eq!(
                status,
                StatusCode::OK,
                "unexpected Translation response with headers {headers:?}: {}",
                String::from_utf8_lossy(&body)
            );
            assert_eq!(
                headers
                    .get(header::CONTENT_LANGUAGE)
                    .and_then(|value| value.to_str().ok()),
                Some("de-DE")
            );
            assert_eq!(
                headers
                    .get("x-content-type-options")
                    .and_then(|value| value.to_str().ok()),
                Some("nosniff")
            );
            let payload: serde_json::Value =
                serde_json::from_slice(&body).expect("decode Translation response");
            assert_eq!(payload["result"], "policy");
            assert_eq!(payload["value"]["tenantId"], tenant.id.to_string());
            assert_eq!(payload["value"]["tenantLocalePolicyRevision"], 0);

            let rejected = app
                .oneshot(request(other_tenant.id, &access_token))
                .await
                .expect("execute cross-tenant Translation request");
            assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
            let body = to_bytes(rejected.into_body(), 1024 * 1024)
                .await
                .expect("read cross-tenant rejection");
            assert_eq!(body, "Token belongs to another tenant");
        }
    }
}

#[cfg(all(test, any(feature = "embed-admin", feature = "embed-storefront")))]
mod native_release_surface_tests;
