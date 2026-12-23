use crate::model::Request;
use leptos::prelude::*;

/// Only package-owned operations cross the server function. Both owners authorize
/// through their published contract, including the active Automation binding.
#[server(prefix = "/api/fn", endpoint = "automation-admin/scenarios", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
pub async fn scenarios(
    actor: Option<String>,
    slug: String,
    operation: Request,
) -> Result<serde_json::Value, ServerFnError> {
    let token =
        if let Some(snapshot) = use_context::<rustok_auth_ui::ui::leptos::ServerAuthSnapshot>() {
            let session = snapshot
                .session
                .ok_or_else(|| ServerFnError::new("Sign in required"))?;
            let user = snapshot
                .user
                .ok_or_else(|| ServerFnError::new("Sign in required"))?;
            if session.tenant != slug || actor.as_ref() != Some(&user.id) {
                return Err(ServerFnError::new("Session changed"));
            }
            session.token
        } else {
            let auth = leptos_axum::extract::<rustok_api::AuthContext>()
                .await
                .map_err(ServerFnError::new)?;
            let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
                .await
                .map_err(ServerFnError::new)?;
            if auth.tenant_id != tenant.id
                || tenant.slug != slug
                || actor.as_ref() != Some(&auth.user_id.to_string())
            {
                return Err(ServerFnError::new("Session changed"));
            }
            let headers = leptos_axum::extract::<http::HeaderMap>()
                .await
                .map_err(ServerFnError::new)?;
            headers
                .get(http::header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.strip_prefix("Bearer "))
                .ok_or_else(|| ServerFnError::new("Sign in required"))?
                .to_owned()
        };
    super::graphql_adapter::request(token, slug, operation)
        .await
        .map_err(|_| ServerFnError::new("Automation request failed"))
}
