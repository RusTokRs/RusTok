use leptos::wasm_bindgen::{JsCast, JsValue};
use serde::Deserialize;
use wasm_bindgen_futures::JsFuture;

const COVER_UPLOAD_PATH: &str = "/api/media?module=forum";
const COVER_MAX_BYTES: f64 = 2.0 * 1024.0 * 1024.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CoverUploadError {
    Invalid,
    Unconfirmed,
}

#[derive(Deserialize)]
struct UploadReceipt {
    id: uuid::Uuid,
    uploaded_by: uuid::Uuid,
    owner_module: String,
    mime_type: String,
}

/// Upload through the existing Media owner; never include binary in Forum RPCs.
/// Only the author's subsequent admitted editor read may select this asset.
pub(crate) async fn upload_cover_image(
    file: web_sys::File,
    token: &str,
    tenant: &str,
) -> Result<String, CoverUploadError> {
    use CoverUploadError::{Invalid, Unconfirmed};

    if file.size() <= 0.0
        || file.size() > COVER_MAX_BYTES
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

    let request = web_sys::Request::new_with_str_and_init(COVER_UPLOAD_PATH, &init)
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
    let receipt: UploadReceipt = serde_json::from_str(&body).map_err(|_| Unconfirmed)?;
    if receipt.id.is_nil()
        || receipt.uploaded_by.is_nil()
        || receipt.owner_module != "forum"
        || !matches!(
            receipt.mime_type.as_str(),
            "image/png" | "image/jpeg" | "image/webp"
        )
    {
        return Err(Unconfirmed);
    }
    Ok(receipt.id.to_string())
}

fn timeout_signal() -> Option<web_sys::AbortSignal> {
    let constructor =
        js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("AbortSignal")).ok()?;
    let timeout = js_sys::Reflect::get(&constructor, &JsValue::from_str("timeout"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    timeout
        .call1(&constructor, &JsValue::from_f64(30_000.0))
        .ok()?
        .dyn_into()
        .ok()
}
