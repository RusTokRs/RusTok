use axum::{
    body::Body,
    extract::State,
    http::{Method, Request},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::controllers::auth::{INVITE_ACCEPT_PATH, accept_invite};
use crate::services::server_runtime_context::ServerAuthRuntime;

/// Keep invite acceptance independent of channel resolution and guest-cart
/// credentials, as in the existing host stack. Dispatch to the registered
/// controller so body admission, error mapping and mutation have one owner.
pub async fn consume_once(
    State(ctx): State<ServerAuthRuntime>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if request.method() != Method::POST || request.uri().path() != INVITE_ACCEPT_PATH {
        return next.run(request).await;
    }

    accept_invite(State(ctx), request).await.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{common::RustokSettings, services::server_runtime_context::ServerRuntimeContext};
    use axum::{Router, http::StatusCode, middleware, routing::post};
    use rustok_api::{TenantContext, TenantContextExtension, request::ResolvedRequestLocale};
    use tower::ServiceExt;

    #[tokio::test]
    async fn early_invite_acceptance_uses_the_same_trusted_context_as_the_route() {
        let auth = ServerAuthRuntime::without_auth(ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        ));
        let route = Router::new()
            .route(INVITE_ACCEPT_PATH, post(accept_invite))
            .with_state(auth.clone());
        let early = route
            .clone()
            .layer(middleware::from_fn_with_state(auth, consume_once));
        let tenant = TenantContextExtension(TenantContext {
            id: uuid::Uuid::new_v4(),
            name: "Shop".into(),
            slug: "shop".into(),
            domain: None,
            settings: serde_json::Value::Null,
            default_locale: "en".into(),
            is_active: true,
        });
        for router in [route, early] {
            for (has_tenant, has_locale, status) in [
                (false, false, StatusCode::NOT_FOUND),
                (true, false, StatusCode::INTERNAL_SERVER_ERROR),
                (true, true, StatusCode::UNSUPPORTED_MEDIA_TYPE),
            ] {
                let mut request = Request::post(INVITE_ACCEPT_PATH)
                    .body(Body::from("{}"))
                    .unwrap();
                if has_tenant {
                    request.extensions_mut().insert(tenant.clone());
                }
                if has_locale {
                    request.extensions_mut().insert(ResolvedRequestLocale {
                        requested_locale: Some("ru".into()),
                        effective_locale: "ru".into(),
                    });
                }
                assert_eq!(
                    router.clone().oneshot(request).await.unwrap().status(),
                    status
                );
            }
        }
    }
}
