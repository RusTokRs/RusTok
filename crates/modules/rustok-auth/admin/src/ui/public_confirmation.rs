#[derive(Clone, Copy)]
pub(super) enum ConfirmationCompletion {
    Confirmed,
    Unconfirmed,
    UnusableToken,
}

#[cfg(target_arch = "wasm32")]
pub(super) fn clear_finished_confirmation_link(original_token: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Ok(href) = window.location().href() else {
        return;
    };
    let Ok(url) = web_sys::Url::new(&href) else {
        return;
    };
    let params = url.search_params();
    if original_token.is_empty() || params.get("token").as_deref() != Some(original_token) {
        return;
    }
    params.delete("token");
    params.delete("email");
    if let Ok(history) = window.history() {
        let state = history
            .state()
            .unwrap_or(leptos::wasm_bindgen::JsValue::NULL);
        if history
            .replace_state_with_url(&state, "", Some(&url.href()))
            .is_err()
        {
            tracing::debug!("Could not clear the completed authentication link");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn clear_finished_confirmation_link(_: &str) {}
