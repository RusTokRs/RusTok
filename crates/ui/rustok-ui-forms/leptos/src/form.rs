//! `<Form>` — top-level form wrapper providing [`FormContext`] to descendants.

use leptos::prelude::*;
use rustok_ui_forms::{DirtyTracker, FormState};

use crate::context::FormContext;

/// Top-level form component.
///
/// Interactive form: renders a `<form>` element, prevents default submission, provides
/// [`FormContext`] to all descendant components, and guards against
/// double-submit while the form is in the submitting state.
///
/// # Usage
///
/// ```rust,ignore
/// let form_state = RwSignal::new(FormState::idle());
///
/// view! {
///     <Form state=form_state on_submit=move |_| { /* handle */ }>
///         <FormField name="title">
///             // ...
///         </FormField>
///     </Form>
/// }
/// ```
#[component]
pub fn Form(
    /// Reactive form state. `<Form>` reads this to prevent double-submit
    /// and provides it as context. The caller owns write access.
    state: RwSignal<FormState>,
    /// Optional dirty field tracker. If provided, inputs automatically mark
    /// modified fields and `<ResetButton>` resets the tracker.
    #[prop(optional_no_strip)]
    dirty_tracker: Option<RwSignal<DirtyTracker>>,
    /// Called when the form is submitted.
    #[prop(into)]
    on_submit: Callback<()>,
    /// Whether `<Form>` automatically sets `state` to `submitting` before firing `on_submit`.
    /// Defaults to `true`.
    #[prop(default = true)]
    auto_submitting: bool,
    /// Optional callback fired on form reset.
    #[prop(optional, into)]
    on_reset: Option<Callback<()>>,
    /// HTML fallback method. For native document submission use [`DocumentForm`].
    #[prop(optional, into)]
    method: Option<String>,
    /// HTML fallback action. Interactive submission still calls `on_submit`.
    #[prop(optional, into)]
    action: Option<String>,
    /// HTML form encoding type (e.g. "multipart/form-data").
    #[prop(optional, into)]
    enctype: Option<String>,
    /// Extra CSS classes on the `<form>` element.
    #[prop(optional, into)]
    class: String,
    /// HTML id attribute on the `<form>` element.
    #[prop(optional, into)]
    id: Option<String>,
    /// ARIA label for accessibility.
    #[prop(optional, into)]
    aria_label: Option<String>,
    /// ARIA describedby for accessibility.
    #[prop(optional, into)]
    aria_describedby: Option<String>,
    children: Children,
) -> impl IntoView {
    let mut form_ctx = FormContext::from_rw(state);
    if let Some(tracker) = dirty_tracker {
        form_ctx = form_ctx.with_dirty_tracker(tracker);
    }
    provide_context(form_ctx);

    let handle_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if state.get_untracked().is_submitting {
            return;
        }
        if auto_submitting {
            state.update(|s| s.set_submitting());
        }
        on_submit.run(());
    };

    let handle_reset = move |ev: leptos::ev::Event| {
        ev.prevent_default();
        // Reset must not release the submit guard while an owner write is pending.
        if state.get_untracked().is_submitting {
            return;
        }
        state.update(|s| s.reset());
        if let Some(tracker) = dirty_tracker {
            tracker.update(|t| t.reset());
        }
        if let Some(cb) = on_reset {
            cb.run(());
        }
    };

    view! {
        <form
            id=id
            method=method
            action=action
            enctype=enctype
            aria-label=aria_label
            aria-describedby=aria_describedby
            on:submit=handle_submit
            on:reset=handle_reset
            class=class
            novalidate=true
        >
            {children()}
        </form>
    }
}

/// Native browser form method. Explicit selection avoids an accidental GET
/// fallback when a caller intends to send a POST.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentFormMethod {
    /// Read-only navigation; fields are encoded in the URL.
    Get,
    /// Submit to an owner-provided HTTP endpoint.
    Post,
}

impl DocumentFormMethod {
    fn as_str(self) -> &'static str {
        match self {
            Self::Get => "get",
            Self::Post => "post",
        }
    }
}

/// Native HTML form for document navigation and owner HTTP endpoints.
/// Does not intercept submit/reset or disable browser constraint validation.
/// A POST owner must supply the required CSRF, authorization, idempotency and
/// response/recovery contract; rendering a form does not implement those.
#[component]
pub fn DocumentForm(
    /// Explicit browser form method.
    method: DocumentFormMethod,
    /// Owner-provided, mounted action URL.
    #[prop(into)]
    action: String,
    /// Optional read-only state (for example, validation errors on a new document).
    #[prop(optional, into)]
    state: Option<Signal<FormState>>,
    /// HTML encoding type, when required by the owner endpoint.
    #[prop(optional, into)]
    enctype: Option<String>,
    /// HTML id.
    #[prop(optional, into)]
    id: Option<String>,
    /// Accessible name.
    #[prop(optional, into)]
    aria_label: Option<String>,
    /// CSS classes.
    #[prop(optional, into)]
    class: String,
    children: Children,
) -> impl IntoView {
    provide_context(FormContext::new(
        state.unwrap_or_else(|| Signal::derive(FormState::idle)),
    ));
    view! {
        <form id=id method=method.as_str() action=action enctype=enctype
            aria-label=aria_label class=class>
            {children()}
        </form>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_form_preserves_native_validation_and_controls() {
        use crate::{FormField, FormInput, FormLabel};
        let owner = Owner::new();
        let html = owner.with(|| {
            view! {
            <DocumentForm method=DocumentFormMethod::Get action="/admin/modules/search/playground">
                <FormField name="q">
                    <FormLabel required=true>"Query"</FormLabel>
                    <FormInput value=Signal::derive(|| "boots".to_string()) required=true />
                </FormField>
            </DocumentForm>
        }.to_html()
        });
        assert!(html.contains("method=\"get\""));
        assert!(html.contains("action=\"/admin/modules/search/playground\""));
        assert!(html.contains("name=\"q\""));
        assert!(html.contains("value=\"boots\""));
        assert!(html.contains("for=\"q\""));
        assert!(html.contains("required"));
        assert!(!html.contains("novalidate"));
    }

    #[test]
    fn document_post_renders_explicit_method_and_encoding() {
        let owner = Owner::new();
        let html = owner.with(|| view! {
            <DocumentForm method=DocumentFormMethod::Post action="/owner/submit" enctype="multipart/form-data">
                <button type="submit">"Submit"</button>
            </DocumentForm>
        }.to_html());
        assert!(html.contains("method=\"post\""));
        assert!(html.contains("enctype=\"multipart/form-data\""));
        assert!(!html.contains("novalidate"));
    }

    #[test]
    fn test_form_renders_novalidate_and_id() {
        let state = RwSignal::new(FormState::idle());
        let html = view! {
            <Form
                state=state
                on_submit=Callback::new(|_| ())
                id="test-form"
                class="space-y-4"
                method="post"
                action="/api/submit"
                aria_label="User Registration"
            >
                <input type="text" name="name" />
            </Form>
        }
        .to_html();

        assert!(html.contains("id=\"test-form\""));
        assert!(html.contains("novalidate"));
        assert!(html.contains("class=\"space-y-4\""));
        assert!(html.contains("name=\"name\""));
        assert!(html.contains("method=\"post\""));
        assert!(html.contains("action=\"/api/submit\""));
        assert!(html.contains("aria-label=\"User Registration\""));
    }
}
