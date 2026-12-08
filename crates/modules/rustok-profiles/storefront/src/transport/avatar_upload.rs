use leptos::wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::model::ProfileAvatarChoice;

const PROFILE_IMAGE_UPLOAD_PATH: &str = "/api/media/profile-images";
const PROFILE_IMAGE_MAX_BYTES: f64 = 512.0 * 1024.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AvatarUploadError {
    Invalid,
    Unconfirmed,
}

/// Use Media's same-origin multipart endpoint rather than serializing binary
/// into a server-function or GraphQL request. Only the explicit bearer is sent.
pub(crate) async fn upload_avatar_image(
    file: web_sys::File,
    token: &str,
    tenant: &str,
) -> Result<ProfileAvatarChoice, AvatarUploadError> {
    use AvatarUploadError::{Invalid, Unconfirmed};

    if file.size() <= 0.0
        || file.size() > PROFILE_IMAGE_MAX_BYTES
        || !matches!(
            file.type_().as_str(),
            "image/png" | "image/jpeg" | "image/webp"
        )
    {
        return Err(Invalid);
    }
    let form = web_sys::FormData::new().map_err(|_| Unconfirmed)?;
    form.append_with_blob_and_filename("file", &file, &file.name())
        .map_err(|_| Unconfirmed)?;
    let headers = web_sys::Headers::new().map_err(|_| Unconfirmed)?;
    headers
        .set("Authorization", &format!("Bearer {token}"))
        .map_err(|_| Unconfirmed)?;
    headers
        .set("X-Tenant-Slug", tenant)
        .map_err(|_| Unconfirmed)?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_mode(web_sys::RequestMode::SameOrigin);
    init.set_credentials(web_sys::RequestCredentials::Omit);
    init.set_redirect(web_sys::RequestRedirect::Error);
    init.set_cache(web_sys::RequestCache::NoStore);
    init.set_headers(headers.as_ref());
    init.set_body(form.as_ref());
    let signal = timeout_signal().ok_or(Unconfirmed)?;
    init.set_signal(Some(&signal));

    let request = web_sys::Request::new_with_str_and_init(PROFILE_IMAGE_UPLOAD_PATH, &init)
        .map_err(|_| Unconfirmed)?;
    let window = web_sys::window().ok_or(Unconfirmed)?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|_| Unconfirmed)?
        .dyn_into()
        .map_err(|_| Unconfirmed)?;
    if response.redirected() || response.url() != request.url() || response.status() != 201 {
        return Err(Unconfirmed);
    }
    let body = JsFuture::from(response.text().map_err(|_| Unconfirmed)?)
        .await
        .map_err(|_| Unconfirmed)?
        .as_string()
        .ok_or(Unconfirmed)?;
    let choice: ProfileAvatarChoice = serde_json::from_str(&body).map_err(|_| Unconfirmed)?;
    if uuid::Uuid::parse_str(&choice.id).map_or(true, |id| id.is_nil())
        || choice.original_name.trim().is_empty()
    {
        return Err(Unconfirmed);
    }
    Ok(choice)
}

fn timeout_signal() -> Option<web_sys::AbortSignal> {
    let constructor =
        js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("AbortSignal")).ok()?;
    let timeout = js_sys::Reflect::get(&constructor, &JsValue::from_str("timeout"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    timeout
        .call1(&constructor, &JsValue::from_f64(15_000.0))
        .ok()?
        .dyn_into()
        .ok()
}
