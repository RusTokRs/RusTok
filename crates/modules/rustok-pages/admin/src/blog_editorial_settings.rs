//! Draft-only inspector for the bounded public Blog list size.
use crate::i18n::t;
use leptos::prelude::*;
use rustok_page_builder::blog_editorial_slot::{
    BLOG_EDITORIAL_ATTRIBUTE, BLOG_LATEST_LIMIT_ATTRIBUTE, BlogEditorialSlot, BlogLatestLimit,
};
use rustok_page_builder_admin::AdminCanvasController;
use rustok_ui_leptos::{Button, ButtonVariant, Select, SelectOption, Size};

pub(crate) fn blog_latest_settings(
    controller: &AdminCanvasController,
    can_edit: bool,
    locale: Option<&str>,
) -> AnyView {
    let document = controller.editor().document();
    let blocks = controller
        .layer_items()
        .into_iter()
        .filter_map(|item| {
            let component = document.component(&item.id)?;
            if component.component_type() != "container"
                || component.tag_name.as_deref() != Some("div")
                || !component.components.is_empty()
                || component
                    .extensions
                    .get("content")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|content| !content.trim().is_empty())
            {
                return None;
            }
            let marker = component
                .attributes
                .get(BLOG_EDITORIAL_ATTRIBUTE)?
                .as_str()?;
            if BlogEditorialSlot::from_marker(marker) != Some(BlogEditorialSlot::Latest) {
                return None;
            }
            let raw_limit = component
                .attributes
                .get(BLOG_LATEST_LIMIT_ATTRIBUTE)
                .and_then(serde_json::Value::as_str);
            Some((
                item.id,
                BlogLatestLimit::from_attribute(raw_limit),
                item.is_locked,
            ))
        })
        .collect::<Vec<_>>();
    if blocks.is_empty() {
        return ().into_any();
    }
    let title = t(
        locale,
        "pages-builder-blog-latest-settings",
        "Latest articles settings",
    );
    let count = t(
        locale,
        "pages-builder-blog-latest-count",
        "Maximum number of articles",
    );
    let automatic = t(locale, "pages-builder-blog-latest-auto", "Automatic");
    let apply = t(locale, "pages-builder-blog-latest-apply", "Apply count");
    let help = t(
        locale,
        "pages-builder-blog-latest-count-help",
        "Applies after publishing the Blog homepage. Automatic shows up to six articles, or five when a featured story is displayed.",
    );
    let options = StoredValue::new(
        BlogLatestLimit::ALL
            .into_iter()
            .map(|limit| {
                let label = limit
                    .count()
                    .map_or_else(|| automatic.clone(), |count| count.to_string());
                SelectOption::new(limit.marker(), label)
            })
            .collect::<Vec<_>>(),
    );
    view! {
        <section class="space-y-2 rounded border border-border p-2" data-pages-blog-latest-settings="true">
            <h3 class="text-sm font-semibold">{title}</h3>
            <p class="text-xs text-muted-foreground">{help}</p>
            {blocks.into_iter().enumerate().map(|(index, (id, limit, locked))| {
                let label = format!("{} ({})", count, index + 1);
                let apply_label = apply.clone();
                let disabled = !can_edit || locked;
                view! {
                    <form class="grid gap-2 border-t border-border py-2" data-fly-intent-form="patch_component_property">
                        <input type="hidden" name="component_id" value=id />
                        <input type="hidden" name="kind" value="attribute" />
                        <input type="hidden" name="name" value=BLOG_LATEST_LIMIT_ATTRIBUTE />
                        <label class="grid gap-1 text-xs">
                            <span>{label}</span>
                            <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                                default_value=limit.marker() disabled=disabled required=true />
                        </label>
                        <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                            class="w-fit" disabled=disabled>{apply_label}</Button>
                    </form>
                }
            }).collect_view()}
        </section>
    }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly_browser::BrowserIntentEnvelope;
    use rustok_page_builder_admin::dispatch_browser_intent;
    use serde_json::json;

    #[test]
    fn saves_a_bounded_count_without_changing_the_slot_marker() {
        let block = BlogEditorialSlot::Latest.section(Some("recent"), "Latest");
        let mut controller = AdminCanvasController::new(
            "home",
            "revision-1",
            json!({
                "pages": [{ "id": "home", "component": {
                    "id": "root", "type": "wrapper", "components": [block],
                }}],
            }),
        )
        .unwrap();
        for limit in [BlogLatestLimit::Three, BlogLatestLimit::Auto] {
            let intent = BrowserIntentEnvelope::patch_component_property(
                "pages-test",
                "recent-data",
                "attribute",
                BLOG_LATEST_LIMIT_ATTRIBUTE,
                limit.marker(),
                false,
            )
            .with_page_context(
                Some("home".to_string()),
                Some("revision-1".to_string()),
                Some(controller.editor().revision().project_hash.hex()),
            );
            dispatch_browser_intent(&mut controller, intent).unwrap();
            let component = controller
                .editor()
                .document()
                .component("recent-data")
                .unwrap();
            assert_eq!(
                component.attributes[BLOG_EDITORIAL_ATTRIBUTE].as_str(),
                Some("latest-v1")
            );
            assert_eq!(
                component.attributes[BLOG_LATEST_LIMIT_ATTRIBUTE].as_str(),
                Some(limit.marker())
            );
        }
    }
}
