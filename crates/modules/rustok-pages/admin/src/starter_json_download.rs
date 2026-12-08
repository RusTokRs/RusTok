//! Present the exact exported JSON as a local, browser-owned download.

use leptos::prelude::*;
use web_sys::{Blob, BlobPropertyBag, Url, js_sys::Array, wasm_bindgen::JsValue};

pub(crate) fn json_download_link(
    json: &str,
    filename: String,
    label: String,
    unavailable: String,
) -> AnyView {
    let parts = Array::of1(&JsValue::from_str(json));
    let options = BlobPropertyBag::new();
    options.set_type("application/json;charset=utf-8");
    let url = Blob::new_with_str_sequence_and_options(parts.as_ref(), &options)
        .and_then(|blob| Url::create_object_url_with_blob(&blob));

    match url {
        Ok(url) => {
            let lease = url.clone();
            on_cleanup(move || {
                if Url::revoke_object_url(&lease).is_err() {
                    tracing::warn!("Could not release the starter JSON download URL");
                }
            });
            view! { <a href=url download=filename class="text-sm underline">{label}</a> }.into_any()
        }
        Err(_) => view! { <p role="alert" class="text-sm">{unavailable}</p> }.into_any(),
    }
}
