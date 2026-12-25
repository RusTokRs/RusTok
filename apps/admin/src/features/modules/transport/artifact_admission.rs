//! Both Admin profiles consume the same tenant admission REST owner.
use crate::shared::api::ApiError;
#[cfg(not(all(target_arch = "wasm32", not(feature = "hydrate"))))]
use crate::shared::api::map_server_fn_error;
use leptos::prelude::*;
use rustok_api::module_marketplace::{
    ArtifactAdmissionConfirmation, ArtifactAdmissionPreviewRequest, ArtifactAdmissionPreviewView,
    ArtifactAdmissionReceiptView,
};

#[cfg(any(feature = "ssr", all(target_arch = "wasm32", not(feature = "hydrate"))))]
const ADMISSION_PATH: &str = "/api/modules/artifact-admission";
#[cfg(any(feature = "ssr", all(target_arch = "wasm32", not(feature = "hydrate"))))]
const PREVIEW_PATH: &str = "/api/modules/artifact-admission/preview";

fn credential(value: Option<String>) -> Result<String, ApiError> {
    value
        .filter(|value| !value.is_empty())
        .ok_or(ApiError::Unauthorized)
}

pub async fn preview_artifact_admission(
    selection: ArtifactAdmissionPreviewRequest,
    token: Option<String>,
    tenant: Option<String>,
) -> Result<ArtifactAdmissionPreviewView, ApiError> {
    let token = credential(token)?;
    let tenant = credential(tenant)?;
    #[cfg(all(target_arch = "wasm32", not(feature = "hydrate")))]
    {
        browser_post(PREVIEW_PATH, &selection, token, tenant).await
    }
    #[cfg(not(all(target_arch = "wasm32", not(feature = "hydrate"))))]
    {
        preview_artifact_admission_native(selection, token, tenant)
            .await
            .map_err(map_server_fn_error)
    }
}

pub async fn confirm_artifact_admission(
    confirmation: ArtifactAdmissionConfirmation,
    token: Option<String>,
    tenant: Option<String>,
) -> Result<ArtifactAdmissionReceiptView, ApiError> {
    let token = credential(token)?;
    let tenant = credential(tenant)?;
    #[cfg(all(target_arch = "wasm32", not(feature = "hydrate")))]
    {
        browser_post(ADMISSION_PATH, &confirmation, token, tenant).await
    }
    #[cfg(not(all(target_arch = "wasm32", not(feature = "hydrate"))))]
    {
        confirm_artifact_admission_native(confirmation, token, tenant)
            .await
            .map_err(map_server_fn_error)
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/artifact-admission-preview")]
pub async fn preview_artifact_admission_native(
    selection: ArtifactAdmissionPreviewRequest,
    token: String,
    tenant: String,
) -> Result<ArtifactAdmissionPreviewView, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        native_post(PREVIEW_PATH, &selection, token, tenant).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (selection, token, tenant);
        Err(ServerFnError::new(
            "Artifact admission requires the SSR adapter",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "admin/artifact-admission-confirm")]
pub async fn confirm_artifact_admission_native(
    confirmation: ArtifactAdmissionConfirmation,
    token: String,
    tenant: String,
) -> Result<ArtifactAdmissionReceiptView, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        native_post(ADMISSION_PATH, &confirmation, token, tenant).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (confirmation, token, tenant);
        Err(ServerFnError::new(
            "Artifact admission requires the SSR adapter",
        ))
    }
}

#[cfg(feature = "ssr")]
async fn native_post<B: serde::Serialize, T: serde::de::DeserializeOwned>(
    path: &str,
    body: &B,
    token: String,
    tenant: String,
) -> Result<T, ServerFnError> {
    static CLIENT: std::sync::LazyLock<Result<reqwest::Client, reqwest::Error>> =
        std::sync::LazyLock::new(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(120))
                .build()
        });
    if token.is_empty() || tenant.is_empty() {
        return Err(ServerFnError::new("Unauthorized"));
    }
    let response = CLIENT
        .as_ref()
        .map_err(|_| ServerFnError::new("Network error"))?
        .post(format!("{}{}", crate::shared::api::api_base_url(), path))
        .bearer_auth(token)
        .header("X-Tenant-Slug", tenant)
        .json(body)
        .send()
        .await
        .map_err(|_| ServerFnError::new("Network error"))?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(ServerFnError::new("Unauthorized"));
    }
    if !response.status().is_success() {
        return Err(ServerFnError::new(format!(
            "Http error: {}",
            response.status()
        )));
    }
    response
        .json()
        .await
        .map_err(|_| ServerFnError::new("Invalid artifact admission response"))
}

#[cfg(all(target_arch = "wasm32", not(feature = "hydrate")))]
async fn browser_post<B: serde::Serialize, T: serde::de::DeserializeOwned>(
    path: &str,
    body: &B,
    token: String,
    tenant: String,
) -> Result<T, ApiError> {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    let window = web_sys::window().ok_or(ApiError::Network)?;
    let headers = web_sys::Headers::new().map_err(|_| ApiError::Network)?;
    for (key, value) in [
        ("Content-Type", "application/json".to_owned()),
        ("Authorization", format!("Bearer {token}")),
        ("X-Tenant-Slug", tenant),
    ] {
        headers.set(key, &value).map_err(|_| ApiError::Network)?;
    }
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_headers(headers.as_ref());
    init.set_redirect(web_sys::RequestRedirect::Error);
    init.set_credentials(web_sys::RequestCredentials::Omit);
    init.set_cache(web_sys::RequestCache::NoStore);
    let body = serde_json::to_string(body).map_err(|_| ApiError::Network)?;
    init.set_body(&JsValue::from_str(&body));
    let request = web_sys::Request::new_with_str_and_init(
        &format!("{}{}", crate::shared::api::api_base_url(), path),
        &init,
    )
    .map_err(|_| ApiError::Network)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|_| ApiError::Network)?
        .dyn_into::<web_sys::Response>()
        .map_err(|_| ApiError::Network)?;
    if response.redirected() {
        return Err(ApiError::Network);
    }
    if response.status() == 401 {
        return Err(ApiError::Unauthorized);
    }
    if !response.ok() {
        return Err(ApiError::Http(response.status().to_string()));
    }
    let text = JsFuture::from(response.text().map_err(|_| ApiError::Network)?)
        .await
        .map_err(|_| ApiError::Network)?
        .as_string()
        .ok_or(ApiError::Network)?;
    serde_json::from_str(&text)
        .map_err(|_| ApiError::Http("Invalid artifact admission response".into()))
}
