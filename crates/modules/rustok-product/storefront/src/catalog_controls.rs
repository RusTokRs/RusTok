use rustok_ui_core::{apply_ui_query_pairs, normalize_optional_ui_text};

use rustok_grid::facet::{parse_selection, serialize_selection};
use rustok_grid::facet_panel::{
    FacetPanelLabels, has_selection_for_key, is_selection_selected, selection_after_clear_key,
    selection_after_toggle, split_selection,
};

use crate::i18n::t;

const SORT_BY_PUBLISHED_AT: &str = "published_at";
const SORT_BY_CREATED_AT: &str = "created_at";
const SORT_DIRECTION_ASC: &str = "asc";
const SORT_DIRECTION_DESC: &str = "desc";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogListInput {
    pub search: Option<String>,
    pub category_id: Option<String>,
    pub tag_id: Option<uuid::Uuid>,
    pub brand_id: Option<uuid::Uuid>,
    pub min_price: Option<String>,
    pub max_price: Option<String>,
    pub probe_price_filter: bool,
    pub per_page: Option<u64>,
    pub sort_by: Option<String>,
    pub sort_direction: Option<String>,
    pub attribute_filters: Vec<String>,
    /// Optional display currency of the catalog-card price snapshot.
    pub currency_code: Option<String>,
}

impl CatalogListInput {
    pub(crate) fn newest_published() -> Self {
        Self {
            sort_by: Some(SORT_BY_PUBLISHED_AT.to_string()),
            sort_direction: Some(SORT_DIRECTION_DESC.to_string()),
            ..Self::default()
        }
    }

    /// Applies the optional catalog-card display currency read from the route.
    pub fn with_currency_code(mut self, currency_code: Option<String>) -> Self {
        self.currency_code = normalize_currency_code(currency_code);
        self
    }
}

/// Use the same publication order as the Shop preview fetch on the full catalog route.
pub(crate) fn newest_published_catalog_href(
    catalog_path: &str,
    category_id: Option<String>,
) -> String {
    let order = CatalogListInput::newest_published();
    apply_ui_query_pairs(
        catalog_path,
        &[
            ("sort_by", order.sort_by),
            ("sort_direction", order.sort_direction),
            ("category_id", category_id),
        ],
    )
}

pub(super) fn normalize_currency_code(currency_code: Option<String>) -> Option<String> {
    let currency_code = normalize_optional_ui_text(currency_code)?;
    let normalized = currency_code.to_ascii_uppercase();
    if normalized.len() == 3
        && normalized
            .chars()
            .all(|character| character.is_ascii_alphabetic())
    {
        Some(normalized)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogSearchLabels {
    pub search_label: String,
    pub search_placeholder: String,
    pub category_label: String,
    pub all_categories: String,
    pub attribute_filters_label: String,
    pub attribute_filters_placeholder: String,
    pub attribute_filters_help: String,
    pub submit: String,
}

pub fn build_catalog_list_input(
    search: Option<String>,
    category_id: Option<String>,
    sort_by: Option<String>,
    sort_direction: Option<String>,
    attribute_filters: Option<String>,
) -> CatalogListInput {
    CatalogListInput {
        search: normalize_optional_ui_text(search),
        category_id: normalize_category_id(category_id),
        tag_id: None,
        brand_id: None,
        min_price: None,
        max_price: None,
        probe_price_filter: false,
        per_page: None,
        sort_by: normalize_sort_by(sort_by),
        sort_direction: normalize_sort_direction(sort_direction),
        attribute_filters: normalize_attribute_filters(attribute_filters),
        currency_code: None,
    }
}

pub fn serialize_attribute_filters(filters: &[String]) -> String {
    serialize_selection(filters)
}

/// Splits the `code=value` transport entry of one attribute filter into its parts.
///
/// The entry grammar and panel mutations belong to `rustok_grid`; the storefront and admin grids
/// therefore share one selection language instead of owning private copies.
#[expect(dead_code, reason = "public storefront helper for attribute filters")]
pub fn parse_attribute_filter(entry: &str) -> Option<(String, String)> {
    split_selection(entry).map(|(code, value)| (code.to_string(), value.to_string()))
}

/// True when `code=value` is already part of the active attribute-filter list.
#[expect(dead_code, reason = "public storefront helper for attribute filters")]
pub fn is_attribute_filter_selected(filters: &[String], code: &str, value: &str) -> bool {
    is_selection_selected(filters, code, value)
}

/// Flips `code=value` in the attribute-filter list: unknown selections are appended, an already
/// selected entry is removed, and the original order of the remaining entries is preserved.
pub fn toggle_attribute_filter(filters: &[String], code: &str, value: &str) -> Vec<String> {
    selection_after_toggle(filters, code, value)
}

/// True when `code=<any value>` is part of the active attribute-filter list.
#[expect(dead_code, reason = "public storefront helper for attribute filters")]
pub fn has_attribute_filter_for_code(filters: &[String], code: &str) -> bool {
    has_selection_for_key(filters, code)
}

/// Clears every selection that belongs to `code`, keeping the other facet selections.
pub fn clear_attribute_filter_code(filters: &[String], code: &str) -> Vec<String> {
    selection_after_clear_key(filters, code)
}

/// Copy of the storefront facet filter panel; the Leptos adapter renders it verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogFacetLabels {
    pub title: String,
    /// Sub-label of one unbounded facet (text, numeric, date): the free-form input stays the UI.
    pub unbounded_hint: String,
    /// Shown under a facet whose bucket list was cut by the owner value limit.
    pub truncated_hint: String,
    pub clear_label: String,
    pub empty_message: String,
    /// Bucket count template, e.g. `({count})`.
    pub count_template: String,
    pub selected_marker: String,
    pub unselected_marker: String,
}

impl CatalogFacetLabels {
    /// The shared panel labels, so one panel implementation serves every surface.
    pub fn to_grid_labels(&self) -> FacetPanelLabels {
        FacetPanelLabels {
            title: self.title.clone(),
            unbounded_hint: self.unbounded_hint.clone(),
            truncated_hint: self.truncated_hint.clone(),
            clear_label: self.clear_label.clone(),
            empty_message: self.empty_message.clone(),
            count_template: self.count_template.clone(),
            selected_marker: self.selected_marker.clone(),
            unselected_marker: self.unselected_marker.clone(),
        }
    }
}

pub fn build_catalog_facet_labels(locale: Option<&str>) -> CatalogFacetLabels {
    CatalogFacetLabels {
        title: t(locale, "product.list.facetsLabel", "Filters"),
        unbounded_hint: t(
            locale,
            "product.list.facetsUnbounded",
            "Enter a value in the filter field above.",
        ),
        truncated_hint: t(
            locale,
            "product.list.facetsTruncated",
            "More values are available than shown.",
        ),
        clear_label: t(locale, "product.list.facetsClear", "Clear filters"),
        empty_message: t(
            locale,
            "product.list.facetsEmpty",
            "No filters are available for this catalog yet.",
        ),
        // The shared panel substitutes this textual token; the number is not a Fluent argument.
        count_template: "({count})".to_string(),
        selected_marker: t(locale, "product.list.facetsSelected", "[x]"),
        unselected_marker: t(locale, "product.list.facetsUnselected", "[ ]"),
    }
}

pub fn build_catalog_search_labels(locale: Option<&str>) -> CatalogSearchLabels {
    CatalogSearchLabels {
        search_label: t(locale, "product.list.searchLabel", "Search catalog"),
        search_placeholder: t(
            locale,
            "product.list.searchPlaceholder",
            "Search published products",
        ),
        category_label: t(locale, "product.list.categoryLabel", "Category"),
        all_categories: t(locale, "product.list.allCategories", "All categories"),
        attribute_filters_label: t(
            locale,
            "product.list.attributeFiltersLabel",
            "Attribute filters",
        ),
        attribute_filters_placeholder: t(
            locale,
            "product.list.attributeFiltersPlaceholder",
            "color=red;weight=12.5",
        ),
        attribute_filters_help: t(
            locale,
            "product.list.attributeFiltersHelp",
            "Use filterable attribute codes as code=value, separated by semicolons.",
        ),
        submit: t(locale, "product.list.searchSubmit", "Apply"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InvalidCatalogTag;

/// Public tag selectors use a nonnil hyphenated UUID, not a title,
/// arbitrary UUID encoding, or fallback to an unfiltered catalog.
pub(crate) fn parse_catalog_tag_id(
    raw: Option<&str>,
) -> Result<Option<uuid::Uuid>, InvalidCatalogTag> {
    raw.map(|value| {
        uuid::Uuid::parse_str(value)
            .ok()
            .filter(|id| !id.is_nil() && id.to_string().eq_ignore_ascii_case(value))
            .ok_or(InvalidCatalogTag)
    })
    .transpose()
}

pub(crate) fn parse_catalog_brand_id(
    raw: Option<&str>,
) -> Result<Option<uuid::Uuid>, InvalidCatalogTag> {
    parse_catalog_tag_id(raw)
}

fn normalize_category_id(value: Option<String>) -> Option<String> {
    normalize_optional_ui_text(value).filter(|value| uuid::Uuid::parse_str(value.as_str()).is_ok())
}

pub(crate) fn normalize_sort_by(value: Option<String>) -> Option<String> {
    normalize_optional_ui_text(value).and_then(|value| match value.as_str() {
        SORT_BY_PUBLISHED_AT | SORT_BY_CREATED_AT => Some(value),
        _ => None,
    })
}

pub(crate) fn normalize_sort_direction(value: Option<String>) -> Option<String> {
    normalize_optional_ui_text(value).and_then(|value| match value.as_str() {
        SORT_DIRECTION_ASC | SORT_DIRECTION_DESC => Some(value),
        _ => None,
    })
}

fn normalize_attribute_filters(value: Option<String>) -> Vec<String> {
    normalize_optional_ui_text(value)
        .map(|value| parse_selection(value.as_str()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_tag_query_rejects_nil_or_non_hyphenated_selectors() {
        assert_eq!(parse_catalog_tag_id(None), Ok(None));
        let id = "aaaaaaaa-1111-4444-abcd-111111111111";
        assert_eq!(
            parse_catalog_tag_id(Some(&id.to_ascii_uppercase())),
            Ok(Some(uuid::Uuid::parse_str(id).unwrap()))
        );
        for invalid in [
            "",
            "red shoes",
            "00000000-0000-0000-0000-000000000000",
            "aaaaaaaa11114444abcd111111111111",
            " aaaaaaaa-1111-4444-abcd-111111111111",
        ] {
            assert_eq!(parse_catalog_tag_id(Some(invalid)), Err(InvalidCatalogTag));
        }
    }

    #[test]
    fn shop_new_arrivals_link_uses_the_preview_order_on_explicit_and_short_paths() {
        let suffix = "?sort_by=published_at&sort_direction=desc";
        for path in ["/ru/modules/products", "/modules/products"] {
            assert_eq!(
                newest_published_catalog_href(path, None),
                format!("{path}{suffix}")
            );
            let category = "aaaaaaaa-1111-4444-abcd-111111111111";
            assert_eq!(
                newest_published_catalog_href(path, Some(category.into())),
                format!("{path}{suffix}&category_id={category}"),
            );
        }
        let order = CatalogListInput::newest_published();
        assert_eq!(normalize_sort_by(order.sort_by.clone()), order.sort_by);
        assert_eq!(
            normalize_sort_direction(order.sort_direction.clone()),
            order.sort_direction
        );
    }

    #[test]
    fn facet_count_template_is_code_owned() {
        assert_eq!(
            build_catalog_facet_labels(Some("ru")).count_template,
            "({count})"
        );
    }

    #[test]
    fn catalog_controls_trim_and_drop_invalid_values() {
        let category_id = uuid::Uuid::new_v4().to_string();
        let controls = build_catalog_list_input(
            Some("  camera  ".to_string()),
            Some(format!("  {category_id}  ")),
            Some("created_at".to_string()),
            Some("asc".to_string()),
            Some(" color = red ; weight=12.5 ".to_string()),
        );

        assert_eq!(controls.search, Some("camera".to_string()));
        assert_eq!(controls.category_id, Some(category_id));
        assert_eq!(controls.sort_by, Some("created_at".to_string()));
        assert_eq!(controls.sort_direction, Some("asc".to_string()));
        assert_eq!(
            controls.attribute_filters,
            vec!["color = red".to_string(), "weight=12.5".to_string()]
        );
        assert_eq!(
            serialize_attribute_filters(controls.attribute_filters.as_slice()),
            "color = red;weight=12.5"
        );

        let invalid = build_catalog_list_input(
            Some("   ".to_string()),
            Some("not-a-uuid".to_string()),
            Some("title".to_string()),
            Some("sideways".to_string()),
            None,
        );
        assert_eq!(invalid, CatalogListInput::default());
    }
}

pub(crate) fn valid_catalog_price_range(
    min: Option<&str>,
    max: Option<&str>,
    currency: Option<&str>,
) -> bool {
    fn amount(value: &str) -> Option<u64> {
        let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
        if whole.is_empty()
            || whole.len() > 10
            || !whole.bytes().all(|c| c.is_ascii_digit())
            || fraction.len() > 6
            || !fraction.bytes().all(|c| c.is_ascii_digit())
            || (value.contains('.') && fraction.is_empty())
        {
            return None;
        }
        let fractional = if fraction.is_empty() {
            0
        } else {
            fraction.parse::<u64>().ok()? * 10_u64.pow((6 - fraction.len()) as u32)
        };
        Some(whole.parse::<u64>().ok()? * 1_000_000 + fractional)
    }
    match (min.map(amount), max.map(amount)) {
        (None, None) => true,
        (Some(None), _) | (_, Some(None)) => false,
        (Some(Some(min)), Some(Some(max))) => currency.is_some() && min <= max,
        _ => currency.is_some(),
    }
}
