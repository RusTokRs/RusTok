use crate::i18n::t;
use leptos::prelude::*;
use rustok_page_builder::shop_catalog_slot::{SHOP_CATALOG_SLOT_ATTRIBUTE, ShopCatalogSlot};
use rustok_page_builder_admin::AdminCanvasController;
use rustok_ui_leptos::{Button, ButtonVariant, Select, SelectOption, Size};

pub(crate) fn shop_new_products_settings(
    controller: &AdminCanvasController,
    can_edit: bool,
    locale: Option<&str>,
) -> AnyView {
    let document = controller.editor().document();
    let blocks = controller.layer_items().into_iter().filter_map(|item| {
        let component = document.component(&item.id)?;
        if component.component_type() != "container"
            || component.tag_name.as_deref() != Some("div")
            || !component.components.is_empty()
            || component.extensions.get("content").and_then(serde_json::Value::as_str)
                .is_some_and(|content| !content.trim().is_empty())
        {
            return None;
        }
        let marker = component.attributes.get(SHOP_CATALOG_SLOT_ATTRIBUTE)?.as_str()?;
        let kind = ShopCatalogSlot::from_marker(marker)?;
        kind.product_count()?;
        Some((item.id, kind, item.is_locked))
    }).collect::<Vec<_>>();
    if blocks.is_empty() {
        return ().into_any();
    }
    let title = t(locale, "pages-builder-shop-new-products-settings", "New arrivals settings");
    let limit_label = t(locale, "pages-builder-shop-new-products-count", "Maximum number of products");
    let help = t(locale, "pages-builder-shop-new-products-count-help",
        "Applies after publishing the Shop homepage. If there are several New arrivals blocks, the first eligible block is shown.");
    let apply = t(locale, "pages-builder-shop-new-products-apply", "Apply count");
    let options = ShopCatalogSlot::ARRIVALS.into_iter().filter_map(|kind| {
        let count = kind.product_count()?;
        Some(SelectOption::new(kind.marker(), count.to_string()))
    }).collect::<Vec<_>>();
    let options = StoredValue::new(options);
    view! {
        <section class="space-y-2 rounded border border-border p-2" data-pages-shop-new-products-settings="true">
            <h3 class="text-sm font-semibold">{title}</h3>
            <p class="text-xs text-muted-foreground">{help}</p>
            {blocks.into_iter().enumerate().map(|(index, (id, kind, locked))| {
                let label = format!("{} ({})", limit_label, index + 1);
                view! {
                    <form class="grid gap-2" data-fly-intent-form="patch_component_property">
                        <input type="hidden" name="component_id" value=id />
                        <input type="hidden" name="kind" value="attribute" />
                        <input type="hidden" name="name" value=SHOP_CATALOG_SLOT_ATTRIBUTE />
                        <label class="grid gap-1 text-xs">
                            <span>{label}</span>
                            <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                                default_value=kind.marker() disabled=(!can_edit || locked) required=true />
                        </label>
                        <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                            class="w-fit" disabled=(!can_edit || locked)>{apply.clone()}</Button>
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
    fn existing_property_intent_changes_only_the_target_arrivals_block() {
        let first = ShopCatalogSlot::NewProducts.component(Some("first".to_string()));
        let second = ShopCatalogSlot::NewProducts.component(Some("second".to_string()));
        let mut controller = AdminCanvasController::new("home", "revision-1", json!({
            "pages": [{ "id": "home", "component": {
                "id": "root", "type": "wrapper", "components": [first, second],
            }}],
        })).unwrap();
        let intent = BrowserIntentEnvelope::patch_component_property(
            "pages-test",
            "second",
            "attribute",
            SHOP_CATALOG_SLOT_ATTRIBUTE,
            ShopCatalogSlot::NewProductsExtended.marker(),
            false,
        ).with_page_context(
            Some("home".to_string()),
            Some("revision-1".to_string()),
            Some(controller.editor().revision().project_hash.hex()),
        );
        dispatch_browser_intent(&mut controller, intent).unwrap();
        let document = controller.editor().document();
        let marker = |id| document.component(id).unwrap().attributes
            .get(SHOP_CATALOG_SLOT_ATTRIBUTE).unwrap().as_str().unwrap();
        assert_eq!(marker("first"), ShopCatalogSlot::NewProducts.marker());
        assert_eq!(marker("second"), ShopCatalogSlot::NewProductsExtended.marker());
    }
}
