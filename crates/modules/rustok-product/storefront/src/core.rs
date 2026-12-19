pub(crate) mod buyer;

use rustok_api::locale_tags_match;
use rustok_pricing_storefront::{
    StorefrontPricingQueryError, parse_optional_currency_code, parse_optional_uuid_string,
    parse_pricing_route_quantity, parse_resolution_quantity, pricing_context_matches_request,
};
use rustok_ui_core::normalize_ui_text;
use rustok_ui_core::{UiBreadcrumb, UiRouteContext, apply_ui_query_pairs, encode_ui_query_pairs};

use rustok_grid::facet_panel::{FacetPanel, count_label as grid_count_label};
use rustok_grid::{FacetDomain, FacetValue, GridFacet};

use crate::catalog_controls::{
    CatalogFacetLabels, CatalogListInput, clear_attribute_filter_code, serialize_attribute_filters,
    toggle_attribute_filter,
};
use crate::i18n::t;
use crate::model::{
    PricingResolutionContext, ProductCatalogCategoryOption, ProductCatalogFacet,
    ProductCatalogSearchOptions, ProductDetail, ProductPricingDetail, ProductTranslation,
};

const MAX_PRODUCT_CATALOG_FACET_CODES: usize = rustok_grid::MAX_GRID_FACETS;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RouteInput {
    pub product_id: Option<uuid::Uuid>,
    pub handle: Option<String>,
    pub locale: Option<String>,
    pub currency_code: Option<String>,
    pub region_id: Option<String>,
    pub price_list_id: Option<String>,
    pub channel_id: Option<String>,
    pub channel_slug: Option<String>,
    pub quantity: Option<i32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FetchRequest {
    pub product_id: Option<uuid::Uuid>,
    pub selected_handle: Option<String>,
    pub locale: Option<String>,
    pub currency_code: Option<String>,
    pub region_id: Option<String>,
    pub price_list_id: Option<String>,
    pub channel_id: Option<String>,
    pub channel_slug: Option<String>,
    pub quantity: Option<i32>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CatalogPreviewSelector {
    ProductId(uuid::Uuid),
    Handle(String),
}

pub(crate) fn resolve_catalog_preview_selector(
    request: &FetchRequest,
    first: Option<&crate::model::ProductListItem>,
) -> Result<Option<CatalogPreviewSelector>, StorefrontPricingQueryError> {
    if let Some(id) = request.product_id {
        return Ok(Some(CatalogPreviewSelector::ProductId(id)));
    }
    if let Some(handle) = request
        .selected_handle
        .as_deref()
        .and_then(normalize_ui_text)
    {
        return Ok(Some(CatalogPreviewSelector::Handle(handle)));
    }
    first
        .map(|product| {
            uuid::Uuid::parse_str(&product.id)
                .ok()
                .filter(|id| !id.is_nil())
                .map(CatalogPreviewSelector::ProductId)
                .ok_or(StorefrontPricingQueryError::InvalidUuid {
                    field_name: "product_id",
                })
        })
        .transpose()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellViewModel {
    pub badge: String,
    pub title: String,
    pub subtitle: String,
    pub load_error: String,
}

pub const DEFAULT_ROUTE_SEGMENT: &str = "products";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductTransportErrorDomEvidence {
    pub failed_path: String,
    pub fallback_attempted: String,
    pub native_error: String,
    pub graphql_error: String,
    pub message: String,
}

pub fn build_transport_error_dom_evidence(
    context: &str,
    failed_path: &str,
    fallback_attempted: bool,
    native_error: Option<&str>,
    graphql_error: Option<&str>,
    error_message: &str,
) -> ProductTransportErrorDomEvidence {
    ProductTransportErrorDomEvidence {
        failed_path: failed_path.to_string(),
        fallback_attempted: fallback_attempted.to_string(),
        native_error: native_error.unwrap_or_default().to_string(),
        graphql_error: graphql_error.unwrap_or_default().to_string(),
        message: format!("{context}: {error_message}"),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn build_route_input(
    product_id: Option<String>,
    handle: Option<String>,
    locale: Option<String>,
    currency_code: Option<String>,
    region_id: Option<String>,
    price_list_id: Option<String>,
    channel_id: Option<String>,
    channel_slug: Option<String>,
    quantity: Option<String>,
) -> Result<RouteInput, StorefrontPricingQueryError> {
    let quantity = parse_pricing_route_quantity(quantity.as_deref())?;
    let product_id = product_id
        .map(|id| {
            uuid::Uuid::parse_str(id.trim())
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or(StorefrontPricingQueryError::InvalidUuid {
                    field_name: "product_id",
                })
        })
        .transpose()?;
    let request = FetchRequest {
        product_id,
        selected_handle: handle.clone(),
        locale: locale.clone(),
        currency_code: currency_code.clone(),
        region_id: region_id.clone(),
        price_list_id: price_list_id.clone(),
        channel_id: channel_id.clone(),
        channel_slug: channel_slug.clone(),
        quantity,
    };
    validate_fetch_request(&request)?;
    Ok(RouteInput {
        product_id,
        handle,
        locale,
        currency_code,
        region_id,
        price_list_id,
        channel_id,
        channel_slug,
        quantity,
    })
}

pub fn build_fetch_request(input: &RouteInput) -> FetchRequest {
    FetchRequest {
        product_id: input.product_id,
        selected_handle: input.handle.clone(),
        locale: input.locale.clone(),
        currency_code: input.currency_code.clone(),
        region_id: input.region_id.clone(),
        price_list_id: input.price_list_id.clone(),
        channel_id: input.channel_id.clone(),
        channel_slug: input.channel_slug.clone(),
        quantity: input.quantity,
    }
}

pub fn resolve_route_segment(route_segment: Option<&str>) -> String {
    route_segment
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_ROUTE_SEGMENT)
        .to_string()
}

/// Syntactic admission runs before IO; currency derivation happens only after a real catalog read.
pub(crate) fn validate_fetch_request(
    request: &FetchRequest,
) -> Result<(), StorefrontPricingQueryError> {
    parse_optional_currency_code(request.currency_code.clone())?;
    parse_optional_uuid_string(request.region_id.clone(), "region_id")?;
    parse_optional_uuid_string(request.price_list_id.clone(), "price_list_id")?;
    parse_optional_uuid_string(request.channel_id.clone(), "channel_id")?;
    parse_resolution_quantity(request.quantity)?;
    if request
        .channel_slug
        .as_deref()
        .is_some_and(|slug| slug.trim().is_empty())
    {
        return Err(StorefrontPricingQueryError::InvalidChannelSlug);
    }
    Ok(())
}

pub fn build_shell_view_model(locale: Option<&str>) -> ShellViewModel {
    ShellViewModel {
        badge: t(locale, "product.badge", "product"),
        title: t(
            locale,
            "product.title",
            "Published catalog from the product module",
        ),
        subtitle: t(
            locale,
            "product.subtitle",
            "Published products with sparse SKU selection and authoritative price observations through the selected native or GraphQL transport.",
        ),
        load_error: t(
            locale,
            "product.error.load",
            "Failed to load storefront product data",
        ),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedProductEmptyViewModel {
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedProductViewModel {
    /// Owner-resolved product gallery for the detail panel.
    pub gallery: Vec<SelectedProductImageViewModel>,
    pub vendor: Option<String>,
    pub primary_brand_name: Option<String>,
    pub tags: Vec<SelectedProductTagViewModel>,
    pub title: String,
    pub description: Option<String>,
    /// Header of the specifications block ("Specifications").
    pub attributes_label: String,
    /// Storefront-safe specifications: already localized by the Product owner, so the view only
    /// prints them. Empty when the cataloguer filled nothing for the storefront.
    pub attributes: Vec<SelectedProductAttributeViewModel>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SelectedProductTagViewModel {
    pub name: String,
    pub tag_id: Option<uuid::Uuid>,
}

/// One specification row of the product detail panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedProductAttributeViewModel {
    pub code: String,
    pub label: String,
    /// One row per value: dictionaries contribute one entry per selected option, multiselect several.
    pub values: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedProductImageViewModel {
    pub url: String,
    pub enlarge_href: Option<String>,
    pub alt_text: String,
    pub is_primary: bool,
}

fn ordered_product_images(product: &ProductDetail) -> Vec<&crate::model::ProductImage> {
    let mut images = product
        .images
        .iter()
        .filter(|image| !image.url.trim().is_empty())
        .collect::<Vec<_>>();
    // Stable ties retain Product's upstream attachment order, not Media identity.
    images.sort_by_key(|image| image.position);
    images
}

pub(super) fn variant_gallery_index(
    product: &ProductDetail,
    variant: Option<&crate::model::ProductVariant>,
) -> usize {
    let Some(image_id) = variant.and_then(|variant| variant.image_id.as_deref()) else {
        return 0;
    };
    ordered_product_images(product)
        .iter()
        .position(|image| image.id.as_deref() == Some(image_id))
        .unwrap_or(0)
}

pub(super) fn gallery_radio_id(product_id: &str, index: usize) -> String {
    format!("product-gallery-{product_id}-{index}")
}

// An image source is not automatically safe to expose as a navigation target.
fn gallery_enlarge_href(source: &str) -> Option<String> {
    let source = source.trim();
    if source.chars().any(|ch| ch.is_control() || ch == '\\') {
        return None;
    }
    let root_relative = source.starts_with('/') && !source.starts_with("//");
    let web_url = ["https://", "http://"].into_iter().any(|scheme| {
        source.strip_prefix(scheme).is_some_and(|rest| {
            rest.split(['/', '?', '#'])
                .next()
                .is_some_and(|host| !host.is_empty())
        })
    });
    (root_relative || web_url).then(|| source.to_owned())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductCatalogRailLabels {
    pub title: String,
    pub total_template: String,
    pub empty_message: String,
    pub open_label: String,
    pub catalog_fallback_label: String,
    pub vendor_fallback_label: String,
    /// Catalog-card price prefix, e.g. `from {value}`.
    pub price_from_template: String,
    /// Shown when the product has no base price yet.
    pub price_missing_label: String,
    /// Alt-text fallback for catalog-card media.
    pub image_alt_fallback: String,
}

pub(super) fn catalog_results_title(locale: Option<&str>) -> String {
    t(locale, "product.list.title", "Published products")
}

pub fn build_product_catalog_rail_labels(locale: Option<&str>) -> ProductCatalogRailLabels {
    ProductCatalogRailLabels {
        title: catalog_results_title(locale),
        total_template: t(locale, "product.list.total", "{count} total"),
        empty_message: t(
            locale,
            "product.list.empty",
            "No published products are available yet.",
        ),
        open_label: t(locale, "product.list.open", "Open"),
        catalog_fallback_label: t(locale, "product.selected.catalog", "catalog"),
        vendor_fallback_label: t(locale, "product.list.vendorFallback", "Independent label"),
        price_from_template: t(locale, "product.list.priceFrom", "from {value}"),
        price_missing_label: t(locale, "product.list.noPrice", "Price on request"),
        image_alt_fallback: t(locale, "product.list.imageAlt", "Product image: "),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductCatalogRailItemViewModel {
    pub product_type: String,
    pub title: String,
    pub vendor: String,
    pub seller_boundary: String,
    pub published_at: String,
    pub href: String,
    /// Catalog-card media URL resolved by the Product owner; `None` when the
    /// product has no image yet.
    pub image_url: Option<String>,
    pub image_alt: String,
    /// Catalog-card price snapshot label; `None` when the product has no base
    /// price yet.
    pub price_label: Option<String>,
    pub compare_at_price_label: Option<String>,
    pub on_sale: bool,
    pub is_bundle: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProductCatalogRailViewModel {
    pub title: String,
    pub total_label: String,
    pub empty_message: String,
    pub open_label: String,
    /// Shown in the price slot when the product has no base price yet.
    pub price_missing_label: String,
    pub show_empty_state: bool,
    pub items: Vec<ProductCatalogRailItemViewModel>,
}

pub fn build_selected_product_empty_view_model(
    locale: Option<&str>,
) -> SelectedProductEmptyViewModel {
    SelectedProductEmptyViewModel {
        title: t(
            locale,
            "product.selected.emptyTitle",
            "No published product selected",
        ),
        body: t(
            locale,
            "product.selected.emptyBody",
            "Publish a product from the product admin package or open one with `?handle=`.",
        ),
    }
}

fn product_breadcrumb_route(route: &UiRouteContext) -> UiRouteContext {
    UiRouteContext {
        locale: route
            .locale
            .as_deref()
            .and_then(rustok_ui_i18n::normalize_locale_tag),
        hide_storefront_locale_prefix: route.hide_storefront_locale_prefix,
        route_segment: Some(resolve_route_segment(route.route_segment.as_deref())),
        ..Default::default()
    }
}

pub(super) fn product_category_breadcrumb(
    route: &UiRouteContext,
    primary_category_id: uuid::Uuid,
    category_options: &[ProductCatalogCategoryOption],
) -> Option<UiBreadcrumb> {
    if primary_category_id.is_nil() {
        return None;
    }
    let mut matches = category_options
        .iter()
        .filter(|option| uuid::Uuid::parse_str(&option.value).ok() == Some(primary_category_id));
    let category = matches.next()?;
    let label = category.label.trim();
    let id = primary_category_id.to_string();
    if matches.next().is_some() || label.is_empty() || label.eq_ignore_ascii_case(&id) {
        return None;
    }
    let route = product_breadcrumb_route(route);
    let catalog = route.module_route_base(route.route_segment.as_deref().unwrap_or("products"));
    Some(UiBreadcrumb {
        label: label.to_owned(),
        href: Some(apply_ui_query_pairs(&catalog, &[("category_id", Some(id))])),
        is_current: false,
    })
}

pub(crate) struct CatalogCategoryNavigation {
    pub title: String,
    pub breadcrumb_label: String,
    pub breadcrumbs: Vec<UiBreadcrumb>,
    pub child_label: String,
    pub children: Vec<UiBreadcrumb>,
    pub sibling_label: String,
    pub siblings: Vec<UiBreadcrumb>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ShopCategoryLink {
    pub label: String,
    pub href: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ShopCategoryCard {
    pub root: ShopCategoryLink,
    pub image_url: Option<String>,
    pub children: Vec<ShopCategoryLink>,
}

/// Product-owned roots and their direct children in owner directory order.
/// The normal catalog remains responsible for descendant expansion.
pub(crate) fn build_shop_category_cards(
    catalog_href: &str,
    categories: &[ProductCatalogCategoryOption],
) -> Vec<ShopCategoryCard> {
    use std::collections::{HashMap, HashSet};

    const ROOT_LIMIT: usize = 8;
    const CHILD_LIMIT: usize = 3;

    let parse_id = |value: &str| {
        uuid::Uuid::parse_str(value.trim())
            .ok()
            .filter(|id| !id.is_nil())
    };
    let mut seen = HashSet::new();
    let mut duplicate = HashSet::new();
    let mut rows = Vec::new();
    for category in categories {
        let Some(id) = parse_id(&category.value) else {
            continue;
        };
        if !seen.insert(id) {
            duplicate.insert(id);
            continue;
        }
        let parent = match category.parent_id.as_deref() {
            None => None,
            Some(raw) => {
                let Some(parent) = parse_id(raw).filter(|parent| *parent != id) else {
                    continue;
                };
                Some(parent)
            }
        };
        let short_name = category.name.trim();
        let label = if short_name.is_empty() {
            category.label.trim()
        } else {
            short_name
        };
        if !label.is_empty() {
            rows.push((id, parent, label, category.image_url.as_deref()));
        }
    }

    let link = |id: uuid::Uuid, label: &str| ShopCategoryLink {
        label: label.to_owned(),
        href: apply_ui_query_pairs(catalog_href, &[("category_id", Some(id.to_string()))]),
    };
    let mut roots = HashMap::new();
    let mut cards = Vec::new();
    for &(id, _, label, image_url) in rows
        .iter()
        .filter(|(id, parent, _, _)| parent.is_none() && !duplicate.contains(id))
        .take(ROOT_LIMIT)
    {
        roots.insert(id, cards.len());
        cards.push(ShopCategoryCard {
            root: link(id, label),
            image_url: image_url.map(str::to_owned),
            children: Vec::new(),
        });
    }
    for (id, parent, label, _) in rows {
        if duplicate.contains(&id) {
            continue;
        }
        let Some(index) = parent.and_then(|parent| roots.get(&parent).copied()) else {
            continue;
        };
        let children = &mut cards[index].children;
        if children.len() < CHILD_LIMIT {
            children.push(link(id, label));
        }
    }
    cards
}

fn catalog_category_option_id(value: &str) -> Option<uuid::Uuid> {
    uuid::Uuid::parse_str(value).ok().filter(|id| !id.is_nil())
}

fn catalog_category_option_name(option: &ProductCatalogCategoryOption) -> &str {
    let name = option.name.trim();
    if name.is_empty() {
        option.label.trim()
    } else {
        name
    }
}

fn catalog_category_href(
    catalog_base: &str,
    id: Option<uuid::Uuid>,
    currency: Option<&str>,
) -> String {
    apply_ui_query_pairs(
        catalog_base,
        &[
            ("category_id", id.map(|id| id.to_string())),
            ("currency", currency.map(str::to_owned)),
        ],
    )
}

type IndexedCatalogCategories<'a> =
    std::collections::HashMap<uuid::Uuid, Option<&'a ProductCatalogCategoryOption>>;

fn indexed_catalog_categories(
    options: &[ProductCatalogCategoryOption],
) -> IndexedCatalogCategories<'_> {
    let mut indexed = std::collections::HashMap::new();
    for option in options {
        if let Some(id) = catalog_category_option_id(&option.value) {
            indexed
                .entry(id)
                .and_modify(|existing| *existing = None)
                .or_insert(Some(option));
        }
    }
    indexed
}

/// Verify the full chain or return no path at all. Walking owner IDs
/// (not display paths) preserves order and rejects orphaned or cyclic data.
fn verified_category_ancestors<'a>(
    id: uuid::Uuid,
    category: &'a ProductCatalogCategoryOption,
    indexed: &IndexedCatalogCategories<'a>,
) -> Option<Vec<(uuid::Uuid, &'a str)>> {
    let mut ancestors = Vec::new();
    let mut current = category;
    let mut visited = std::collections::HashSet::from([id]);
    while let Some(parent_id) = current.parent_id.as_deref() {
        let parent_id = catalog_category_option_id(parent_id)?;
        if !visited.insert(parent_id) {
            return None;
        }
        current = indexed.get(&parent_id).copied().flatten()?;
        let label = catalog_category_option_name(current);
        if label.is_empty() {
            return None;
        }
        ancestors.push((parent_id, label));
    }
    ancestors.reverse();
    Some(ancestors)
}

/// Resolve a dedicated arrivals slot only against the admitted structural
/// directory, then link to the normal category catalog without arrival sorting.
pub(crate) fn shop_arrivals_category_link(
    catalog_href: &str,
    category_id: &str,
    categories: &[ProductCatalogCategoryOption],
) -> Option<ShopCategoryLink> {
    let id = catalog_category_option_id(category_id)?;
    let indexed = indexed_catalog_categories(categories);
    let category = indexed.get(&id).copied().flatten()?;
    let label = catalog_category_option_name(category);
    if label.is_empty() {
        return None;
    }
    verified_category_ancestors(id, category, &indexed)?;
    Some(ShopCategoryLink {
        label: label.to_owned(),
        href: catalog_category_href(catalog_href, Some(id), None),
    })
}

pub(crate) fn build_catalog_category_navigation(
    catalog_base: &str,
    category_id: &str,
    currency: Option<&str>,
    locale: Option<&str>,
    options: &[ProductCatalogCategoryOption],
) -> Option<CatalogCategoryNavigation> {
    let parse_id = catalog_category_option_id;
    let category_id = parse_id(category_id)?;
    let indexed = indexed_catalog_categories(options);
    let verified = |id| indexed.get(&id).copied().flatten();
    let category = verified(category_id)?;
    let title = catalog_category_option_name(category).to_owned();
    if title.is_empty() {
        return None;
    }
    let href = |id| catalog_category_href(catalog_base, id, currency);
    let link = |id, option: &ProductCatalogCategoryOption| {
        let name = catalog_category_option_name(option);
        (!name.is_empty()).then(|| UiBreadcrumb {
            label: name.to_owned(),
            href: Some(href(Some(id))),
            is_current: false,
        })
    };
    let mut breadcrumbs = vec![UiBreadcrumb {
        label: t(locale, "product-list-allCategories", "All categories"),
        href: Some(href(None)),
        is_current: false,
    }];
    let ancestors = verified_category_ancestors(category_id, category, &indexed);
    let safe_hierarchy = ancestors.is_some();
    let immediate_parent = ancestors
        .as_ref()
        .and_then(|chain| chain.last())
        .map(|(id, _)| *id);
    if let Some(ancestors) = ancestors {
        breadcrumbs.extend(ancestors.into_iter().map(|(id, label)| UiBreadcrumb {
            label: label.to_owned(),
            href: Some(href(Some(id))),
            is_current: false,
        }));
    }
    breadcrumbs.push(UiBreadcrumb {
        label: title.clone(),
        href: None,
        is_current: true,
    });
    let links_under = |parent_id| {
        options.iter().filter_map(move |option| {
            let id = parse_id(&option.value)?;
            (id != category_id
                && option.parent_id.as_deref().and_then(parse_id) == Some(parent_id))
            .then_some(())?;
            link(id, verified(id)?)
        })
    };
    let children = if safe_hierarchy {
        links_under(category_id).collect()
    } else {
        Vec::new()
    };
    let siblings = immediate_parent
        .filter(|_| {
            // A child declaration makes leaf status unsafe even if that child
            // has an invalid identity, blank label, or duplicate directory row.
            !options
                .iter()
                .any(|option| option.parent_id.as_deref().and_then(parse_id) == Some(category_id))
        })
        .map_or_else(Vec::new, |parent_id| {
            links_under(parent_id).take(8).collect()
        });

    Some(CatalogCategoryNavigation {
        title,
        breadcrumb_label: t(locale, "product.selected.breadcrumbLabel", "Breadcrumb"),
        breadcrumbs,
        child_label: t(locale, "product-list-subcategories", "Subcategories"),
        children,
        sibling_label: t(
            locale,
            "product-list-sibling-categories",
            "Other categories in this section",
        ),
        siblings,
    })
}

pub(super) fn build_product_breadcrumbs(
    route: &UiRouteContext,
    category: Option<UiBreadcrumb>,
    title: String,
) -> Vec<UiBreadcrumb> {
    let route = product_breadcrumb_route(route);
    let locale = route.locale.as_deref();
    let mut crumbs = vec![
        UiBreadcrumb {
            label: t(locale, "product.selected.breadcrumbHome", "Home"),
            href: Some(route.storefront_home_path()),
            is_current: false,
        },
        UiBreadcrumb {
            label: t(locale, "product.selected.breadcrumbCatalog", "Catalog"),
            href: Some(
                route.module_route_base(route.route_segment.as_deref().unwrap_or("products")),
            ),
            is_current: false,
        },
    ];
    crumbs.extend(category);
    crumbs.push(UiBreadcrumb {
        label: title,
        href: None,
        is_current: true,
    });
    crumbs
}

pub fn build_selected_product_view_model(
    product: &ProductDetail,
    locale: Option<&str>,
) -> SelectedProductViewModel {
    let translation = product_translation_for_locale(product.translations.as_slice(), locale);
    let title = translation
        .map(|item| item.title.clone())
        .unwrap_or_else(|| t(locale, "product.selected.untitled", "Untitled product"));
    let description = translation
        .and_then(|item| item.description.as_deref())
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned);
    let primary_brand_name = product
        .primary_brand_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    // Vendor is not a surrogate Brand; do not repeat an identical name.
    let vendor = product
        .vendor
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && Some(*name) != primary_brand_name)
        .map(str::to_owned);
    // The owner sends display-ready values; only the boolean vocabulary needs the locale, because
    // it is the one value the owner cannot phrase (its i18n lives with the storefronts).
    let attributes = product
        .attributes
        .iter()
        .filter_map(|attribute| {
            let values = attribute
                .values
                .iter()
                .filter(|value| !value.text.trim().is_empty())
                .map(|value| {
                    if attribute.value_type.trim().eq_ignore_ascii_case("boolean") {
                        match value.text.trim().to_ascii_lowercase().as_str() {
                            "true" => t(locale, "product.selected.attributeYes", "Yes"),
                            "false" => t(locale, "product.selected.attributeNo", "No"),
                            _ => value.text.clone(),
                        }
                    } else {
                        value.text.clone()
                    }
                })
                .collect::<Vec<_>>();
            (!values.is_empty()).then(|| SelectedProductAttributeViewModel {
                code: attribute.code.clone(),
                label: if attribute.label.trim().is_empty() {
                    attribute.code.clone()
                } else {
                    attribute.label.trim().to_owned()
                },
                values,
            })
        })
        .collect::<Vec<_>>();
    let gallery = ordered_product_images(product)
        .into_iter()
        .enumerate()
        .map(|(index, image)| SelectedProductImageViewModel {
            url: image.url.clone(),
            enlarge_href: gallery_enlarge_href(&image.url),
            alt_text: image
                .alt_text
                .clone()
                .unwrap_or_else(|| format!("{} {}", title.as_str(), index + 1)),
            is_primary: index == 0,
        })
        .collect::<Vec<_>>();

    // Only an unambiguous relation from the same Product projection can turn
    // an actual display tag into an exact catalog filter. Keep unmatched text.
    let mut names = std::collections::HashMap::new();
    let mut id_counts = std::collections::HashMap::new();
    for tag in &product.catalog_tags {
        let id = crate::catalog_controls::parse_catalog_tag_id(Some(&tag.id))
            .ok()
            .flatten();
        if let Some(id) = id {
            *id_counts.entry(id).or_insert(0usize) += 1;
        }
        let key = tag.name.trim().to_ascii_lowercase();
        if !key.is_empty() {
            names
                .entry(key)
                .and_modify(|existing| *existing = None)
                .or_insert(id);
        }
    }
    // Mirror Product owner tag identity without adding an SSR-only dependency.
    let mut seen_tags = std::collections::HashSet::new();
    let tags = product
        .tags
        .iter()
        .map(|tag| tag.trim())
        .filter_map(|name| {
            let key = name.to_ascii_lowercase();
            if key.is_empty() || !seen_tags.insert(key.clone()) {
                return None;
            }
            let tag_id = names
                .get(&key)
                .copied()
                .flatten()
                .filter(|id| id_counts.get(id) == Some(&1));
            Some(SelectedProductTagViewModel {
                name: name.to_owned(),
                tag_id,
            })
        })
        .collect();

    SelectedProductViewModel {
        gallery,
        vendor,
        primary_brand_name: primary_brand_name.map(str::to_owned),
        tags,
        title,
        description,
        attributes_label: t(locale, "product.selected.attributes", "Specifications"),
        attributes,
    }
}

pub fn product_translation_for_locale<'a>(
    translations: &'a [ProductTranslation],
    requested_locale: Option<&str>,
) -> Option<&'a ProductTranslation> {
    requested_locale
        .and_then(|locale| {
            translations
                .iter()
                .find(|translation| locale_tags_match(&translation.locale, locale))
        })
        .or_else(|| translations.first())
}

pub fn format_seller_boundary(locale: Option<&str>, seller_id: Option<&str>) -> String {
    match seller_id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(seller_id) => format!(
            "{}: {seller_id}",
            t(locale, "product.common.sellerId", "seller id")
        ),
        None => t(
            locale,
            "product.common.sellerUnassigned",
            "seller id: unassigned",
        ),
    }
}

#[allow(dead_code)]
pub fn format_pricing_scope(
    locale: Option<&str>,
    price_list_id: Option<&str>,
    channel_slug: Option<&str>,
    channel_id: Option<&str>,
) -> Option<String> {
    let price_list_id = price_list_id.filter(|value| !value.trim().is_empty());
    let channel_slug = channel_slug.filter(|value| !value.trim().is_empty());
    let channel_id = channel_id.filter(|value| !value.trim().is_empty());

    if price_list_id.is_none() && channel_slug.is_none() && channel_id.is_none() {
        return None;
    }

    let mut parts = Vec::new();
    if let Some(price_list_id) = price_list_id {
        parts.push(t(locale, "product.selected.priceList", "price list") + " " + price_list_id);
    }
    match (channel_slug, channel_id) {
        (Some(channel_slug), Some(channel_id)) => parts.push(
            t(locale, "product.selected.channel", "channel")
                + " "
                + channel_slug
                + " ("
                + channel_id
                + ")",
        ),
        (Some(channel_slug), None) => {
            parts.push(t(locale, "product.selected.channel", "channel") + " " + channel_slug)
        }
        (None, Some(channel_id)) => {
            parts.push(t(locale, "product.selected.channel", "channel") + " " + channel_id)
        }
        (None, None) => {}
    }

    Some(parts.join(" | "))
}

#[allow(dead_code)]
pub fn format_pricing_context(locale: Option<&str>, context: &PricingResolutionContext) -> String {
    let mut parts = vec![
        format!(
            "{} {}",
            t(locale, "product.selected.currency", "currency"),
            context.currency_code,
        ),
        format!(
            "{} {}",
            t(locale, "product.selected.quantity", "qty"),
            context.quantity,
        ),
    ];

    if let Some(region_id) = context.region_id.as_deref() {
        parts.push(format!(
            "{} {}",
            t(locale, "product.selected.region", "region"),
            region_id,
        ));
    }
    if let Some(scope) = format_pricing_scope(
        locale,
        context.price_list_id.as_deref(),
        context.channel_slug.as_deref(),
        context.channel_id.as_deref(),
    ) {
        parts.push(scope);
    }

    parts.join(" | ")
}

pub fn count_label(template: &str, total: u64) -> String {
    grid_count_label(template, total)
}

/// One facet bucket rendered as a toggle link; selection always round-trips through the URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogFacetValueViewModel {
    pub value: String,
    pub label: String,
    pub count_label: String,
    pub selected: bool,
    /// Checkbox-like marker the adapter renders in front of the label.
    pub marker: String,
    pub href: String,
}

/// Keep the first owner buckets and every selected bucket visible. Partition
/// once without cloning, repeating, or reordering buckets within either group.
pub(crate) fn split_catalog_facet_values(
    values: Vec<CatalogFacetValueViewModel>,
    compact: bool,
) -> (
    Vec<CatalogFacetValueViewModel>,
    Vec<CatalogFacetValueViewModel>,
) {
    const COLLAPSED_BUCKETS: usize = 6;
    let (mut visible, mut remaining) = (Vec::new(), Vec::new());
    for (index, value) in values.into_iter().enumerate() {
        if !compact || index < COLLAPSED_BUCKETS || value.selected {
            visible.push(value);
        } else {
            remaining.push(value);
        }
    }
    (visible, remaining)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogFacetViewModel {
    pub code: String,
    pub label: String,
    pub is_enumerable: bool,
    /// Shown when the facet domain is unbounded and the storefront keeps its free-form input.
    pub unbounded_hint: Option<String>,
    pub is_truncated: bool,
    /// Shown when the owner cut the bucket list at its facet-value limit.
    pub truncated_hint: Option<String>,
    /// Link that drops this facet's selections; `None` while nothing of it is selected.
    pub clear_href: Option<String>,
    pub clear_label: String,
    pub values: Vec<CatalogFacetValueViewModel>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogFacetFiltersViewModel {
    pub title: String,
    pub facets: Vec<CatalogFacetViewModel>,
    pub show_empty_state: bool,
    pub empty_message: String,
    /// Link that drops every attribute-filter selection; `None` when nothing is selected.
    pub clear_href: Option<String>,
    pub clear_label: String,
}

/// Attribute codes the facet panel asks the owner to count, in catalog search-option order.
///
/// The owner counts only the facets a client asks for, so the storefront derives the request from
/// the same search options it offers as filter inputs — blank and duplicate codes are dropped.
pub fn build_catalog_facet_codes(options: &ProductCatalogSearchOptions) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    for option in &options.attribute_options {
        let code = option.value.trim().to_ascii_lowercase();
        if code.is_empty()
            || code.len() > 128
            || !code.bytes().all(|ch| {
                ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, b'_' | b'-')
            })
            || codes.contains(&code)
        {
            continue;
        }
        if codes.len() == MAX_PRODUCT_CATALOG_FACET_CODES {
            break;
        }
        codes.push(code);
    }
    codes
}

/// Maps one owner facet into the shared table facet contract.
///
/// The domain is derived from the owner's `is_enumerable` flag first and from the stored value type
/// second, so a bounded dictionary keeps its `multi` flag and an unbounded domain keeps its open
/// semantics even if a future value type arrives with a different name.
fn catalog_facet_to_grid(facet: &ProductCatalogFacet) -> GridFacet {
    let domain = if !facet.is_enumerable {
        FacetDomain::Open
    } else if facet.value_type.eq_ignore_ascii_case("boolean") {
        FacetDomain::Boolean
    } else {
        FacetDomain::Dictionary {
            multi: facet.value_type.eq_ignore_ascii_case("multiselect"),
        }
    };
    let mut mapped = GridFacet::from_buckets(
        facet.code.as_str(),
        facet.label.as_str(),
        domain,
        facet.total_products,
        facet
            .values
            .iter()
            .map(|value| FacetValue::new(value.value.clone(), value.label.clone(), value.count)),
    );
    // Truncation is either the owner cutting its own value limit or this mapping cutting ours;
    // both mean "there are more values than shown", and neither may be dropped silently.
    mapped.is_truncated |= facet.is_truncated;
    mapped
}

// Keep page numbers representable by the storefront GraphQL Int input on both transports.
const MAX_CATALOG_PAGE: u64 = i32::MAX as u64;
pub const CATALOG_PER_PAGE: u64 = 12;
pub(crate) const CATALOG_PAGE_SIZES: [u64; 3] = [CATALOG_PER_PAGE, 24, 48];

pub(crate) fn catalog_page_size(raw: Option<&str>) -> Option<u64> {
    match raw {
        Some("24") => Some(24),
        Some("48") => Some(48),
        _ => None,
    }
}

pub(crate) fn catalog_page_size_field(size: Option<u64>) -> (&'static str, Option<String>) {
    (
        "per_page",
        size.filter(|size| matches!(*size, 24 | 48))
            .map(|size| size.to_string()),
    )
}

pub(crate) fn catalog_accepts_page_size(size: u64) -> bool {
    CATALOG_PAGE_SIZES.contains(&size)
}
pub(crate) const SHOP_PREVIEW_LIMIT: u64 = 8;
pub(crate) fn is_shop_preview_limit(limit: u64) -> bool {
    matches!(limit, 4 | SHOP_PREVIEW_LIMIT | 12)
}

pub(crate) fn normalize_shop_preview_limit(limit: u64) -> u64 {
    if is_shop_preview_limit(limit) {
        limit
    } else {
        SHOP_PREVIEW_LIMIT
    }
}

pub fn parse_catalog_page(raw: Option<&str>) -> u64 {
    raw.filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|page| (1..=MAX_CATALOG_PAGE).contains(page))
        .unwrap_or(1)
}

pub(crate) fn catalog_list_view(route: &UiRouteContext) -> bool {
    route.query_value("view") == Some("list")
}

pub(crate) fn catalog_view_href(route: &UiRouteContext, base: &str, list: bool) -> String {
    let mut discovery = route.clone();
    discovery.query.retain(|key, _| {
        matches!(
            key.as_str(),
            "search"
                | "category_id"
                | "tag_id"
                | "brand_id"
                | "brand_search"
                | "attribute_filters"
                | "currency"
                | "min_price"
                | "max_price"
                | "sort_by"
                | "sort_direction"
                | "per_page"
        )
    });
    if list {
        discovery.query.insert("view".into(), "list".into());
    }
    catalog_page_href(
        &discovery,
        base,
        parse_catalog_page(route.query_value("page")),
    )
}

pub fn catalog_page_href(route: &UiRouteContext, base: &str, page: u64) -> String {
    let mut params = route.query.clone();
    if !catalog_list_view(route) {
        params.remove("view");
    }
    let tag_id = crate::catalog_controls::parse_catalog_tag_id(route.query_value("tag_id"))
        .ok()
        .flatten();
    let brand_id = crate::catalog_controls::parse_catalog_brand_id(route.query_value("brand_id"))
        .ok()
        .flatten();
    if tag_id.is_some()
        || brand_id.is_some()
        || route.query_value("min_price").is_some()
        || route.query_value("max_price").is_some()
    {
        // A tag-scoped catalog visit is discovery state, not a buyer handoff.
        params.retain(|key, _| {
            matches!(
                key.as_str(),
                "search"
                    | "category_id"
                    | "tag_id"
                    | "brand_id"
                    | "sort_by"
                    | "sort_direction"
                    | "attribute_filters"
                    | "currency"
                    | "view"
                    | "brand_search"
                    | "min_price"
                    | "max_price"
                    | "per_page"
            )
        });
        if let Some(id) = tag_id {
            params.insert("tag_id".to_owned(), id.to_string());
        }
        if let Some(id) = brand_id {
            params.insert("brand_id".to_owned(), id.to_string());
        }
    }
    let (key, size) = catalog_page_size_field(catalog_page_size(route.query_value("per_page")));
    if let Some(size) = size {
        params.insert(key.to_owned(), size);
    } else {
        params.remove(key);
    }
    if page <= 1 {
        params.remove("page");
    } else {
        params.insert("page".to_owned(), page.to_string());
    }
    if params.is_empty() {
        return base.to_owned();
    }
    let pairs: Vec<_> = params
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    format!("{base}?{}", encode_ui_query_pairs(&pairs))
}

/// Parse discovery bounds even on detail, where they are only return state.
pub(crate) fn catalog_route_price_range(
    route: &UiRouteContext,
    currency: Option<&str>,
) -> Result<(Option<String>, Option<String>), ()> {
    let bound = |key| {
        route
            .query_value(key)
            .filter(|value| !value.is_empty())
            .map(|value| value.replace(',', "."))
    };
    let min = bound("min_price");
    let max = bound("max_price");
    if !crate::catalog_controls::valid_catalog_price_range(min.as_deref(), max.as_deref(), currency)
    {
        return Err(());
    }
    Ok((min, max))
}

/// Carry only normalized discovery fields between a catalog and its cards.
pub(crate) fn catalog_navigation_fields(
    route: &UiRouteContext,
    controls: &CatalogListInput,
) -> Vec<(&'static str, Option<String>)> {
    let mut canonical = controls.clone();
    canonical.category_id = canonical
        .category_id
        .as_deref()
        .and_then(catalog_category_option_id)
        .map(|id| id.to_string());
    (canonical.min_price, canonical.max_price) =
        catalog_route_price_range(route, canonical.currency_code.as_deref()).unwrap_or_default();
    let mut filters = std::mem::take(&mut canonical.attribute_filters);
    filters.retain(|entry| rustok_grid::facet_panel::split_selection(entry).is_some());
    let mut fields = catalog_discovery_fields(&canonical, &filters);
    fields.extend([
        (
            "brand_search",
            catalog_brand_search(route.query_value("brand_search")),
        ),
        ("view", catalog_list_view(route).then(|| "list".to_owned())),
    ]);
    fields
}

pub(crate) fn catalog_navigation_page(page: u64) -> (&'static str, Option<String>) {
    (
        "page",
        (2..=MAX_CATALOG_PAGE)
            .contains(&page)
            .then(|| page.to_string()),
    )
}

/// Reissue only the failed list request's normalized discovery state on the
/// host's mounted catalog path, never the raw route query or buyer selectors.
pub(crate) fn catalog_list_retry_href(
    catalog_base: &str,
    controls: &CatalogListInput,
    page: u64,
) -> String {
    let mut canonical = controls.clone();
    canonical.category_id = controls
        .category_id
        .as_deref()
        .and_then(catalog_category_option_id)
        .map(|id| id.to_string());
    let mut filters = std::mem::take(&mut canonical.attribute_filters);
    filters.retain(|entry| rustok_grid::facet_panel::split_selection(entry).is_some());
    let href = build_catalog_query_with_filters(catalog_base, &canonical, filters);
    apply_ui_query_pairs(&href, &[catalog_navigation_page(page)])
}

/// Remove only the explicit tag scope; search and the ordinary filters stay.
pub(crate) fn clear_catalog_tag_href(
    catalog_base: &str,
    controls: &CatalogListInput,
) -> Option<String> {
    controls.tag_id?;
    let mut cleared = controls.clone();
    cleared.tag_id = None;
    cleared.category_id = controls
        .category_id
        .as_deref()
        .and_then(catalog_category_option_id)
        .map(|id| id.to_string());
    let filters = std::mem::take(&mut cleared.attribute_filters);
    Some(build_catalog_query_with_filters(
        catalog_base,
        &cleared,
        filters,
    ))
}

pub(crate) fn clear_catalog_brand_href(
    catalog_base: &str,
    controls: &CatalogListInput,
) -> Option<String> {
    controls.brand_id?;
    let mut cleared = controls.clone();
    cleared.brand_id = None;
    cleared.category_id = controls
        .category_id
        .as_deref()
        .and_then(catalog_category_option_id)
        .map(|id| id.to_string());
    let filters = std::mem::take(&mut cleared.attribute_filters);
    Some(build_catalog_query_with_filters(
        catalog_base,
        &cleared,
        filters,
    ))
}

pub(crate) fn catalog_brand_href(catalog_base: &str, brand_id: uuid::Uuid) -> String {
    apply_ui_query_pairs(catalog_base, &[("brand_id", Some(brand_id.to_string()))])
}

pub(crate) fn catalog_tag_href(catalog_base: &str, tag_id: uuid::Uuid) -> String {
    apply_ui_query_pairs(catalog_base, &[("tag_id", Some(tag_id.to_string()))])
}

/// Recover from a confirmed zero-match catalog, not a failed read or an
/// out-of-range page. Only normalized catalog scope and ordering survive.
pub(crate) fn catalog_zero_match_reset_href(
    catalog_base: &str,
    controls: &CatalogListInput,
    total: u64,
) -> Option<String> {
    let has_attribute_filter = controls
        .attribute_filters
        .iter()
        .any(|filter| rustok_grid::facet_panel::split_selection(filter).is_some());
    if total != 0 || (controls.search.is_none() && !has_attribute_filter) {
        return None;
    }
    let category_id = controls
        .category_id
        .as_deref()
        .and_then(catalog_category_option_id)
        .map(|id| id.to_string());
    Some(apply_ui_query_pairs(
        catalog_base,
        &[
            ("category_id", category_id),
            ("tag_id", controls.tag_id.map(|id| id.to_string())),
            ("brand_id", controls.brand_id.map(|id| id.to_string())),
            ("min_price", controls.min_price.clone()),
            ("max_price", controls.max_price.clone()),
            ("currency", controls.currency_code.clone()),
            ("sort_by", controls.sort_by.clone()),
            ("sort_direction", controls.sort_direction.clone()),
        ],
    ))
}

pub(crate) struct AppliedCatalogSearch {
    pub query: String,
    pub clear_href: String,
}

/// Display and clear only the accepted text query. The same catalog state
/// builder as the facet actions retains discovery settings, never buyer data.
pub(crate) fn applied_catalog_search(
    catalog_base: &str,
    controls: &CatalogListInput,
) -> Option<AppliedCatalogSearch> {
    let query = controls.search.as_deref()?.trim();
    if query.is_empty() {
        return None;
    }
    let mut cleared = controls.clone();
    cleared.search = None;
    cleared.category_id = controls
        .category_id
        .as_deref()
        .and_then(catalog_category_option_id)
        .map(|id| id.to_string());
    let filters = std::mem::take(&mut cleared.attribute_filters);
    Some(AppliedCatalogSearch {
        query: query.to_owned(),
        clear_href: build_catalog_query_with_filters(catalog_base, &cleared, filters),
    })
}

pub(crate) struct ActiveCatalogAttributeFilter {
    pub code_label: String,
    pub value_label: String,
    pub remove_href: String,
}

/// An active filter is one shared semantic selection: case-insensitive code
/// and exact trimmed value. Missing, stale, or ambiguous metadata must not
/// prevent removing an otherwise valid selection.
pub(crate) fn active_catalog_attribute_filters(
    catalog_base: &str,
    controls: &CatalogListInput,
    facets: &[ProductCatalogFacet],
    options: &[crate::model::ProductCatalogSearchOption],
) -> Vec<ActiveCatalogAttributeFilter> {
    use rustok_grid::facet_panel::split_selection;
    let mut seen = std::collections::HashSet::new();
    let mut normalized = controls.clone();
    normalized.category_id = controls
        .category_id
        .as_deref()
        .and_then(catalog_category_option_id)
        .map(|id| id.to_string());
    controls
        .attribute_filters
        .iter()
        .filter_map(|entry| {
            let (code, value) = split_selection(entry)?;
            if !seen.insert((code.to_ascii_lowercase(), value)) {
                return None;
            }
            let mut matching_facets = facets
                .iter()
                .filter(|facet| facet.code.trim().eq_ignore_ascii_case(code));
            let facet = matching_facets
                .next()
                .filter(|_| matching_facets.next().is_none());
            let code_label = facet
                .map(|facet| facet.label.trim())
                .filter(|label| !label.is_empty())
                .or_else(|| {
                    let mut matching_options = options
                        .iter()
                        .filter(|option| option.value.trim().eq_ignore_ascii_case(code));
                    let option = matching_options.next()?;
                    let label = option.label.trim();
                    (matching_options.next().is_none() && !label.is_empty()).then_some(label)
                })
                .unwrap_or(code);
            let value_label = facet
                .and_then(|facet| {
                    let mut matches = facet
                        .values
                        .iter()
                        .filter(|bucket| bucket.value.trim() == value);
                    let label = matches.next()?.label.trim();
                    (matches.next().is_none() && !label.is_empty()).then_some(label)
                })
                .unwrap_or(value);
            Some(ActiveCatalogAttributeFilter {
                code_label: code_label.to_owned(),
                value_label: value_label.to_owned(),
                remove_href: build_catalog_facet_toggle_query(
                    catalog_base,
                    &normalized,
                    code,
                    value,
                ),
            })
        })
        .collect()
}

pub(crate) struct CatalogPaginationLabels {
    pub first_page: String,
    pub empty_page: String,
    pub previous_page: String,
    pub next_page: String,
    pub navigation: String,
}

pub(crate) fn catalog_pagination_labels(locale: Option<&str>) -> CatalogPaginationLabels {
    CatalogPaginationLabels {
        first_page: t(locale, "product-list-firstPage", "Back to the first page"),
        empty_page: t(
            locale,
            "product-list-pageEmpty",
            "No products on this page.",
        ),
        previous_page: t(locale, "product-list-previousPage", "Previous page"),
        next_page: t(locale, "product-list-nextPage", "Next page"),
        navigation: t(locale, "product-list-pagination", "Catalog pages"),
    }
}

/// The owner continuation bit permits an adjacent link even without an exact total.
pub fn catalog_page_targets(page: u64, has_next: bool, empty: bool) -> (Option<u64>, Option<u64>) {
    if !(1..=MAX_CATALOG_PAGE).contains(&page) {
        return (None, None);
    }
    (
        (page > 1).then(|| if empty { 1 } else { page - 1 }),
        (!empty && has_next && page < MAX_CATALOG_PAGE).then(|| page + 1),
    )
}

/// Only show numbered links when the observed page agrees with the owner's total.
pub(crate) fn catalog_numbered_pages(
    page: u64,
    per_page: u64,
    total: u64,
    has_next: bool,
    item_count: usize,
) -> Option<Vec<Option<usize>>> {
    if page == 0 || per_page == 0 || total == 0 || item_count == 0 {
        return None;
    }
    let last = total.div_ceil(per_page);
    if last > MAX_CATALOG_PAGE || page > last || has_next != (page < last) {
        return None;
    }
    // Since page <= ceil(total / per_page), this offset is strictly below total.
    let offset = (page - 1) * per_page;
    let page_items = (total - offset).min(per_page);
    if u64::try_from(item_count).ok()? != page_items {
        return None;
    }
    Some(rustok_grid::pagination::pagination_items(
        usize::try_from(page).ok()?,
        usize::try_from(last).ok()?,
    ))
}

/// Query of the current catalog page with one facet selection flipped.
pub fn build_catalog_facet_toggle_query(
    module_route_base: &str,
    controls: &CatalogListInput,
    code: &str,
    value: &str,
) -> String {
    let filters = toggle_attribute_filter(controls.attribute_filters.as_slice(), code, value);
    build_catalog_query_with_filters(module_route_base, controls, filters)
}

/// Query of the current catalog page without the selections of one facet.
pub fn build_catalog_facet_clear_code_query(
    module_route_base: &str,
    controls: &CatalogListInput,
    code: &str,
) -> String {
    let filters = clear_attribute_filter_code(controls.attribute_filters.as_slice(), code);
    build_catalog_query_with_filters(module_route_base, controls, filters)
}

/// Query of the current catalog page without any attribute-filter selection.
pub fn build_catalog_facet_clear_query(
    module_route_base: &str,
    controls: &CatalogListInput,
) -> String {
    build_catalog_query_with_filters(module_route_base, controls, Vec::new())
}

pub(crate) fn catalog_brand_search(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| {
            !value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

pub(crate) fn clear_catalog_price_href(base: &str, controls: &CatalogListInput) -> String {
    let mut fields = catalog_brand_search_fields(controls);
    for (field, value) in &mut fields {
        if matches!(*field, "min_price" | "max_price") {
            *value = None;
        }
    }
    fields.push(("page", None));
    apply_ui_query_pairs(base, &fields)
}

pub(crate) fn catalog_brand_search_fields(
    controls: &CatalogListInput,
) -> Vec<(&'static str, Option<String>)> {
    catalog_discovery_fields(controls, controls.attribute_filters.as_slice())
}

pub(crate) fn select_catalog_brand_href(
    base: &str,
    controls: &CatalogListInput,
    brand: uuid::Uuid,
) -> String {
    let mut controls = controls.clone();
    controls.brand_id = Some(brand);
    let filters = std::mem::take(&mut controls.attribute_filters);
    build_catalog_query_with_filters(base, &controls, filters)
}

fn catalog_discovery_fields(
    controls: &CatalogListInput,
    filters: &[String],
) -> Vec<(&'static str, Option<String>)> {
    let serialized = serialize_attribute_filters(filters);
    vec![
        ("search", controls.search.clone()),
        ("category_id", controls.category_id.clone()),
        ("tag_id", controls.tag_id.map(|id| id.to_string())),
        ("brand_id", controls.brand_id.map(|id| id.to_string())),
        ("min_price", controls.min_price.clone()),
        ("max_price", controls.max_price.clone()),
        ("sort_by", controls.sort_by.clone()),
        ("sort_direction", controls.sort_direction.clone()),
        (
            "attribute_filters",
            (!serialized.is_empty()).then_some(serialized),
        ),
        ("currency", controls.currency_code.clone()),
        catalog_page_size_field(controls.per_page),
    ]
}

fn build_catalog_query_with_filters(
    module_route_base: &str,
    controls: &CatalogListInput,
    filters: Vec<String>,
) -> String {
    apply_ui_query_pairs(
        module_route_base,
        &catalog_discovery_fields(controls, &filters),
    )
}

pub fn build_catalog_facet_filters_view_model(
    module_route_base: &str,
    facets: &[ProductCatalogFacet],
    controls: &CatalogListInput,
    labels: CatalogFacetLabels,
) -> CatalogFacetFiltersViewModel {
    // The panel semantics (selection state, markers, count rendering, hints, limits) live in the
    // shared table toolkit; only the links below are product-specific.
    let grid_facets: Vec<GridFacet> = facets.iter().map(catalog_facet_to_grid).collect();
    let panel = FacetPanel::build(
        grid_facets.as_slice(),
        controls.attribute_filters.as_slice(),
        &labels.to_grid_labels(),
    );

    let facets: Vec<CatalogFacetViewModel> = panel
        .facets
        .iter()
        .map(|facet| CatalogFacetViewModel {
            code: facet.key.clone(),
            label: facet.label.clone(),
            is_enumerable: facet.is_enumerable,
            unbounded_hint: facet.unbounded_hint.clone(),
            is_truncated: facet.is_truncated,
            truncated_hint: facet.truncated_hint.clone(),
            clear_href: facet.has_selection.then(|| {
                build_catalog_facet_clear_code_query(
                    module_route_base,
                    controls,
                    facet.key.as_str(),
                )
            }),
            clear_label: facet.clear_label.clone(),
            values: facet
                .values
                .iter()
                .map(|value| CatalogFacetValueViewModel {
                    value: value.value.clone(),
                    label: value.label.clone(),
                    count_label: value.count_label.clone(),
                    selected: value.selected,
                    marker: value.marker.clone(),
                    href: build_catalog_facet_toggle_query(
                        module_route_base,
                        controls,
                        facet.key.as_str(),
                        value.value.as_str(),
                    ),
                })
                .collect(),
        })
        .collect();

    CatalogFacetFiltersViewModel {
        title: panel.title,
        show_empty_state: panel.show_empty_state,
        empty_message: panel.empty_message,
        clear_href: (!controls.attribute_filters.is_empty())
            .then(|| build_catalog_facet_clear_query(module_route_base, controls)),
        clear_label: panel.clear_label,
        facets,
    }
}

/// Formats the catalog-card "from" price snapshot provided by the Product owner.
pub fn format_product_list_price_from(
    template: &str,
    price: &crate::model::ProductListPrice,
) -> String {
    template.replace(
        "{value}",
        &format!("{} {}", price.amount, price.currency_code),
    )
}

#[cfg(target_arch = "wasm32")]
pub(super) fn reprice_recommendation_cards(
    seed: &rustok_product_relations_storefront::ProductRecommendations,
    fresh: Option<&rustok_product_relations_storefront::ProductRecommendations>,
    currency: Option<&str>,
) -> rustok_product_relations_storefront::ProductRecommendations {
    use rustok_product_relations_storefront::{ProductRecommendations, RelatedProduct};
    let group = |seed: &[RelatedProduct], fresh: Option<&[RelatedProduct]>| {
        seed.iter()
            .filter_map(|item| {
                let verified = match fresh {
                    Some(fresh) => Some(fresh.iter().find(|product| product.id == item.id)?),
                    None => None,
                };
                let mut card = item.clone();
                card.price_from = verified
                    .and_then(|product| product.price_from.as_ref())
                    .filter(|price| Some(price.currency_code.as_str()) == currency)
                    .cloned();
                Some(card)
            })
            .collect()
    };
    ProductRecommendations {
        related: group(&seed.related, fresh.map(|result| result.related.as_slice())),
        accessories: group(
            &seed.accessories,
            fresh.map(|result| result.accessories.as_slice()),
        ),
    }
}

pub(super) const SAME_BRAND_PAGE_SIZE: u64 = 9;

pub(super) fn sole_primary_brand(
    links: impl IntoIterator<Item = (bool, Option<uuid::Uuid>)>,
) -> Option<uuid::Uuid> {
    let mut primary = links.into_iter().filter(|(primary, _)| *primary);
    let (_, id) = primary.next()?;
    if primary.next().is_some() {
        return None;
    }
    id.filter(|id| !id.is_nil())
}

pub(super) fn verified_primary_brand_name(
    primary_id: uuid::Uuid,
    received_id: uuid::Uuid,
    name: &str,
) -> Option<String> {
    let name = name.trim();
    (!primary_id.is_nil() && primary_id == received_id && !name.is_empty()).then(|| name.to_owned())
}

pub(super) fn same_brand_cards(
    current_product: uuid::Uuid,
    candidates: impl IntoIterator<Item = crate::model::SameBrandCard>,
) -> Vec<crate::model::SameBrandCard> {
    let mut seen = std::collections::BTreeSet::from([current_product]);
    candidates
        .into_iter()
        .filter(|item| !item.id.is_nil() && !item.title.trim().is_empty() && seen.insert(item.id))
        .take((SAME_BRAND_PAGE_SIZE - 1) as usize)
        .collect()
}

pub(super) fn related_product_links(
    route_base: &str,
    currency: Option<String>,
    products: Vec<rustok_product_relations_storefront::RelatedProduct>,
) -> Vec<rustok_product_relations_storefront::RelatedProductLink> {
    products
        .into_iter()
        .map(|product| {
            let href = apply_ui_query_pairs(
                route_base,
                &[
                    ("product_id", Some(product.id.to_string())),
                    ("currency", currency.clone()),
                ],
            );
            rustok_product_relations_storefront::RelatedProductLink { product, href }
        })
        .collect()
}

pub fn build_catalog_rail_view_model(
    module_route_base: &str,
    items: &[crate::model::ProductListItem],
    total: u64,
    locale: Option<&str>,
    labels: ProductCatalogRailLabels,
) -> ProductCatalogRailViewModel {
    let items: Vec<ProductCatalogRailItemViewModel> = items
        .iter()
        .map(|product| ProductCatalogRailItemViewModel {
            product_type: product
                .product_type
                .clone()
                .unwrap_or_else(|| labels.catalog_fallback_label.clone()),
            title: product.title.clone(),
            vendor: product
                .vendor
                .clone()
                .unwrap_or_else(|| labels.vendor_fallback_label.clone()),
            seller_boundary: format_seller_boundary(locale, product.seller_id.as_deref()),
            published_at: product
                .published_at
                .clone()
                .unwrap_or_else(|| product.created_at.clone()),
            href: apply_ui_query_pairs(
                module_route_base,
                &[("product_id", Some(product.id.clone()))],
            ),
            image_url: product
                .primary_image
                .as_ref()
                .filter(|image| !image.url.trim().is_empty())
                .map(|image| image.url.clone()),
            image_alt: product
                .primary_image
                .as_ref()
                .and_then(|image| image.alt_text.clone())
                .unwrap_or_else(|| {
                    format!(
                        "{}{}",
                        labels.image_alt_fallback.as_str(),
                        product.title.as_str()
                    )
                }),
            price_label: product.price_from.as_ref().map(|price| {
                format_product_list_price_from(labels.price_from_template.as_str(), price)
            }),
            compare_at_price_label: product.price_from.as_ref().and_then(|price| {
                if !price.on_sale {
                    return None;
                }
                price
                    .compare_at_amount
                    .as_deref()
                    .filter(|amount| !amount.is_empty())
                    .map(|amount| format!("{amount} {}", price.currency_code))
            }),
            on_sale: product
                .price_from
                .as_ref()
                .is_some_and(|price| price.on_sale),
            is_bundle: product
                .product_type
                .as_deref()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("bundle"))
                || product
                    .tags
                    .iter()
                    .any(|tag| tag.eq_ignore_ascii_case("bundle")),
        })
        .collect();

    ProductCatalogRailViewModel {
        title: labels.title,
        total_label: count_label(labels.total_template.as_str(), total),
        empty_message: labels.empty_message,
        open_label: labels.open_label,
        price_missing_label: labels.price_missing_label,
        show_empty_state: items.is_empty(),
        items,
    }
}

pub(crate) fn pricing_quote_matches_request(
    product: &ProductPricingDetail,
    requested: Option<&PricingResolutionContext>,
) -> bool {
    match (requested, product.resolution_context.as_ref()) {
        (None, None) => {
            product.resolved_at.is_none()
                && product
                    .variants
                    .iter()
                    .all(|variant| variant.effective_price.is_none())
        }
        (Some(expected), Some(actual)) => {
            pricing_context_matches_request(actual, expected)
                && product
                    .resolved_at
                    .as_deref()
                    .is_some_and(rustok_pricing_storefront::valid_quote_time)
                && product.variants.iter().all(|variant| {
                    variant
                        .effective_price
                        .as_ref()
                        .is_none_or(|price| price.currency_code == expected.currency_code)
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        PricingResolutionContext, ProductAttribute, ProductAttributeValue, ProductDetail,
        ProductImage, ProductPrice, ProductTranslation, ProductVariant,
    };

    #[test]
    fn product_breadcrumbs_use_only_the_exact_admitted_primary_category() {
        let primary = uuid::Uuid::from_u128(1);
        let filtered = uuid::Uuid::from_u128(2);
        let route = UiRouteContext {
            locale: Some("ru".into()),
            route_segment: Some("products".into()),
            query: [
                ("category_id".into(), filtered.to_string()),
                ("currency".into(), "RUB".into()),
                ("cart_id".into(), "legacy-session".into()),
            ]
            .into(),
            ..Default::default()
        };
        let admitted = ProductCatalogCategoryOption {
            image_url: None,
            value: primary.to_string(),
            label: "Одежда › Обувь".into(),
            name: "Обувь".into(),
            parent_id: None,
        };
        assert!(product_category_breadcrumb(&route, primary, &[]).is_none());
        assert!(
            product_category_breadcrumb(&route, primary, &[admitted.clone(), admitted.clone()])
                .is_none()
        );
        let id_only = ProductCatalogCategoryOption {
            label: primary.to_string(),
            ..admitted.clone()
        };
        assert!(product_category_breadcrumb(&route, primary, &[id_only]).is_none());

        let category = product_category_breadcrumb(
            &route,
            primary,
            &[
                ProductCatalogCategoryOption {
                    image_url: None,
                    value: filtered.to_string(),
                    label: "Текущий фильтр".into(),
                    name: "Фильтр".into(),
                    parent_id: None,
                },
                admitted,
            ],
        );
        let crumbs = build_product_breadcrumbs(&route, category, "Ботинки".into());
        assert_eq!(crumbs.len(), 4);
        assert_eq!(crumbs[0].href.as_deref(), Some("/ru"));
        assert_eq!(crumbs[1].href.as_deref(), Some("/ru/modules/products"));
        assert_eq!(crumbs[2].label, "Одежда › Обувь");
        assert_eq!(
            crumbs[2].href,
            Some(format!("/ru/modules/products?category_id={primary}"))
        );
        assert_eq!(crumbs[3].label, "Ботинки");
        assert_eq!(crumbs[3].href, None);
        assert!(crumbs[3].is_current);
    }

    #[test]
    fn shop_category_cards_keep_owner_order_and_only_admitted_direct_children() {
        let id = uuid::Uuid::from_u128;
        let row = |own, parent: Option<u128>, name: &str| ProductCatalogCategoryOption {
            image_url: None,
            value: id(own).to_string(),
            label: format!("Filter path {own}"),
            name: name.to_string(),
            parent_id: parent.map(|parent| id(parent).to_string()),
        };
        let mut malformed = row(300, Some(1), "Malformed parent");
        malformed.parent_id = Some("unknown".to_string());
        let catalog = vec![
            row(10, Some(1), "Duplicated child"),
            row(11, Some(1), " Subcategory A "),
            row(1, None, " Category "),
            row(11_000, Some(11), "Grandchild"),
            row(10, Some(1), "Conflicting child"),
            row(12, Some(1), ""),
            row(13, Some(1), "Subcategory C"),
            row(14, Some(1), "Over the child limit"),
            row(280, None, "Ambiguous root"),
            row(280, Some(1), "Duplicate root"),
            row(290, Some(290), "Self-parented"),
            row(299, Some(290), "Not promoted"),
            malformed,
            row(301, Some(302), "Orphan"),
            row(0, None, "Nil"),
        ];
        let rows: Vec<_> = catalog
            .into_iter()
            .chain((2..=9).map(|n| row(n, None, "Root")))
            .collect();
        let cards = build_shop_category_cards("/modules/products", &rows);
        assert_eq!(cards.len(), 8);
        assert_eq!(cards[0].root.label, "Category");
        assert_eq!(
            cards[0].root.href,
            format!("/modules/products?category_id={}", id(1))
        );
        assert_eq!(
            cards[0]
                .children
                .iter()
                .map(|link| link.label.as_str())
                .collect::<Vec<_>>(),
            vec!["Subcategory A", "Filter path 12", "Subcategory C"]
        );
        assert_eq!(
            cards[0].children[0].href,
            format!("/modules/products?category_id={}", id(11))
        );
        assert_eq!(
            cards[7].root.href,
            format!("/modules/products?category_id={}", id(8))
        );
        assert!(cards[1..].iter().all(|card| card.children.is_empty()));
    }

    #[test]
    fn category_navigation_uses_verified_direct_links_without_kept_filters() {
        let id = uuid::Uuid::from_u128;
        let row = |own, parent: Option<u128>, name: &str| ProductCatalogCategoryOption {
            image_url: None,
            value: id(own).to_string(),
            parent_id: parent.map(|parent| id(parent).to_string()),
            name: name.into(),
            label: format!("Path › {name}"),
        };
        let options = [
            row(1, None, "Одежда"),
            row(2, Some(1), "Обувь"),
            row(3, Some(2), "Ботинки"),
            row(4, Some(3), "Зимние"),
            row(5, Some(2), "Дубликат"),
            row(5, Some(2), "Второй дубликат"),
        ];
        let base = "/ru/modules/products";
        let navigation = build_catalog_category_navigation(
            base,
            &id(2).to_string(),
            Some("RUB"),
            Some("ru"),
            &options,
        )
        .unwrap();
        assert_eq!(navigation.title, "Обувь");
        assert_eq!(
            navigation.breadcrumbs[0].href.as_deref(),
            Some("/ru/modules/products?currency=RUB")
        );
        assert_eq!(navigation.breadcrumbs[1].label, "Одежда");
        assert_eq!(navigation.breadcrumbs[2].label, "Обувь");
        assert!(navigation.breadcrumbs[2].is_current);
        assert_eq!(navigation.breadcrumbs[2].href, None);
        assert_eq!(navigation.children.len(), 1);
        assert_eq!(navigation.children[0].label, "Ботинки");
        assert_eq!(
            navigation.children[0].href,
            Some(format!("{base}?category_id={}&currency=RUB", id(3))),
        );
        assert!(
            build_catalog_category_navigation(base, &id(8).to_string(), None, None, &options,)
                .is_none()
        );
    }

    #[test]
    fn category_breadcrumb_orders_full_ancestry_and_hides_the_entire_broken_chain() {
        let id = |value| uuid::Uuid::from_u128(value).to_string();
        let row = |own, parent, name: &str| ProductCatalogCategoryOption {
            image_url: None,
            value: id(own),
            parent_id: parent,
            name: name.into(),
            label: name.into(),
        };
        let root = row(1, None, "Root");
        let ancestor = row(2, Some(id(1)), "Ancestor");
        let parent = row(3, Some(id(2)), "Parent");
        let current = row(4, Some(id(3)), "Current");
        let base = "/modules/products";
        let full = [
            parent.clone(),
            root.clone(),
            current.clone(),
            ancestor.clone(),
        ];
        let nav =
            build_catalog_category_navigation(base, &id(4), Some("EUR"), None, &full).unwrap();
        assert_eq!(
            nav.breadcrumbs
                .iter()
                .map(|entry| entry.label.as_str())
                .collect::<Vec<_>>(),
            ["All categories", "Root", "Ancestor", "Parent", "Current"]
        );
        for (index, category) in (1..=3).enumerate() {
            assert_eq!(
                nav.breadcrumbs[index + 1].href,
                Some(format!("{base}?category_id={}&currency=EUR", id(category)))
            );
        }

        let cyclic_root = row(1, Some(id(4)), "Root");
        let malformed_root = row(1, Some("invalid".into()), "Root");
        let blank_root = row(1, None, "");
        let broken = [
            vec![parent.clone(), current.clone(), ancestor.clone()],
            vec![
                parent.clone(),
                current.clone(),
                ancestor.clone(),
                root.clone(),
                root.clone(),
            ],
            vec![
                parent.clone(),
                current.clone(),
                ancestor.clone(),
                cyclic_root,
            ],
            vec![
                parent.clone(),
                current.clone(),
                ancestor.clone(),
                malformed_root,
            ],
            vec![parent, current, ancestor, blank_root],
        ];
        for mut options in broken {
            options.push(row(5, Some(id(4)), "Child"));
            let nav =
                build_catalog_category_navigation(base, &id(4), None, None, &options).unwrap();
            assert_eq!(nav.breadcrumbs.len(), 2);
            assert_eq!(nav.breadcrumbs[1].label, "Current");
            assert!(nav.breadcrumbs[1].is_current);
            assert!(nav.breadcrumbs[1].href.is_none());
            assert!(nav.children.is_empty());
            assert!(shop_arrivals_category_link(base, &id(4), &options).is_none());
        }
    }

    #[test]
    fn category_leaf_links_only_verified_same_parent_in_directory_order() {
        let id = |value| uuid::Uuid::from_u128(value).to_string();
        let row = |own, parent, name: &str| ProductCatalogCategoryOption {
            image_url: None,
            value: id(own),
            parent_id: parent,
            name: name.into(),
            label: name.into(),
        };
        let root = row(1, None, "Root");
        let current = row(2, Some(id(1)), "Current");
        let mut rows = vec![
            row(3, Some(id(1)), "First"),
            current.clone(),
            row(4, Some(id(1)), "Duplicate"),
            row(4, Some(id(1)), "Duplicate again"),
            row(5, Some(id(1)), ""),
            row(6, None, "Other root"),
            row(19, None, "Root leaf"),
            row(7, Some(id(6)), "Other section"),
            root,
            row(8, Some(id(1)), "Second"),
        ];
        rows.extend((9..=16).map(|n| row(n, Some(id(1)), "Later")));
        let base = "/modules/products";
        let nav =
            build_catalog_category_navigation(base, &id(2), Some("EUR"), None, &rows).unwrap();
        assert!(nav.children.is_empty());
        assert_eq!(nav.siblings.len(), 8);
        assert_eq!(nav.siblings[0].label, "First");
        assert_eq!(
            nav.siblings[0].href,
            Some(format!("{base}?category_id={}&currency=EUR", id(3)))
        );
        assert_eq!(nav.siblings[1].label, "Second");
        assert_eq!(
            nav.siblings[7].href,
            Some(format!("{base}?category_id={}&currency=EUR", id(14)))
        );
        assert!(
            build_catalog_category_navigation(base, &id(19), None, None, &rows)
                .unwrap()
                .siblings
                .is_empty()
        );

        rows.push(ProductCatalogCategoryOption {
            value: "invalid".into(),
            ..row(17, Some(id(2)), "Uncertain child")
        });
        let nav = build_catalog_category_navigation(base, &id(2), None, None, &rows).unwrap();
        assert!(nav.children.is_empty());
        assert!(nav.siblings.is_empty());

        rows.push(row(18, Some(id(2)), "Child"));
        let nav = build_catalog_category_navigation(base, &id(2), None, None, &rows).unwrap();
        assert_eq!(nav.children.len(), 1);
        assert_eq!(nav.children[0].label, "Child");
        assert!(nav.siblings.is_empty());

        let invalid_hierarchy = [current, row(3, Some(id(1)), "Sibling without parent")];
        let nav = build_catalog_category_navigation(base, &id(2), None, None, &invalid_hierarchy)
            .unwrap();
        assert!(nav.siblings.is_empty());
    }

    #[test]
    fn same_brand_requires_one_primary_and_an_independent_bounded_rail() {
        let id = uuid::Uuid::from_u128;
        assert_eq!(
            sole_primary_brand([(false, Some(id(9))), (true, Some(id(2)))]),
            Some(id(2))
        );
        assert_eq!(
            sole_primary_brand([(true, Some(id(2))), (true, Some(id(2)))]),
            None
        );
        assert_eq!(sole_primary_brand([(true, Some(uuid::Uuid::nil()))]), None);
        assert_eq!(
            sole_primary_brand([(true, None), (false, Some(id(2)))]),
            None
        );

        let products =
            [1, 2, 2, 0, 3, 4, 5, 6, 7, 8, 9, 10].map(|number| crate::model::SameBrandCard {
                id: id(number),
                title: format!("Product {number}"),
                primary_image: None,
            });
        let cards = same_brand_cards(id(1), products);
        assert_eq!(
            cards.iter().map(|card| card.id).collect::<Vec<_>>(),
            (2..=9).map(id).collect::<Vec<_>>(),
        );
    }

    #[test]
    fn quote_observation_cannot_downgrade_to_inspection_or_change_currency_or_quantity() {
        let expected = PricingResolutionContext {
            currency_code: "JPY".into(),
            region_id: None,
            price_list_id: None,
            channel_id: None,
            channel_slug: None,
            quantity: 2,
        };
        let mut product = ProductPricingDetail {
            id: "product-1".into(),
            resolution_context: None,
            resolved_at: None,
            variants: vec![crate::model::ProductPricingVariant {
                id: "sku".into(),
                title: "SKU".into(),
                sku: None,
                effective_price: None,
            }],
        };
        assert!(pricing_quote_matches_request(&product, None));
        assert!(!pricing_quote_matches_request(&product, Some(&expected)));
        product.resolution_context = Some(expected.clone());
        assert!(!pricing_quote_matches_request(&product, Some(&expected)));
        product.resolved_at = Some("2026-10-30T10:00:00Z".into());
        assert!(pricing_quote_matches_request(&product, Some(&expected)));
        assert!(!pricing_quote_matches_request(&product, None));
        let mut other = expected.clone();
        other.currency_code = "EUR".into();
        assert!(!pricing_quote_matches_request(&product, Some(&other)));
        other.currency_code = "JPY".into();
        other.quantity = 3;
        assert!(!pricing_quote_matches_request(&product, Some(&other)));
    }

    #[test]
    fn catalog_pagination_parses_whole_bounded_numbers_and_recovers_empty_pages() {
        for invalid in ["", "0", "-2", "+2", " 2", "2\n", "2x", "2.0", "2147483648"] {
            assert_eq!(parse_catalog_page(Some(invalid)), 1, "{invalid:?}");
        }
        assert_eq!(parse_catalog_page(None), 1);
        assert_eq!(parse_catalog_page(Some("002")), 2);
        assert_eq!(parse_catalog_page(Some("2147483647")), MAX_CATALOG_PAGE);
        assert_eq!(catalog_page_targets(1, true, false), (None, Some(2)));
        assert_eq!(catalog_page_targets(2, false, false), (Some(1), None));
        assert_eq!(catalog_page_targets(5, false, true), (Some(1), None));
        assert_eq!(catalog_page_targets(1, false, true), (None, None));
        assert_eq!(
            catalog_page_targets(MAX_CATALOG_PAGE, true, false),
            (Some(MAX_CATALOG_PAGE - 1), None)
        );
        assert_eq!(catalog_page_targets(0, true, false), (None, None));
    }

    #[test]
    fn catalog_numbered_pages_requires_a_consistent_owner_slice() {
        assert_eq!(
            catalog_numbered_pages(5, 12, 120, true, 12),
            Some(vec![
                Some(1),
                None,
                Some(4),
                Some(5),
                Some(6),
                None,
                Some(10)
            ])
        );
        assert_eq!(
            catalog_numbered_pages(3, 12, 25, false, 1),
            Some(vec![Some(1), Some(2), Some(3)])
        );
        assert_eq!(catalog_numbered_pages(3, 12, 25, true, 1), None);
        assert_eq!(catalog_numbered_pages(2, 12, 25, true, 1), None);
        assert_eq!(catalog_numbered_pages(4, 12, 25, false, 0), None);
        assert_eq!(catalog_numbered_pages(1, 0, 25, true, 12), None);
        assert_eq!(
            catalog_numbered_pages(1, 1, MAX_CATALOG_PAGE + 1, true, 1),
            None
        );
        assert_eq!(catalog_numbered_pages(1, 12, 0, true, 12), None);
    }

    #[test]
    fn catalog_list_retry_rebuilds_only_admitted_catalog_controls_and_page() {
        use crate::catalog_controls::build_catalog_list_input;

        let controls = build_catalog_list_input(
            Some(" winter boots ".into()),
            Some("AAAAAAAA-1111-4444-ABCD-111111111111".into()),
            Some("created_at".into()),
            Some("asc".into()),
            Some("color=blue;size=m".into()),
        )
        .with_currency_code(Some("eur".into()));
        for base in ["/ru/modules/products", "/modules/products"] {
            let expected = format!(
                "{base}?search=winter+boots&category_id=aaaaaaaa-1111-4444-abcd-111111111111&sort_by=created_at&sort_direction=asc&attribute_filters=color%3Dblue%3Bsize%3Dm&currency=EUR"
            );
            assert_eq!(
                catalog_list_retry_href(base, &controls, 4),
                format!("{expected}&page=4")
            );
            assert_eq!(catalog_list_retry_href(base, &controls, 1), expected);
            assert_eq!(
                catalog_list_retry_href(base, &controls, MAX_CATALOG_PAGE + 1),
                expected
            );
        }
        assert_eq!(
            catalog_list_retry_href("/modules/products", &CatalogListInput::default(), 1),
            "/modules/products"
        );
    }

    #[test]
    fn exact_tag_scope_is_preserved_by_catalog_actions_until_explicitly_removed() {
        let tag_id = uuid::Uuid::from_u128(7);
        let controls = CatalogListInput {
            search: Some("shoe".into()),
            tag_id: Some(tag_id),
            currency_code: Some("USD".into()),
            attribute_filters: vec!["color=red".into()],
            ..Default::default()
        };
        for base in ["/ru/modules/products", "/modules/products"] {
            assert_eq!(
                catalog_tag_href(base, tag_id),
                format!("{base}?tag_id={tag_id}")
            );
            assert_eq!(
                clear_catalog_tag_href(base, &controls),
                Some(format!(
                    "{base}?search=shoe&attribute_filters=color%3Dred&currency=USD"
                ))
            );
            assert_eq!(
                catalog_list_retry_href(base, &controls, 2),
                format!(
                    "{base}?search=shoe&tag_id={tag_id}&attribute_filters=color%3Dred&currency=USD&page=2"
                )
            );
            let reset = catalog_zero_match_reset_href(base, &controls, 0).unwrap();
            assert_eq!(reset, format!("{base}?tag_id={tag_id}&currency=USD"));
            assert!(
                applied_catalog_search(base, &controls)
                    .unwrap()
                    .clear_href
                    .contains(&format!("tag_id={tag_id}"))
            );
        }
    }

    #[test]
    fn zero_match_recovery_preserves_category_currency_and_valid_sort_only() {
        use crate::catalog_controls::build_catalog_list_input;

        let category = "aaaaaaaa-1111-4444-abcd-111111111111";
        let input = build_catalog_list_input(
            Some("boots".into()),
            Some(category.to_ascii_uppercase()),
            Some("created_at".into()),
            Some("asc".into()),
            Some("color=red".into()),
        )
        .with_currency_code(Some("eur".into()));

        for base in ["/ru/modules/products", "/modules/products"] {
            assert_eq!(
                catalog_zero_match_reset_href(base, &input, 0),
                Some(format!(
                    "{base}?category_id={category}&currency=EUR&sort_by=created_at&sort_direction=asc"
                ))
            );
            assert!(catalog_zero_match_reset_href(base, &input, 21).is_none());
        }
        let unconstrained = CatalogListInput {
            search: None,
            attribute_filters: Vec::new(),
            ..input.clone()
        };
        assert!(catalog_zero_match_reset_href("/modules/products", &unconstrained, 0).is_none());
        let facet_only = CatalogListInput {
            search: None,
            ..input
        };
        assert!(catalog_zero_match_reset_href("/modules/products", &facet_only, 0).is_some());

        let no_effective_filters = build_catalog_list_input(
            Some("  ".into()),
            None,
            Some("invalid".into()),
            None,
            Some("invalid".into()),
        );
        assert!(
            catalog_zero_match_reset_href("/modules/products", &no_effective_filters, 0).is_none()
        );
    }

    #[test]
    fn clear_applied_catalog_search_preserves_normalized_discovery_filters() {
        use crate::catalog_controls::build_catalog_list_input;

        let category = "aaaaaaaa-1111-4444-abcd-111111111111";
        let controls = build_catalog_list_input(
            Some("  Ботинки <&>  ".into()),
            Some(category.to_ascii_uppercase()),
            Some("created_at".into()),
            Some("asc".into()),
            Some("color=blue;size=m".into()),
        )
        .with_currency_code(Some("eur".into()));
        for base in ["/ru/modules/products", "/modules/products"] {
            let applied = applied_catalog_search(base, &controls).unwrap();
            assert_eq!(applied.query, "Ботинки <&>");
            assert_eq!(
                applied.clear_href,
                format!(
                    "{base}?category_id={category}&sort_by=created_at&sort_direction=asc&attribute_filters=color%3Dblue%3Bsize%3Dm&currency=EUR"
                )
            );
        }

        let blank = CatalogListInput {
            search: Some("  ".into()),
            ..controls.clone()
        };
        assert!(applied_catalog_search("/modules/products", &blank).is_none());
        let no_query = CatalogListInput {
            search: None,
            ..controls
        };
        assert!(applied_catalog_search("/modules/products", &no_query).is_none());
    }

    #[test]
    fn active_catalog_filters_remove_one_semantic_pair_and_keep_discovery_context() {
        let controls = CatalogListInput {
            search: Some("boots".into()),
            category_id: Some("AAAAAAAA-1111-4444-ABCD-111111111111".into()),
            tag_id: None,
            brand_id: None,
            min_price: None,
            max_price: None,
            probe_price_filter: false,
            per_page: None,
            sort_by: Some("created_at".into()),
            sort_direction: Some("asc".into()),
            attribute_filters: [
                " Color = red ",
                "color=red",
                "color=Red",
                "size=m",
                "stale=x",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            currency_code: Some("EUR".into()),
        };
        let red = crate::model::ProductCatalogFacetValue {
            value: "red".into(),
            label: "Красный".into(),
            count: 0,
        };
        let facet = ProductCatalogFacet {
            code: "color".into(),
            label: "Цвет".into(),
            value_type: "select".into(),
            is_localized: true,
            is_enumerable: true,
            is_truncated: false,
            total_products: 0,
            values: vec![red.clone()],
        };
        let options = [crate::model::ProductCatalogSearchOption {
            value: "size".into(),
            label: "Размер".into(),
        }];
        let base = "/ru/modules/products";
        let chips = active_catalog_attribute_filters(
            base,
            &controls,
            std::slice::from_ref(&facet),
            &options,
        );
        assert_eq!(chips.len(), 4);
        assert_eq!(
            (&*chips[0].code_label, &*chips[0].value_label),
            ("Цвет", "Красный")
        );
        assert_eq!(
            chips[0].remove_href,
            format!(
                "{base}?search=boots&category_id=aaaaaaaa-1111-4444-abcd-111111111111&sort_by=created_at&sort_direction=asc&attribute_filters=color%3DRed%3Bsize%3Dm%3Bstale%3Dx&currency=EUR"
            )
        );
        assert_eq!(
            (&*chips[1].code_label, &*chips[1].value_label),
            ("Цвет", "Red")
        );
        assert_eq!(
            (&*chips[2].code_label, &*chips[2].value_label),
            ("Размер", "m")
        );
        assert_eq!(
            (&*chips[3].code_label, &*chips[3].value_label),
            ("stale", "x")
        );
        let ambiguous_values = ProductCatalogFacet {
            values: vec![red.clone(), red],
            ..facet.clone()
        };
        assert_eq!(
            active_catalog_attribute_filters(base, &controls, &[ambiguous_values], &options)[0]
                .value_label,
            "red"
        );
        assert_eq!(
            active_catalog_attribute_filters(base, &controls, &[facet.clone(), facet], &options)[0]
                .code_label,
            "Color"
        );
    }

    #[test]
    fn catalogue_view_links_keep_discovery_and_page_without_buying_state() {
        let route = UiRouteContext {
            query: [
                ("view".into(), "bogus".into()),
                ("search".into(), "boots".into()),
                ("min_price".into(), "1.25".into()),
                ("currency".into(), "EUR".into()),
                ("page".into(), "3".into()),
                ("cart_id".into(), "private".into()),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let base = "/ru/modules/products";
        assert!(!catalog_list_view(&route));
        assert_eq!(
            catalog_view_href(&route, base, true),
            format!("{base}?currency=EUR&min_price=1.25&page=3&search=boots&view=list")
        );
        assert_eq!(
            catalog_view_href(&route, base, false),
            format!("{base}?currency=EUR&min_price=1.25&page=3&search=boots")
        );
    }

    #[test]
    fn clearing_applied_price_keeps_catalog_scope_and_explicit_currency() {
        let mut controls = crate::catalog_controls::build_catalog_list_input(
            Some("boots".into()),
            Some("aaaaaaaa-1111-4444-abcd-111111111111".into()),
            Some("created_at".into()),
            Some("asc".into()),
            Some("color=blue".into()),
        )
        .with_currency_code(Some("eur".into()));
        controls.min_price = Some("0".into());
        controls.max_price = Some("100.00100".into());
        controls.per_page = Some(24);
        controls.tag_id = Some(uuid::Uuid::from_u128(1));
        controls.brand_id = Some(uuid::Uuid::from_u128(2));
        let base =
            "/ru/modules/products?brand_search=acme&view=list&page=3&min_price=1&max_price=10";
        let cleared = clear_catalog_price_href(base, &controls);
        let (_, query) = cleared.split_once('?').unwrap();
        let fields = rustok_ui_core::decode_single_value_ui_query(query).unwrap();
        let expected = [
            ("search", "boots"),
            ("category_id", "aaaaaaaa-1111-4444-abcd-111111111111"),
            ("sort_by", "created_at"),
            ("sort_direction", "asc"),
            ("attribute_filters", "color=blue"),
            ("currency", "EUR"),
            ("per_page", "24"),
            ("brand_search", "acme"),
            ("view", "list"),
            ("tag_id", "00000000-0000-0000-0000-000000000001"),
            ("brand_id", "00000000-0000-0000-0000-000000000002"),
        ];
        assert_eq!(fields.len(), expected.len());
        for (key, value) in expected {
            assert_eq!(fields.get(key).map(String::as_str), Some(value));
        }
    }

    #[test]
    fn compact_facets_keep_selected_buckets_visible_without_repeating_them() {
        let values = (0..10)
            .map(|index| CatalogFacetValueViewModel {
                value: index.to_string(),
                label: index.to_string(),
                count_label: "2".to_owned(),
                selected: index == 8,
                marker: String::new(),
                href: String::new(),
            })
            .collect::<Vec<_>>();
        let keys = |values: Vec<CatalogFacetValueViewModel>| {
            values
                .into_iter()
                .map(|value| value.value)
                .collect::<Vec<_>>()
        };
        let (visible, remaining) = split_catalog_facet_values(values.clone(), true);
        assert_eq!(keys(visible), ["0", "1", "2", "3", "4", "5", "8"]);
        assert_eq!(keys(remaining), ["6", "7", "9"]);
        let (visible, remaining) = split_catalog_facet_values(values.clone(), false);
        assert_eq!(visible, values);
        assert!(remaining.is_empty());
    }

    #[test]
    fn catalog_size_is_exact_and_a_size_change_drops_page_only() {
        for invalid in [
            None,
            Some("12"),
            Some("0"),
            Some("24,48"),
            Some(" 24"),
            Some("024"),
            Some("49"),
        ] {
            assert_eq!(catalog_page_size(invalid), None);
        }
        assert_eq!(catalog_page_size(Some("24")), Some(24));
        assert_eq!(catalog_page_size(Some("48")), Some(48));
        let route = UiRouteContext {
            query: [
                ("per_page".into(), "48".into()),
                ("page".into(), "3".into()),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let base = "/en/modules/products";
        let mut controls = crate::catalog_controls::build_catalog_list_input(
            Some("boots".into()),
            None,
            None,
            None,
            None,
        );
        controls.per_page = catalog_page_size(route.query_value("per_page"));
        let mut fields = catalog_navigation_fields(&route, &controls);
        let mut card_fields = fields.clone();
        card_fields.push(catalog_navigation_page(3));
        assert_eq!(
            apply_ui_query_pairs("/en/modules/products?product_id=verified", &card_fields),
            format!("{base}?product_id=verified&search=boots&per_page=48&page=3")
        );
        let choice = catalog_page_size_field(Some(CATALOG_PER_PAGE));
        fields.push(choice);
        assert_eq!(
            apply_ui_query_pairs(base, &fields),
            format!("{base}?search=boots")
        );
        assert_eq!(
            catalog_view_href(&route, base, true),
            format!("{base}?page=3&per_page=48&view=list")
        );
        assert_eq!(
            catalog_list_retry_href(base, &controls, 3),
            format!("{base}?search=boots&per_page=48&page=3")
        );
    }

    #[test]
    fn catalog_card_and_return_keep_only_normalized_discovery() {
        let route = UiRouteContext {
            query: [
                ("product_id".into(), "other".into()),
                ("variant_id".into(), "private-sku".into()),
                ("quantity".into(), "12".into()),
                ("seller_id".into(), "private-seller".into()),
                ("cart_id".into(), "private-cart".into()),
                ("price_list_id".into(), "private-price-list".into()),
                ("view".into(), "list".into()),
                ("brand_search".into(), "  North & Co  ".into()),
                ("min_price".into(), "2,25".into()),
                ("max_price".into(), "9".into()),
                ("page".into(), "003".into()),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let controls = crate::catalog_controls::build_catalog_list_input(
            Some(" hiking boots ".into()),
            None,
            Some("created_at".into()),
            Some("asc".into()),
            Some("color=red".into()),
        )
        .with_currency_code(Some("eur".into()));
        let mut fields = catalog_navigation_fields(&route, &controls);
        fields.push(catalog_navigation_page(parse_catalog_page(
            route.query_value("page"),
        )));
        let card = apply_ui_query_pairs("/ru/modules/products?product_id=verified", &fields);
        let back = apply_ui_query_pairs("/ru/modules/products#product-results", &fields);
        let expected = "search=hiking+boots&min_price=2.25&max_price=9&sort_by=created_at&sort_direction=asc&attribute_filters=color%3Dred&currency=EUR&brand_search=North+%26+Co&view=list&page=3";
        assert_eq!(
            card,
            format!("/ru/modules/products?product_id=verified&{expected}")
        );
        assert_eq!(
            back,
            format!("/ru/modules/products?{expected}#product-results")
        );
        assert_eq!(catalog_navigation_page(1), ("page", None));
    }

    #[test]
    fn catalog_page_links_change_only_page_and_keep_cart_and_filters() {
        let route = UiRouteContext {
            query: [
                ("page".into(), "3".into()),
                ("cart_id".into(), "cart".into()),
                ("attribute_filters".into(), "color=blue".into()),
                ("quantity".into(), "".into()),
            ]
            .into_iter()
            .collect(),
            ..UiRouteContext::default()
        };
        let base = "/en/modules/products";
        assert_eq!(
            catalog_page_href(&route, base, 2),
            "/en/modules/products?attribute_filters=color%3Dblue&cart_id=cart&page=2&quantity="
        );
        assert_eq!(
            catalog_page_href(&route, base, 1),
            "/en/modules/products?attribute_filters=color%3Dblue&cart_id=cart&quantity="
        );
    }

    fn catalog_controls_with_attribute_filters(filters: &[&str]) -> CatalogListInput {
        CatalogListInput {
            search: Some("bag".to_string()),
            category_id: Some("category-1".to_string()),
            tag_id: None,
            brand_id: None,
            min_price: None,
            max_price: None,
            probe_price_filter: false,
            per_page: None,
            sort_by: Some("created_at".to_string()),
            sort_direction: Some("asc".to_string()),
            attribute_filters: filters.iter().map(|value| (*value).to_string()).collect(),
            currency_code: Some("USD".to_string()),
        }
    }

    #[test]
    fn facet_codes_follow_search_options_without_blanks_and_duplicates() {
        let options = ProductCatalogSearchOptions {
            category_options: Vec::new(),
            attribute_options: vec![
                crate::model::ProductCatalogSearchOption {
                    value: "color".to_string(),
                    label: "Color".to_string(),
                },
                crate::model::ProductCatalogSearchOption {
                    value: " COLOR ".to_string(),
                    label: "Color again".to_string(),
                },
                crate::model::ProductCatalogSearchOption {
                    value: "   ".to_string(),
                    label: "Blank".to_string(),
                },
                crate::model::ProductCatalogSearchOption {
                    value: "x".repeat(129),
                    label: "Invalid code".to_string(),
                },
                crate::model::ProductCatalogSearchOption {
                    value: "size".to_string(),
                    label: "Size".to_string(),
                },
            ],
        };

        assert_eq!(build_catalog_facet_codes(&options), vec!["color", "size"]);
    }

    #[test]
    fn facet_codes_respect_the_owner_limit() {
        let options = ProductCatalogSearchOptions {
            category_options: Vec::new(),
            attribute_options: (0..12)
                .map(|index| crate::model::ProductCatalogSearchOption {
                    value: format!("attribute_{index}"),
                    label: format!("Attribute {index}"),
                })
                .collect(),
        };
        let codes = build_catalog_facet_codes(&options);
        assert_eq!(codes.len(), MAX_PRODUCT_CATALOG_FACET_CODES);
        assert_eq!(codes.last().map(String::as_str), Some("attribute_7"));
    }

    #[test]
    fn facet_toggle_query_flips_one_selection_and_keeps_the_rest() {
        let controls = catalog_controls_with_attribute_filters(&["color=red", "size=m"]);
        let href = build_catalog_facet_toggle_query("/products", &controls, "color", "red");
        assert_eq!(
            href,
            "/products?search=bag&category_id=category-1&sort_by=created_at&sort_direction=asc&attribute_filters=size%3Dm&currency=USD"
        );

        let href = build_catalog_facet_toggle_query("/products", &controls, "color", "blue");
        assert_eq!(
            href,
            "/products?search=bag&category_id=category-1&sort_by=created_at&sort_direction=asc&attribute_filters=color%3Dred%3Bsize%3Dm%3Bcolor%3Dblue&currency=USD"
        );
    }

    #[test]
    fn facet_clear_queries_drop_selections_without_touching_other_controls() {
        let controls = catalog_controls_with_attribute_filters(&["color=red", "size=m"]);
        assert_eq!(
            build_catalog_facet_clear_query("/products", &controls),
            "/products?search=bag&category_id=category-1&sort_by=created_at&sort_direction=asc&currency=USD"
        );
        let href = build_catalog_facet_clear_code_query("/products", &controls, "size");
        assert!(href.contains("attribute_filters=color%3Dred"));
        assert!(!href.contains("size"));
    }

    #[test]
    fn facet_view_model_marks_selection_counts_and_unbounded_domains() {
        let facets = vec![
            ProductCatalogFacet {
                code: "color".to_string(),
                label: "Color".to_string(),
                value_type: "select".to_string(),
                is_localized: true,
                is_enumerable: true,
                is_truncated: true,
                total_products: 12,
                values: vec![crate::model::ProductCatalogFacetValue {
                    value: "red".to_string(),
                    label: "Red".to_string(),
                    count: 7,
                }],
            },
            ProductCatalogFacet {
                code: "weight".to_string(),
                label: "Weight".to_string(),
                value_type: "decimal".to_string(),
                is_localized: false,
                is_enumerable: false,
                is_truncated: false,
                total_products: 3,
                values: Vec::new(),
            },
        ];
        let controls = catalog_controls_with_attribute_filters(&["color=red", "size=m"]);
        let view_model = build_catalog_facet_filters_view_model(
            "/products",
            facets.as_slice(),
            &controls,
            crate::catalog_controls::build_catalog_facet_labels(Some("en")),
        );

        assert!(!view_model.show_empty_state);
        assert_eq!(view_model.facets.len(), 2);
        let color = view_model.facets.first().expect("color facet");
        assert_eq!(color.label, "Color");
        assert!(color.is_truncated);
        assert!(color.truncated_hint.is_some());
        let red = color.values.first().expect("red bucket");
        assert!(red.selected);
        assert_eq!(red.count_label, "(7)");
        assert!(red.href.contains("attribute_filters="));
        let weight = view_model.facets.get(1).expect("weight facet");
        assert!(!weight.is_enumerable);
        assert!(weight.unbounded_hint.is_some());
        assert!(weight.values.is_empty());
        assert!(view_model.clear_href.is_some());
    }

    #[test]
    fn facet_view_model_stays_empty_and_clears_nothing_without_selection() {
        let controls = CatalogListInput::default();
        let view_model = build_catalog_facet_filters_view_model(
            "/products",
            &[],
            &controls,
            crate::catalog_controls::build_catalog_facet_labels(None),
        );
        assert!(view_model.show_empty_state);
        assert!(view_model.clear_href.is_none());
        assert!(view_model.facets.is_empty());
    }

    #[test]
    fn route_input_parses_quantity_without_ui_runtime() {
        let input = build_route_input(
            None,
            Some("boot".to_string()),
            Some("en".to_string()),
            Some("USD".to_string()),
            None,
            None,
            None,
            None,
            Some(" 3 ".to_string()),
        )
        .expect("valid price context");

        assert_eq!(input.handle.as_deref(), Some("boot"));
        assert_eq!(input.quantity, Some(3));
        assert!(
            build_route_input(
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some("bad".into())
            )
            .is_err()
        );
        assert!(
            build_route_input(
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(String::new())
            )
            .is_err()
        );

        let request = build_fetch_request(&input);
        assert_eq!(request.selected_handle.as_deref(), Some("boot"));
        assert_eq!(request.locale.as_deref(), Some("en"));
        assert_eq!(request.currency_code.as_deref(), Some("USD"));
        assert_eq!(request.quantity, Some(3));
    }

    #[test]
    fn storefront_route_segment_fallback_is_core_owned() {
        assert_eq!(resolve_route_segment(Some("catalog")), "catalog");
        assert_eq!(resolve_route_segment(Some(" products ")), "products");
        assert_eq!(resolve_route_segment(Some("   ")), DEFAULT_ROUTE_SEGMENT);
        assert_eq!(resolve_route_segment(None), DEFAULT_ROUTE_SEGMENT);
    }

    #[test]
    fn storefront_shell_view_model_is_built_without_ui_runtime() {
        let view_model = build_shell_view_model(Some("en"));

        assert_eq!(view_model.badge, "product");
        assert_eq!(
            view_model.title,
            "Published catalog from the product module"
        );
        assert_eq!(
            view_model.subtitle,
            "Published products with sparse SKU selection and authoritative price observations through the selected native or GraphQL transport."
        );
        assert_eq!(
            view_model.load_error,
            "Failed to load storefront product data"
        );
    }

    #[test]
    fn pricing_scope_and_seller_labels_are_stable() {
        assert_eq!(
            format_pricing_scope(Some("en"), Some("list-1"), Some("web"), Some("channel-1")),
            Some("price list list-1 | channel web (channel-1)".to_string()),
        );
        assert_eq!(format_pricing_scope(Some("en"), None, None, None), None);
        assert_eq!(
            format_seller_boundary(Some("en"), Some(" seller-1 ")),
            "seller id: seller-1".to_string(),
        );
        assert_eq!(
            format_seller_boundary(Some("en"), Some("  ")),
            "seller id: unassigned".to_string(),
        );
    }

    #[test]
    fn catalog_rail_labels_are_built_without_ui_runtime() {
        let labels = build_product_catalog_rail_labels(Some("en"));

        assert_eq!(labels.title, "Published products");
        assert_eq!(labels.total_template, "{count} total");
        assert_eq!(
            labels.empty_message,
            "No published products are available yet."
        );
        assert_eq!(labels.open_label, "Open");
        assert_eq!(labels.catalog_fallback_label, "catalog");
        assert_eq!(labels.vendor_fallback_label, "Independent label");
        assert_eq!(labels.price_from_template, "from {value}");
        assert_eq!(labels.price_missing_label, "Price on request");
        assert_eq!(labels.image_alt_fallback, "Product image: ");
    }

    #[test]
    fn catalog_rail_view_model_is_built_without_ui_runtime() {
        let item = crate::model::ProductListItem {
            id: uuid::Uuid::from_u128(1).to_string(),
            status: "published".to_string(),
            seller_id: Some("seller-1".to_string()),
            vendor: None,
            product_type: None,
            tags: vec!["featured".to_string()],
            title: "Trail boot".to_string(),
            handle: "trail-boot".to_string(),
            primary_image: Some(crate::model::ProductImage {
                id: None,
                media_id: "00000000-0000-0000-0000-000000000001".to_string(),
                url: "/api/v1/media/00000000-0000-0000-0000-000000000001".to_string(),
                alt_text: Some("Trail boot side view".to_string()),
                position: 0,
            }),
            price_from: Some(crate::model::ProductListPrice {
                currency_code: "USD".to_string(),
                amount: "129.00".to_string(),
                compare_at_amount: Some("159.00".to_string()),
                on_sale: true,
            }),
            published_at: None,
            created_at: "2026-05-29T00:00:00Z".to_string(),
        };

        let product_id = uuid::Uuid::from_u128(1);
        let other_id = uuid::Uuid::from_u128(2);
        let mut other = item.clone();
        other.id = other_id.to_string();
        let route =
            build_route_input(None, None, None, None, None, None, None, None, None).unwrap();
        let mut request = build_fetch_request(&route);
        assert_eq!(
            resolve_catalog_preview_selector(&request, Some(&item)).unwrap(),
            Some(CatalogPreviewSelector::ProductId(product_id))
        );
        request.product_id = Some(other_id);
        request.selected_handle = Some(item.handle.clone());
        assert_eq!(
            resolve_catalog_preview_selector(&request, Some(&item)).unwrap(),
            Some(CatalogPreviewSelector::ProductId(other_id))
        );

        let view_model = build_catalog_rail_view_model(
            "/products",
            &[item, other],
            3,
            Some("en"),
            ProductCatalogRailLabels {
                title: "Published products".to_string(),
                total_template: "{count} total".to_string(),
                empty_message: "No products".to_string(),
                open_label: "Open".to_string(),
                catalog_fallback_label: "catalog".to_string(),
                vendor_fallback_label: "Independent label".to_string(),
                price_from_template: "from {value}".to_string(),
                price_missing_label: "Price on request".to_string(),
                image_alt_fallback: "Product image: ".to_string(),
            },
        );

        assert_eq!(view_model.title, "Published products");
        assert_eq!(view_model.total_label, "3 total");
        assert_eq!(view_model.open_label, "Open");
        assert!(!view_model.show_empty_state);
        assert_eq!(view_model.items.len(), 2);
        assert_eq!(
            view_model.items[1].href,
            format!("/products?product_id={other_id}")
        );
        let item = &view_model.items[0];
        assert_eq!(item.product_type, "catalog");
        assert_eq!(item.title, "Trail boot");
        assert_eq!(item.vendor, "Independent label");
        assert_eq!(item.seller_boundary, "seller id: seller-1");
        assert_eq!(item.published_at, "2026-05-29T00:00:00Z");
        assert_eq!(item.href, format!("/products?product_id={product_id}"));
        assert_eq!(
            item.image_url.as_deref(),
            Some("/api/v1/media/00000000-0000-0000-0000-000000000001")
        );
        assert_eq!(item.image_alt, "Trail boot side view");
        assert_eq!(item.price_label.as_deref(), Some("from 129.00 USD"));
        assert_eq!(item.compare_at_price_label.as_deref(), Some("159.00 USD"));
        assert!(item.on_sale);
    }

    #[test]
    fn catalog_rail_item_without_media_or_price_hides_both_slots() {
        let item = crate::model::ProductListItem {
            id: "product-2".to_string(),
            status: "published".to_string(),
            seller_id: None,
            vendor: None,
            product_type: None,
            tags: Vec::new(),
            title: "Untitled draft".to_string(),
            handle: "untitled-draft".to_string(),
            primary_image: None,
            price_from: None,
            published_at: None,
            created_at: "2026-05-29T00:00:00Z".to_string(),
        };

        let view_model = build_catalog_rail_view_model(
            "/products",
            &[item],
            1,
            Some("en"),
            ProductCatalogRailLabels {
                title: "Published products".to_string(),
                total_template: "{count} total".to_string(),
                empty_message: "No products".to_string(),
                open_label: "Open".to_string(),
                catalog_fallback_label: "catalog".to_string(),
                vendor_fallback_label: "Independent label".to_string(),
                price_from_template: "from {value}".to_string(),
                price_missing_label: "Price on request".to_string(),
                image_alt_fallback: "Product image: ".to_string(),
            },
        );

        let item = &view_model.items[0];
        assert!(item.image_url.is_none());
        assert_eq!(item.image_alt, "Product image: Untitled draft");
        assert!(item.price_label.is_none());
        assert!(!item.on_sale);
    }

    #[test]
    fn catalog_rail_empty_state_policy_is_built_without_ui_runtime() {
        let view_model = build_catalog_rail_view_model(
            "/products",
            &[],
            0,
            Some("en"),
            ProductCatalogRailLabels {
                title: "Published products".to_string(),
                total_template: "{count} total".to_string(),
                empty_message: "No products".to_string(),
                open_label: "Open".to_string(),
                catalog_fallback_label: "catalog".to_string(),
                vendor_fallback_label: "Independent label".to_string(),
                price_from_template: "from {value}".to_string(),
                price_missing_label: "Price on request".to_string(),
                image_alt_fallback: "Product image: ".to_string(),
            },
        );

        assert!(view_model.show_empty_state);
        assert_eq!(view_model.empty_message, "No products");
        assert!(view_model.items.is_empty());
    }

    #[test]
    fn selected_product_view_model_is_built_without_ui_runtime() {
        let mut product = ProductDetail {
            primary_brand_name: None,
            primary_brand_id: None,
            primary_category_id: None,
            catalog_tags: Vec::new(),
            same_brand: Vec::new(),
            related_products: Vec::new(),
            accessories: Vec::new(),
            // Attributes are owner-formatted; the view model only phrases the boolean pair.
            id: "product-1".to_string(),
            status: "published".to_string(),
            seller_id: Some("seller-1".to_string()),
            vendor: Some("Acme".to_string()),
            product_type: Some("Boots".to_string()),
            tags: [" Featured ", " ", "outdoor", "featured", "FEATURED"]
                .map(str::to_owned)
                .to_vec(),
            published_at: Some("2026-05-29T00:00:00Z".to_string()),
            images: vec![
                ProductImage {
                    id: None,
                    media_id: "8b5d3d0e-6f4f-4d63-9d80-1f2c3a4b5c6d".to_string(),
                    url: "/api/v1/media/8b5d3d0e-6f4f-4d63-9d80-1f2c3a4b5c6d".to_string(),
                    alt_text: Some("Trail boot side view".to_string()),
                    position: 0,
                },
                ProductImage {
                    id: None,
                    media_id: "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d".to_string(),
                    url: "/api/v1/media/1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d".to_string(),
                    alt_text: None,
                    position: 1,
                },
            ],
            translations: vec![ProductTranslation {
                locale: "en".to_string(),
                title: "Trail boot".to_string(),
                handle: "trail-boot".to_string(),
                description: Some("Ready for mud".to_string()),
            }],
            variant_axes: Vec::new(),
            variants: vec![ProductVariant {
                image_id: None,
                id: "variant-1".to_string(),
                title: "Default".to_string(),
                sku: Some("BOOT-1".to_string()),
                inventory_quantity: 7,
                inventory_policy: "deny".into(),
                combination_identity: None,
                axis_values: Vec::new(),
                in_stock: true,
                prices: vec![ProductPrice {
                    currency_code: "USD".to_string(),
                    amount: "25.00".to_string(),
                    compare_at_amount: Some("30.00".to_string()),
                    on_sale: true,
                }],
            }],
            attributes: vec![
                ProductAttribute {
                    code: "material".to_string(),
                    label: "Материал".to_string(),
                    value_type: "multiselect".to_string(),
                    is_localized: false,
                    values: vec![
                        ProductAttributeValue {
                            text: "Leather".to_string(),
                        },
                        ProductAttributeValue {
                            text: "Rubber".to_string(),
                        },
                    ],
                },
                ProductAttribute {
                    code: "waterproof".to_string(),
                    label: "Waterproof".to_string(),
                    value_type: "boolean".to_string(),
                    is_localized: false,
                    values: vec![ProductAttributeValue {
                        text: "true".to_string(),
                    }],
                },
            ],
        };
        let view_model = build_selected_product_view_model(&product, Some("en"));

        assert_eq!(view_model.vendor.as_deref(), Some("Acme"));
        assert_eq!(view_model.gallery.len(), 2);
        assert_eq!(
            view_model.gallery[0].url,
            "/api/v1/media/8b5d3d0e-6f4f-4d63-9d80-1f2c3a4b5c6d"
        );
        assert_eq!(
            view_model.gallery[0].alt_text,
            "Trail boot side view".to_string()
        );
        assert_eq!(
            view_model.gallery[0].enlarge_href.as_deref(),
            Some(view_model.gallery[0].url.as_str())
        );
        assert!(view_model.gallery[0].is_primary);
        assert!(!view_model.gallery[1].is_primary);
        assert_eq!(view_model.gallery[1].alt_text, "Trail boot 2".to_string());
        assert_eq!(view_model.title, "Trail boot");
        assert_eq!(
            view_model
                .tags
                .iter()
                .map(|tag| tag.name.as_str())
                .collect::<Vec<_>>(),
            ["Featured", "outdoor"]
        );
        assert!(view_model.tags.iter().all(|tag| tag.tag_id.is_none()));
        let featured = uuid::Uuid::from_u128(7);
        let outdoor = uuid::Uuid::from_u128(8);
        product.catalog_tags = vec![
            crate::model::CatalogProductTag {
                id: featured.to_string(),
                name: "FEATURED".into(),
            },
            crate::model::CatalogProductTag {
                id: outdoor.to_string(),
                name: "outdoor".into(),
            },
            crate::model::CatalogProductTag {
                id: outdoor.to_string(),
                name: "aliased".into(),
            },
        ];
        let tagged = build_selected_product_view_model(&product, Some("en"));
        assert_eq!(tagged.tags[0].tag_id, Some(featured));
        assert_eq!(tagged.tags[1].tag_id, None);

        assert_eq!(view_model.description.as_deref(), Some("Ready for mud"));
        assert_eq!(view_model.attributes_label, "Specifications");
        assert_eq!(view_model.attributes.len(), 2);
        assert_eq!(view_model.attributes[0].code, "material");
        assert_eq!(view_model.attributes[0].label, "Материал");
        assert_eq!(
            view_model.attributes[0].values,
            vec!["Leather".to_string(), "Rubber".to_string()],
        );
        // The owner sends the boolean vocabulary; the view model phrases it per locale.
        assert_eq!(
            view_model.attributes[1].values,
            vec!["Yes".to_string()],
            "boolean values must be localized for the storefront",
        );

        // A missing Media response must not shift the radio for a usable SKU photo.
        product.images[1].id = Some("assigned-photo".into());
        product.variants[0].image_id = Some("assigned-photo".into());
        product.images.insert(
            0,
            ProductImage {
                id: Some("unavailable-photo".into()),
                media_id: "unavailable".into(),
                url: String::new(),
                alt_text: None,
                position: 0,
            },
        );
        assert_eq!(variant_gallery_index(&product, product.variants.first()), 1);
        assert_eq!(
            build_selected_product_view_model(&product, Some("en"))
                .gallery
                .len(),
            2
        );

        product.images[2].url.clear();
        assert_eq!(variant_gallery_index(&product, product.variants.first()), 0);
    }

    #[test]
    fn storefront_attributes_are_dropped_when_the_owner_sent_none() {
        let mut product = ProductDetail {
            primary_brand_name: None,
            primary_brand_id: None,
            primary_category_id: None,
            catalog_tags: Vec::new(),
            same_brand: Vec::new(),
            related_products: Vec::new(),
            accessories: Vec::new(),
            id: "product-2".to_string(),
            status: "published".to_string(),
            seller_id: None,
            vendor: None,
            product_type: None,
            tags: Vec::new(),
            published_at: None,
            images: Vec::new(),
            translations: Vec::new(),
            variant_axes: Vec::new(),
            variants: Vec::new(),
            attributes: Vec::new(),
        };
        let view_model = build_selected_product_view_model(&product, Some("ru"));
        assert!(view_model.attributes.is_empty());
        assert!(view_model.description.is_none());

        // A hidden definition never reaches the contract, but a boolean the owner did send is
        // phrased in the requested locale.
        product.attributes = vec![ProductAttribute {
            code: "waterproof".to_string(),
            label: " ".to_string(),
            value_type: "boolean".to_string(),
            is_localized: false,
            values: vec![
                ProductAttributeValue {
                    text: "false".to_string(),
                },
                ProductAttributeValue {
                    text: "true".to_string(),
                },
                ProductAttributeValue { text: " ".into() },
            ],
        }];
        let view_model = build_selected_product_view_model(&product, Some("ru"));
        assert_eq!(view_model.attributes_label, "Характеристики");
        assert_eq!(view_model.attributes[0].label, "waterproof");
        assert_eq!(
            view_model.attributes[0].values,
            vec!["Нет".to_string(), "Да".to_string()],
        );
    }

    #[test]
    fn selected_product_empty_view_model_is_built_without_ui_runtime() {
        let view_model = build_selected_product_empty_view_model(Some("en"));

        assert_eq!(view_model.title, "No published product selected");
        assert_eq!(
            view_model.body,
            "Publish a product from the product admin package or open one with `?handle=`."
        );
    }
    #[test]
    fn transport_error_dom_evidence_is_built_without_ui_runtime() {
        let evidence = build_transport_error_dom_evidence(
            "Failed to load storefront product data",
            "graphql",
            true,
            Some("server function unavailable"),
            Some("network unavailable"),
            "product transport fallback failed: native_server=server function unavailable; graphql=network unavailable",
        );

        assert_eq!(evidence.failed_path, "graphql");
        assert_eq!(evidence.fallback_attempted, "true");
        assert_eq!(evidence.native_error, "server function unavailable");
        assert_eq!(evidence.graphql_error, "network unavailable");
        assert_eq!(
            evidence.message,
            "Failed to load storefront product data: product transport fallback failed: native_server=server function unavailable; graphql=network unavailable"
        );
    }
    #[test]
    fn gallery_links_only_allow_root_relative_or_web_sources() {
        for source in [
            "/api/media/example",
            "https://cdn.example/image.webp",
            "http://localhost/photo",
        ] {
            assert_eq!(gallery_enlarge_href(source).as_deref(), Some(source));
        }
        for source in [
            "",
            "//external.example/image",
            "javascript:alert(1)",
            "https://",
            "data:image/png;base64,abc",
        ] {
            assert_eq!(gallery_enlarge_href(source), None);
        }
    }
}

#[cfg(test)]
mod arrival_category_link_tests {
    use super::*;

    #[test]
    fn verifies_one_localized_category_and_links_without_arrivals_sort() {
        let id = "aaaaaaaa-1111-4444-abcd-111111111111";
        let category = ProductCatalogCategoryOption {
            value: id.to_owned(),
            label: "Родитель / Одежда".to_owned(),
            name: "Одежда".to_owned(),
            parent_id: None,
            image_url: None,
        };
        for base in ["/ru/modules/products", "/modules/products"] {
            let link =
                shop_arrivals_category_link(base, id, std::slice::from_ref(&category)).unwrap();
            assert_eq!(link.label, "Одежда");
            assert_eq!(link.href, format!("{base}?category_id={id}"));
            assert!(shop_arrivals_category_link(base, id, &[]).is_none());
            assert!(
                shop_arrivals_category_link(base, "invalid", std::slice::from_ref(&category))
                    .is_none()
            );
            let parent_id = "bbbbbbbb-1111-4444-abcd-111111111111";
            let orphan = ProductCatalogCategoryOption {
                parent_id: Some(parent_id.into()),
                ..category.clone()
            };
            let cycle = ProductCatalogCategoryOption {
                value: parent_id.into(),
                parent_id: Some(id.into()),
                ..category.clone()
            };
            assert!(shop_arrivals_category_link(base, id, std::slice::from_ref(&orphan)).is_none());
            assert!(shop_arrivals_category_link(base, id, &[orphan, cycle]).is_none());
            let blank = ProductCatalogCategoryOption {
                label: " ".into(),
                name: " ".into(),
                ..category.clone()
            };
            assert!(shop_arrivals_category_link(base, id, &[blank]).is_none());
            assert!(
                shop_arrivals_category_link(base, id, &[category.clone(), category.clone()])
                    .is_none()
            );
        }
    }
}
