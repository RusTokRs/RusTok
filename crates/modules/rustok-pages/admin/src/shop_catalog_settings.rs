use crate::i18n::t;
use leptos::prelude::*;
use rustok_page_builder_admin::AdminCanvasController;
use rustok_page_builder_ports::shop_catalog_slot::{
    SHOP_CATALOG_CATEGORY_ATTRIBUTE, SHOP_CATALOG_SLOT_ATTRIBUTE, ShopCatalogSlot,
    parse_shop_catalog_category,
};
use rustok_ui_leptos::{Button, ButtonVariant, Select, SelectOption, Size};

/// Presentation of one structural category from the admitted Product owner.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ShopCategoryOption {
    pub id: String,
    pub label: String,
}

pub type ShopCategoryDirectoryFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Vec<ShopCategoryOption>, String>> + Send>,
>;

/// Host-supplied read-only integration; Pages does not own the catalog directory.
#[derive(Clone, Copy)]
pub struct ShopCategoryDirectory(
    pub fn(Option<String>, Option<String>, String) -> ShopCategoryDirectoryFuture,
);

pub(crate) fn shop_new_products_settings(
    controller: &AdminCanvasController,
    can_edit: bool,
    locale: Option<&str>,
    categories: Option<Resource<Result<Vec<ShopCategoryOption>, String>>>,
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
                .get(SHOP_CATALOG_SLOT_ATTRIBUTE)?
                .as_str()?;
            let kind = ShopCatalogSlot::from_marker(marker)?;
            kind.product_count()?;
            let category = component
                .attributes
                .get(SHOP_CATALOG_CATEGORY_ATTRIBUTE)
                .map(|value| value.as_str().ok_or(()))
                .transpose()
                .and_then(|value| parse_shop_catalog_category(value).map_err(|_| ()));
            Some((item.id, kind, item.is_locked, category))
        })
        .collect::<Vec<_>>();
    if blocks.is_empty() {
        return ().into_any();
    }
    let title = t(
        locale,
        "pages-builder-shop-new-products-settings",
        "New arrivals settings",
    );
    let limit_label = t(
        locale,
        "pages-builder-shop-new-products-count",
        "Maximum number of products",
    );
    let help = t(
        locale,
        "pages-builder-shop-new-products-count-help",
        "Applies after publishing the Shop homepage. If there are several New arrivals blocks, the first eligible block is shown.",
    );
    let apply = t(
        locale,
        "pages-builder-shop-new-products-apply",
        "Apply count",
    );
    let options = ShopCatalogSlot::ARRIVALS
        .into_iter()
        .filter_map(|kind| {
            let count = kind.product_count()?;
            Some(SelectOption::new(kind.marker(), count.to_string()))
        })
        .collect::<Vec<_>>();
    let options = StoredValue::new(options);
    let category_copy = StoredValue::new(CategoryCopy {
        label: t(
            locale,
            "pages-builder-shop-new-products-category",
            "Category",
        ),
        choose: t(
            locale,
            "pages-builder-shop-new-products-category-choose",
            "Choose a category",
        ),
        all: t(
            locale,
            "pages-builder-shop-new-products-category-all",
            "All categories",
        ),
        unknown: t(
            locale,
            "pages-builder-shop-new-products-category-unknown",
            "The saved category is not available. Choose another or clear the filter.",
        ),
        loading: t(
            locale,
            "pages-builder-shop-new-products-category-loading",
            "Loading Product categories…",
        ),
        unavailable: t(
            locale,
            "pages-builder-shop-new-products-category-unavailable",
            "Product categories are unavailable or you do not have access.",
        ),
        empty: t(
            locale,
            "pages-builder-shop-new-products-category-empty",
            "No structural categories are available.",
        ),
        apply: t(
            locale,
            "pages-builder-shop-new-products-category-apply",
            "Apply category",
        ),
        reset: t(
            locale,
            "pages-builder-shop-new-products-category-reset",
            "Clear category filter",
        ),
    });
    view! {
        <section class="space-y-2 rounded border border-border p-2" data-pages-shop-new-products-settings="true">
            <h3 class="text-sm font-semibold">{title}</h3>
            <p class="text-xs text-muted-foreground">{help}</p>
            {blocks.into_iter().enumerate().map(|(index, (id, kind, locked, category))| {
                let label = format!("{} ({})", limit_label, index + 1);
                let apply_label = apply.clone();
                let disabled = !can_edit || locked;
                let category_fields = category_settings(id.clone(), disabled, category, categories, category_copy);
                view! {
                    <div class="grid gap-2 border-t border-border py-2">
                    <form class="grid gap-2" data-fly-intent-form="patch_component_property">
                        <input type="hidden" name="component_id" value=id />
                        <input type="hidden" name="kind" value="attribute" />
                        <input type="hidden" name="name" value=SHOP_CATALOG_SLOT_ATTRIBUTE />
                        <label class="grid gap-1 text-xs">
                            <span>{label}</span>
                            <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                                default_value=kind.marker() disabled=disabled required=true />
                        </label>
                        <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                            class="w-fit" disabled=disabled>{apply_label}</Button>
                    </form>
                    {category_fields}
                    </div>
                }
            }).collect_view()}
        </section>
    }.into_any()
}

struct CategoryCopy {
    label: String,
    choose: String,
    all: String,
    unknown: String,
    loading: String,
    unavailable: String,
    empty: String,
    apply: String,
    reset: String,
}

fn category_settings(
    component: String,
    disabled: bool,
    selected: Result<Option<uuid::Uuid>, ()>,
    categories: Option<Resource<Result<Vec<ShopCategoryOption>, String>>>,
    copy: StoredValue<CategoryCopy>,
) -> AnyView {
    let loading = copy.with_value(|text| text.loading.clone());
    let component = StoredValue::new(component);
    view! {
        <Suspense fallback=move || view! { <p class="text-xs" role="status">{loading.clone()}</p> }>
            {move || {
                let unavailable = || view! {
                    <p class="text-xs text-muted-foreground">{copy.with_value(|text| text.unavailable.clone())}</p>
                }.into_any();
                let Some(directory) = categories else { return unavailable(); };
                match directory.get() {
                    None => ().into_any(),
                    Some(Err(_)) => unavailable(),
                    Some(Ok(categories)) => category_form(component.get_value(), disabled, selected, categories, copy),
                }
            }}
        </Suspense>
    }.into_any()
}

fn category_form(
    component: String,
    disabled: bool,
    selected: Result<Option<uuid::Uuid>, ()>,
    categories: Vec<ShopCategoryOption>,
    copy: StoredValue<CategoryCopy>,
) -> AnyView {
    let mut seen = std::collections::HashSet::new();
    let options = categories
        .into_iter()
        .filter_map(|category| {
            let id = parse_shop_catalog_category(Some(&category.id))
                .ok()
                .flatten()?;
            if !seen.insert(id) {
                return None;
            }
            Some(SelectOption::new(category.id, category.label))
        })
        .collect::<Vec<_>>();
    let selected_option = selected.ok().flatten().and_then(|id| {
        let id = id.to_string();
        options
            .iter()
            .any(|option| option.value == id)
            .then_some(id)
    });
    let note = if selected == Ok(None) {
        Some(copy.with_value(|text| text.all.clone()))
    } else if selected_option.is_none() {
        Some(copy.with_value(|text| text.unknown.clone()))
    } else {
        None
    };
    let empty = options.is_empty();
    let options = StoredValue::new(options);
    view! {
        <div class="grid gap-2 text-xs" data-pages-shop-new-products-category="true">
            <p class="font-medium">{copy.with_value(|text| text.label.clone())}</p>
            {note.map(|note| view! { <p class="text-muted-foreground">{note}</p> })}
            {if empty {
                view! { <p class="text-muted-foreground">{copy.with_value(|text| text.empty.clone())}</p> }.into_any()
            } else {
                view! {
                    <form class="grid gap-2" data-fly-intent-form="patch_component_property">
                        <input type="hidden" name="component_id" value=component.clone() />
                        <input type="hidden" name="kind" value="attribute" />
                        <input type="hidden" name="name" value=SHOP_CATALOG_CATEGORY_ATTRIBUTE />
                        <Select name="value" size=Size::Sm options=Signal::derive(move || options.get_value())
                            aria_label=copy.with_value(|text| text.label.clone())
                            placeholder=copy.with_value(|text| text.choose.clone())
                            default_value=selected_option.unwrap_or_default() disabled=disabled required=true />
                        <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                            class="w-fit" disabled=disabled>{copy.with_value(|text| text.apply.clone())}</Button>
                    </form>
                }.into_any()
            }}
            {(selected != Ok(None)).then(|| view! {
                <form data-fly-intent-form="patch_component_property">
                    <input type="hidden" name="component_id" value=component />
                    <input type="hidden" name="kind" value="attribute" />
                    <input type="hidden" name="name" value=SHOP_CATALOG_CATEGORY_ATTRIBUTE />
                    <input type="checkbox" name="remove" hidden checked=true value="true" />
                    <Button variant=ButtonVariant::Outline size=Size::Sm r#type="submit"
                        class="w-fit" disabled=disabled>{copy.with_value(|text| text.reset.clone())}</Button>
                </form>
            })}
        </div>
    }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly_browser::BrowserIntentEnvelope;
    use rustok_page_builder_admin::dispatch_browser_intent;
    use serde_json::json;

    #[test]
    fn category_filter_patches_and_removes_only_its_attribute() {
        let block = ShopCatalogSlot::NewProductsExtended.component(Some("arrivals".into()));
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
        let category = "de7cb7a6-b1f6-4a6f-be46-367950a2dfbb";
        for remove in [false, true] {
            let intent = BrowserIntentEnvelope::patch_component_property(
                "pages-test",
                "arrivals",
                "attribute",
                SHOP_CATALOG_CATEGORY_ATTRIBUTE,
                category,
                remove,
            )
            .with_page_context(
                Some("home".to_string()),
                Some("revision-1".to_string()),
                Some(controller.editor().revision().project_hash.hex()),
            );
            dispatch_browser_intent(&mut controller, intent).unwrap();
            let document = controller.editor().document();
            let attributes = &document.component("arrivals").unwrap().attributes;
            assert_eq!(
                attributes
                    .get(SHOP_CATALOG_CATEGORY_ATTRIBUTE)
                    .and_then(serde_json::Value::as_str),
                (!remove).then_some(category)
            );
            assert_eq!(
                attributes
                    .get(SHOP_CATALOG_SLOT_ATTRIBUTE)
                    .and_then(serde_json::Value::as_str),
                Some(ShopCatalogSlot::NewProductsExtended.marker())
            );
        }
    }

    #[test]
    fn existing_property_intent_changes_only_the_target_arrivals_block() {
        let first = ShopCatalogSlot::NewProducts.component(Some("first".to_string()));
        let second = ShopCatalogSlot::NewProducts.component(Some("second".to_string()));
        let mut controller = AdminCanvasController::new(
            "home",
            "revision-1",
            json!({
                "pages": [{ "id": "home", "component": {
                    "id": "root", "type": "wrapper", "components": [first, second],
                }}],
            }),
        )
        .unwrap();
        let intent = BrowserIntentEnvelope::patch_component_property(
            "pages-test",
            "second",
            "attribute",
            SHOP_CATALOG_SLOT_ATTRIBUTE,
            ShopCatalogSlot::NewProductsExtended.marker(),
            false,
        )
        .with_page_context(
            Some("home".to_string()),
            Some("revision-1".to_string()),
            Some(controller.editor().revision().project_hash.hex()),
        );
        dispatch_browser_intent(&mut controller, intent).unwrap();
        let document = controller.editor().document();
        let marker = |id| {
            document
                .component(id)
                .unwrap()
                .attributes
                .get(SHOP_CATALOG_SLOT_ATTRIBUTE)
                .unwrap()
                .as_str()
                .unwrap()
        };
        assert_eq!(marker("first"), ShopCatalogSlot::NewProducts.marker());
        assert_eq!(
            marker("second"),
            ShopCatalogSlot::NewProductsExtended.marker()
        );
    }
}
