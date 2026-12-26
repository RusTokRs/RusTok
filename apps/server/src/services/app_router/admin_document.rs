//! Cookie-to-native admission for the selected embedded Admin document only.
//! The outer HTTP resolver has already established the tenant and anonymous
//! request. Do not convert an ambient cookie on any explicit API route.
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use rustok_api::{HostAuthorityContext, HostRuntimeContext, TenantContextExtension};
use rustok_auth_ui::{
    core::{session_id_from_access_token, tenant_id_from_access_token},
    ui::leptos::{
        ServerAuthSnapshot,
        ssr::{
            SnapshotTenant, apply_snapshot_cookie, is_document_navigation, mark_private,
            verified_snapshot_from_headers,
        },
    },
};
use tower::ServiceExt;

use crate::{
    extractors::auth::{
        CurrentUser, HttpUserAdmission, capture_native_document_read_authority,
        validate_native_http_admission,
    },
    middleware::auth_context::resolve_optional,
    services::server_runtime_context::ServerAuthRuntime,
};

use super::{
    admin_hydration_package_dir, admin_subresource_navigation, is_admin_static_asset_path,
};

/// Keep even the final serialized HTML chunks inside the request's original
/// authority lifetime. Do not allow arbitrary buffered document sizes.
const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone)]
struct Candidate(ServerAuthSnapshot);

#[derive(Clone)]
struct Authority {
    auth: ServerAuthRuntime,
    host: HostRuntimeContext,
}

/// Called only after the actual mounted Admin dispatcher selected its fallback.
/// A separate nested route reuses the same canonical HTTP admission middleware,
/// rather than replacing an already admitted scope or trusting a UI snapshot.
pub(super) fn with_document_authority(
    router: Router,
    auth: ServerAuthRuntime,
    host: HostRuntimeContext,
) -> Router {
    let document_router = router.clone();
    let admitted = Router::new()
        .fallback(move |request: Request| {
            let document_router = document_router.clone();
            async move { super::dispatch_embedded_admin_fallback(document_router, request).await }
        })
        .layer(middleware::from_fn_with_state(
            Authority {
                auth: auth.clone(),
                host,
            },
            admit,
        ))
        .layer(middleware::from_fn_with_state(
            auth.clone(),
            resolve_optional,
        ));
    Router::new().fallback(move |request: Request| {
        let original = router.clone();
        let admitted = admitted.clone();
        let auth = auth.clone();
        async move { dispatch(original, admitted, auth, request).await }
    })
}

fn eligible(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    let path = path.trim_start_matches('/').trim_end_matches('/');
    // Guest Auth routes own their existing session transitions; SSR never
    // consumes a refresh cookie before those routes, HEAD, or speculative IO.
    if matches!(
        path,
        "login"
            | "register"
            | "accept-invite"
            | "reset"
            | "reset-password"
            | "verify-email"
            | "install"
    ) || is_admin_static_asset_path(path)
        || admin_subresource_navigation(headers)
        || headers.contains_key(header::AUTHORIZATION)
        || !is_document_navigation(method, headers)
    {
        return false;
    }
    // Only the top-level document may initiate this embedded refresh.
    // The shared navigation helper also covers frames for other hosts.
    let mut destinations = headers.get_all("sec-fetch-dest").iter();
    if destinations
        .next()
        .is_some_and(|dest| dest.to_str().ok() != Some("document"))
        || destinations.next().is_some()
    {
        return false;
    }
    let mut sites = headers.get_all("sec-fetch-site").iter();
    sites
        .next()
        .is_none_or(|site| matches!(site.to_str().ok(), Some("same-origin" | "none")))
        && sites.next().is_none()
}

async fn run(router: Router, request: Request) -> Response {
    match router.oneshot(request).await {
        Ok(response) => response,
        Err(error) => match error {},
    }
}

async fn dispatch(
    original: Router,
    admitted: Router,
    auth: ServerAuthRuntime,
    request: Request,
) -> Response {
    if !eligible(request.method(), request.uri().path(), request.headers())
        || admin_hydration_package_dir().is_none()
        || request.extensions().get::<rustok_web::CspNonce>().is_none()
        || request.extensions().get::<HostAuthorityContext>().is_some()
    {
        return run(original, request).await;
    }
    let (mut parts, body) = request.into_parts();
    // Only the canonical anonymous admission may be upgraded for this
    // document. Explicit or inconsistent credentials never become cookie auth.
    if !matches!(
        validate_native_http_admission(&mut parts, &auth).await,
        Ok(false)
    ) {
        return run(original, Request::from_parts(parts, body)).await;
    }
    let Some(tenant) = parts.extensions.get::<TenantContextExtension>() else {
        return run(original, Request::from_parts(parts, body)).await;
    };
    let id = tenant.0.id.to_string();
    let (snapshot, cookie) = verified_snapshot_from_headers(
        &parts.headers,
        SnapshotTenant::RequestScoped {
            slug: &tenant.0.slug,
            id: &id,
        },
    )
    .await;
    let Some(cookie) = cookie else {
        return run(original, Request::from_parts(parts, body)).await;
    };
    // A successful owner exchange rotated the envelope. Return that cookie
    // even if native admission or document rendering subsequently refuses.
    let response = if let Some(session) = snapshot.session.as_ref()
        && snapshot.user.is_some()
        && let Ok(mut bearer) = HeaderValue::from_str(&format!("Bearer {}", session.token))
    {
        // Reconstruct the mounted path for the same HTTP route admission
        // predicates as the original request. The inner document dispatcher
        // strips it again only after authentication, as on the outer path.
        let mounted = format!(
            "/admin{}",
            parts.uri.path_and_query().map_or("/", |path| path.as_str())
        );
        if let Ok(uri) = mounted.parse() {
            parts.uri = uri;
            bearer.set_sensitive(true);
            parts.headers.insert(header::AUTHORIZATION, bearer);
            parts.extensions.remove::<HttpUserAdmission>();
            parts.extensions.insert(Candidate(snapshot));
            run(admitted, Request::from_parts(parts, body)).await
        } else {
            unavailable()
        }
    } else {
        unavailable()
    };
    let mut response = response;
    apply_snapshot_cookie(&mut response, Some(cookie));
    response
}

fn matches_identity(
    snapshot: &ServerAuthSnapshot,
    current: &CurrentUser,
    tenant: &rustok_api::TenantContext,
) -> bool {
    let (Some(session), Some(user)) = (&snapshot.session, &snapshot.user) else {
        return false;
    };
    current.principal_kind.is_direct_user()
        && !current.session_id.is_nil()
        && current.user.tenant_id == tenant.id
        && tenant.is_active
        && session.tenant == tenant.slug
        && tenant_id_from_access_token(&session.token).as_deref()
            == Some(tenant.id.to_string().as_str())
        && session_id_from_access_token(&session.token).as_deref()
            == Some(current.session_id.to_string().as_str())
        && user.id == current.user.id.to_string()
}

fn matches_projection(snapshot: &ServerAuthSnapshot, current: &CurrentUser) -> bool {
    let Some(user) = snapshot.user.as_ref() else {
        return false;
    };
    if user.email != current.user.email
        || user.name != current.user.name
        || user.role != current.inferred_role.to_string()
        || user.email_verification_required
    {
        return false;
    }
    // Both are owner-issued effective permission sets. A race or difference
    // in the owner projections must defer rather than widen the SSR view.
    let expected: std::collections::BTreeSet<_> = current
        .permissions
        .iter()
        .map(ToString::to_string)
        .collect();
    let observed: std::collections::BTreeSet<_> = user.permissions.iter().cloned().collect();
    expected == observed
}

async fn admit(State(state): State<Authority>, request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    let Some(Candidate(mut snapshot)) = parts.extensions.remove::<Candidate>() else {
        return unavailable();
    };
    if !matches!(
        validate_native_http_admission(&mut parts, &state.auth).await,
        Ok(true)
    ) {
        return unavailable();
    }
    // The canonical validator above checked the original admission's
    // bearer digest, tenant, RBAC scope and current signing authority.
    // Read that same admitted user; do not resolve a replacement identity.
    let Some(HttpUserAdmission::Authenticated { user: current, .. }) =
        parts.extensions.get::<HttpUserAdmission>()
    else {
        return unavailable();
    };
    let current = current.as_ref();
    let Some(tenant) = parts.extensions.get::<TenantContextExtension>() else {
        return unavailable();
    };
    let same_bearer = snapshot.session.as_ref().is_some_and(|session| {
        parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            == Some(format!("Bearer {}", session.token).as_str())
    });
    if !same_bearer || !matches_identity(&snapshot, current, &tenant.0) {
        return unavailable();
    }
    if !matches_projection(&snapshot, current) {
        // Normal projection drift (e.g. owner policy changes between the
        // cookie exchange and admission) cannot reuse protected data. The
        // existing non-secret document starts independent browser Auth.
        // Do not install the verified SSR projection on this path.
        let mut response = next.run(Request::from_parts(parts, body)).await;
        mark_private(&mut response);
        return response;
    }
    // Never let the server UI projection outlive the admitted credential's
    // earlier durable deadline, even if the refresh receipt was longer.
    let Some(session) = snapshot.session.as_mut() else {
        return unavailable();
    };
    session.expires_at = session
        .expires_at
        .min(current.access_token_expires_at.timestamp());
    let Some(read_authority) = capture_native_document_read_authority(current, &state.auth) else {
        return unavailable();
    };
    // Resolve the minimal projection from one uncached Modules owner
    // observation inside the original admitted request. Preserve this exact
    // projection for the document; do not attach a freshly computed marker to
    // a separately read navigation snapshot.
    let policy = match (
        state
            .host
            .shared_get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>(),
        parts.extensions.get::<rustok_web::CspNonce>(),
    ) {
        (Some(reader), Some(nonce)) => match reader
            .0
            .resolve_document_policy(tenant.0.id, nonce.as_str())
            .await
        {
            Ok(policy) => Some(policy),
            Err(_) => {
                tracing::debug!(
                    "Document policy observation refused; keep protected data deferred"
                );
                None
            }
        },
        _ => {
            tracing::debug!(
                "Document policy provider or nonce unavailable; keep protected data deferred"
            );
            None
        }
    };
    parts.extensions.insert(read_authority);
    parts
        .extensions
        .insert(rustok_admin::app::hydration::AdmittedDocument::new(
            snapshot, state.host, policy,
        ));
    let mut check = parts.clone();
    let response = next.run(Request::from_parts(parts, body)).await;
    // Leptos also emits hydration chunks after its initial HTML. Keep the
    // entire body in the original RBAC scope before the final revalidation.
    let (response_parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_DOCUMENT_BYTES).await else {
        return unavailable();
    };
    if !matches!(
        validate_native_http_admission(&mut check, &state.auth).await,
        Ok(true)
    ) {
        return unavailable();
    }
    let mut response = Response::from_parts(response_parts, Body::from(bytes));
    mark_private(&mut response);
    response
}

fn unavailable() -> Response {
    let mut response = (
        StatusCode::SERVICE_UNAVAILABLE,
        "Admin document authority is unavailable",
    )
        .into_response();
    mark_private(&mut response);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_projection_must_match_the_admitted_direct_actor_and_effective_grants() {
        use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
        use rustok_api::{AuthPrincipalKind, Permission, TenantContext};
        use rustok_auth_ui::model::{AuthSession, AuthUser};
        use rustok_core::{SecurityActorKind, UserRole};
        use uuid::Uuid;

        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let lineage = Uuid::new_v4();
        let mut user = crate::models::users::Model::default_service_user(actor_id, tenant_id);
        user.email = "synthetic@example.test".into();
        user.name = Some("Synthetic user".into());
        let current = CurrentUser {
            user,
            session_id: lineage,
            permissions: vec![Permission::MODULES_LIST],
            inferred_role: UserRole::Manager,
            actor_kind: SecurityActorKind::User,
            principal_kind: AuthPrincipalKind::DirectUser,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".into(),
            access_token_expires_at: chrono::Utc::now() + chrono::Duration::minutes(10),
            rbac_epoch: 0,
            static_authority_revision: None,
            oauth_credential: None,
            module_policy_authority: None,
        };
        let tenant = TenantContext {
            id: tenant_id,
            name: "Synthetic tenant".into(),
            slug: "tenant-a".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        // This is a comparison-only fixture, not a valid signature or an
        // admitted credential. The live document fixture exercises the real
        // owner exchange and canonical admission before calling this gate.
        let token = |tenant: Uuid, lineage: Uuid| {
            format!("header.{}.signature", URL_SAFE_NO_PAD.encode(
            serde_json::to_vec(&serde_json::json!({ "sub": actor_id, "tenant_id": tenant, "session_id": lineage })).unwrap()
        ))
        };
        let snapshot = ServerAuthSnapshot {
            session: Some(AuthSession {
                token: token(tenant_id, lineage),
                expires_at: current.access_token_expires_at.timestamp(),
                tenant: tenant.slug.clone(),
            }),
            user: Some(AuthUser {
                id: actor_id.to_string(),
                email: current.user.email.clone(),
                name: current.user.name.clone(),
                role: current.inferred_role.to_string(),
                email_verification_required: false,
                permissions: vec![Permission::MODULES_LIST.to_string()],
            }),
        };
        assert!(matches_identity(&snapshot, &current, &tenant));
        assert!(matches_projection(&snapshot, &current));
        let mut changed = snapshot.clone();
        changed.session.as_mut().unwrap().token = token(tenant_id, Uuid::new_v4());
        assert!(!matches_identity(&changed, &current, &tenant));
        changed.session.as_mut().unwrap().token = token(Uuid::new_v4(), lineage);
        assert!(!matches_identity(&changed, &current, &tenant));
        let mut changed = snapshot.clone();
        changed
            .user
            .as_mut()
            .unwrap()
            .permissions
            .push(Permission::MODULES_MANAGE.to_string());
        assert!(matches_identity(&changed, &current, &tenant));
        assert!(!matches_projection(&changed, &current));
        let mut changed = snapshot.clone();
        changed.user.as_mut().unwrap().id = Uuid::new_v4().to_string();
        assert!(!matches_identity(&changed, &current, &tenant));
        let mut changed = snapshot.clone();
        changed.user.as_mut().unwrap().email_verification_required = true;
        assert!(matches_identity(&changed, &current, &tenant));
        assert!(!matches_projection(&changed, &current));
        let mut foreign = tenant.clone();
        foreign.slug = "other".into();
        assert!(!matches_identity(&snapshot, &current, &foreign));
        let mut foreign = current.clone();
        foreign.principal_kind = AuthPrincipalKind::Service;
        assert!(!matches_identity(&snapshot, &foreign, &tenant));
    }

    #[test]
    fn only_protected_first_party_document_navigation_can_exchange() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        headers.insert("sec-fetch-mode", HeaderValue::from_static("navigate"));
        headers.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        assert!(eligible(&Method::GET, "/modules/example/records", &headers));
        assert!(eligible(&Method::GET, "/", &headers));
        assert!(!eligible(&Method::HEAD, "/", &headers));
        assert!(!eligible(&Method::POST, "/", &headers));
        for path in [
            "/login",
            "/register/",
            "/verify-email",
            "/reset",
            "/reset-password",
            "/accept-invite",
            "/install",
            "/pkg/missing.wasm",
            "/output.css",
            "/assets/missing",
        ] {
            assert!(!eligible(&Method::GET, path, &headers), "{path}");
        }
        let mut speculative = headers.clone();
        speculative.insert("sec-purpose", HeaderValue::from_static("prefetch"));
        assert!(!eligible(&Method::GET, "/", &speculative));
        let mut frame = headers.clone();
        frame.insert("sec-fetch-dest", HeaderValue::from_static("iframe"));
        assert!(!eligible(&Method::GET, "/", &frame));
        let mut foreign = headers.clone();
        foreign.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert!(!eligible(&Method::GET, "/", &foreign));
        headers.append("sec-fetch-site", HeaderValue::from_static("same-origin"));
        assert!(!eligible(&Method::GET, "/", &headers));
        headers.remove("sec-fetch-site");
        headers.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer explicit"),
        );
        assert!(!eligible(&Method::GET, "/", &headers));
    }
}
