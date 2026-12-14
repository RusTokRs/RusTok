use leptos::prelude::*;
use rustok_api::RichTextDocument;
use rustok_ui_leptos::{RichTextEditorFrame, localized_richtext_frame_copy};

use crate::i18n::t;

#[component]
pub fn ForumRichTextEditor(
    document: ReadSignal<RichTextDocument>,
    set_document: WriteSignal<RichTextDocument>,
    content_locale: ReadSignal<String>,
    epoch: ReadSignal<u64>,
    label: String,
    #[prop(default = Signal::derive(|| false))] disabled: Signal<bool>,
) -> impl IntoView {
    let route_context = use_context::<rustok_ui_core::UiRouteContext>().unwrap_or_default();
    let ui_locale = route_context.locale;
    let copy =
        localized_richtext_frame_copy(|key, fallback| t(ui_locale.as_deref(), key, fallback));

    view! {
        <For
            each=move || vec![epoch.get()]
            key=|value| *value
            children=move |_| view! {
                <RichTextEditorFrame
                    document=document
                    set_document=set_document
                    content_locale=Signal::from(content_locale)
                    label=label.clone()
                    profile="discussion".to_string()
                    copy=copy.clone()
                    disabled=disabled
                    owner_epoch=Signal::from(epoch)
                />
            }
        />
    }
}
