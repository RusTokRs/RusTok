#![allow(clippy::too_many_arguments)]

use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};

#[cfg(feature = "ssr")]
use crate::core::pricing_quote_matches_request;

use crate::model::{ProductCatalogSearchOptions, ProductDetail, ProductPricingDetail};
#[cfg(feature = "ssr")]
use crate::model::{
    ProductEffectivePrice, ProductImage, ProductPrice, ProductPricingVariant, ProductTranslation,
    ProductVariant,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ApiError {
    Graphql(String),
    ServerFn(String),
}

impl Display for ApiError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Graphql(error) => write!(f, "{error}"),
            Self::ServerFn(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ServerFnError> for ApiError {
    fn from(_value: ServerFnError) -> Self {
        // Owner handlers log a correlated public envelope; browser/network/framework diagnostics
        // are not a public Product payload and must not enter SSR evidence attributes.
        Self::ServerFn("Product storefront request could not be completed".into())
    }
}

#[cfg(feature = "ssr")]
fn map_product_internal_error() -> ServerFnError {
    let public = rustok_product::ProductPublicError::internal();
    tracing::error!(owner = "rustok_product.storefront", owner_operation = "storefront_native_read",
        boundary = "product_storefront_native_server", code = public.code,
        correlation_id = %public.correlation_id, "product storefront read could not be established");
    ServerFnError::new(public.to_string())
}

/// A rejected trusted context is not an absent optional channel. Never widen a read on rejection.
#[cfg(feature = "ssr")]
pub(super) async fn require_request_context(
    operation: &'static str,
    boundary: &'static str,
) -> Result<rustok_api::RequestContext, ServerFnError> {
    leptos_axum::extract::<rustok_api::RequestContext>()
        .await
        .map_err(|_| {
            let public = rustok_product::ProductPublicError::internal();
            tracing::error!(
                owner = "rustok_product.storefront",
                owner_operation = operation,
                boundary,
                code = "product.storefront_request_context_unavailable",
                public_code = public.code,
                correlation_id = %public.correlation_id,
                request_context_rejected = true,
                "product storefront trusted request context extraction failed"
            );
            ServerFnError::new(public.to_string())
        })
}

pub async fn fetch_product_detail(
    product_id: Option<uuid::Uuid>,
    handle: Option<String>,
    locale: Option<String>,
    currency_code: Option<String>,
    omit_same_brand: bool,
    include_primary_brand: bool,
) -> Result<Option<ProductDetail>, ApiError> {
    storefront_product_detail_native(
        product_id,
        handle,
        locale,
        currency_code,
        omit_same_brand,
        Some(include_primary_brand),
    )
    .await
    .map_err(ApiError::from)
}

pub async fn fetch_buyer_quote(
    request: crate::core::buyer::BuyerQuoteRequest,
) -> Result<ProductPricingDetail, ApiError> {
    storefront_buyer_quote_native(request)
        .await
        .map_err(ApiError::from)
}

pub async fn fetch_catalog_search_options(
    locale: String,
) -> Result<ProductCatalogSearchOptions, ApiError> {
    storefront_catalog_search_options_native(locale, None)
        .await
        .map_err(ApiError::from)
}

pub(super) async fn fetch_shop_categories(
    locale: String,
) -> Result<Vec<crate::model::ProductCatalogCategoryOption>, ApiError> {
    storefront_catalog_search_options_native(locale, Some(true))
        .await
        .map(|options| options.category_options)
        .map_err(ApiError::from)
}

#[cfg(feature = "ssr")]
fn map_product_attributes(
    attributes: Vec<rustok_product::dto::StorefrontProductAttributeResponse>,
) -> Vec<crate::model::ProductAttribute> {
    attributes
        .into_iter()
        .map(|attribute| crate::model::ProductAttribute {
            code: attribute.code,
            label: attribute.label,
            value_type: attribute.value_type,
            is_localized: attribute.is_localized,
            values: attribute
                .values
                .into_iter()
                .map(|value| crate::model::ProductAttributeValue { text: value.text })
                .collect(),
        })
        .collect()
}

#[cfg(feature = "ssr")]
pub(super) fn map_product_detail(value: rustok_product::dto::ProductResponse) -> ProductDetail {
    let attributes = map_product_attributes(value.storefront_attributes);
    ProductDetail {
        primary_brand_name: None,
        primary_brand_id: None,
        same_brand: Vec::new(),
        primary_category_id: value.primary_category_id,
        related_products: Vec::new(),
        accessories: Vec::new(),
        id: value.id.to_string(),
        status: value.status.to_string(),
        seller_id: value.seller_id,
        vendor: value.vendor,
        product_type: value.product_type,
        tags: value.tags,
        catalog_tags: value
            .storefront_catalog_tags
            .into_iter()
            .map(|tag| crate::model::CatalogProductTag {
                id: tag.id.to_string(),
                name: tag.name,
            })
            .collect(),
        published_at: value.published_at.map(|item| item.to_rfc3339()),
        images: value
            .images
            .into_iter()
            .map(|image| ProductImage {
                id: Some(image.id.to_string()),
                media_id: image.media_id.to_string(),
                url: image.url,
                alt_text: image.alt_text,
                position: image.position,
            })
            .collect(),
        translations: value
            .translations
            .into_iter()
            .map(|item| ProductTranslation {
                locale: item.locale,
                title: item.title,
                handle: item.handle,
                description: item.description,
            })
            .collect(),
        variant_axes: value
            .variant_axes
            .into_iter()
            .map(|axis| crate::model::ProductVariantAxis {
                id: axis.id.to_string(),
                attribute_id: axis.attribute_id.to_string(),
                name: axis.name,
                position: axis.position,
                allowed_values: axis
                    .allowed_values
                    .into_iter()
                    .map(|option| crate::model::ProductVariantAxisOption {
                        option_id: option.option_id.to_string(),
                        value: option.value,
                        position: option.position,
                    })
                    .collect(),
            })
            .collect(),
        variants: value
            .variants
            .into_iter()
            .map(|item| ProductVariant {
                image_id: item.image_id.map(|id| id.to_string()),
                id: item.id.to_string(),
                title: item.title,
                sku: item.sku,
                inventory_quantity: item.inventory_quantity,
                inventory_policy: item.inventory_policy.to_string(),
                combination_identity: item.combination_identity,
                axis_values: item
                    .axis_values
                    .into_iter()
                    .map(|value| crate::model::ProductVariantAxisValue {
                        attribute_id: value.attribute_id.to_string(),
                        option_id: value.option_id.to_string(),
                    })
                    .collect(),
                in_stock: item.in_stock,
                prices: item
                    .prices
                    .into_iter()
                    .map(|price| ProductPrice {
                        currency_code: price.currency_code,
                        amount: price.amount.normalize().to_string(),
                        compare_at_amount: price
                            .compare_at_amount
                            .map(|value| value.normalize().to_string()),
                        on_sale: price.on_sale,
                    })
                    .collect(),
            })
            .collect(),
        attributes,
    }
}

#[cfg(feature = "ssr")]
fn map_effective_price(value: rustok_pricing_ports::ResolvedPrice) -> ProductEffectivePrice {
    ProductEffectivePrice {
        source: crate::model::ProductPriceSource {
            price_id: value.source.price_id().to_string(),
            kind: value.source.kind().to_string(),
            rule_kind: value
                .source
                .rule()
                .map(|rule| rule.kind.as_str().to_string()),
            adjustment_percent: value
                .source
                .rule()
                .map(|rule| rule.adjustment_percent.normalize().to_string()),
        },
        currency_code: value.currency_code,
        amount: value.amount.normalize().to_string(),
        compare_at_amount: value
            .compare_at_amount
            .map(|item| item.normalize().to_string()),
        discount_percent: value
            .discount_percent
            .map(|item| item.normalize().to_string()),
        on_sale: value.on_sale,
        price_list_id: value.price_list_id.map(|item| item.to_string()),
        channel_id: value.channel_id.map(|item| item.to_string()),
        channel_slug: value.channel_slug,
    }
}

#[cfg(feature = "ssr")]
fn structural_category_options(
    categories: Vec<rustok_product::services::StorefrontCategoryOption>,
    mut images: std::collections::HashMap<String, String>,
) -> Vec<crate::model::ProductCatalogCategoryOption> {
    categories
        .into_iter()
        .map(|category| crate::model::ProductCatalogCategoryOption {
            image_url: images.remove(&category.value),
            value: category.value,
            label: category.label,
            name: category.name,
            parent_id: category.parent_id,
        })
        .collect()
}

#[cfg(feature = "ssr")]
async fn shop_category_images(
    scope: &ProductBuyerScope,
    context: rustok_api::PortContext,
    categories: &[rustok_product::services::StorefrontCategoryOption],
) -> std::collections::HashMap<String, String> {
    use rustok_api::module_policy::SharedModuleEffectivePolicyReader;
    use rustok_product::media_presentation::{
        MediaPublicImageProvider, resolve_shop_category_image_urls,
    };

    let read = async {
        let media = scope.host.shared_get::<MediaPublicImageProvider>()?;
        let policy = scope
            .host
            .shared_get::<SharedModuleEffectivePolicyReader>()?
            .0
            .resolve(scope.tenant.id)
            .await
            .ok()?;
        let required = ["product", "media"];
        if !required.iter().all(|slug| {
            policy
                .decisions
                .iter()
                .any(|row| row.module_slug == *slug && row.enabled)
        }) {
            return None;
        }
        if !scope.channel_identity_available().await.ok()? {
            return None;
        }
        let remaining = scope
            .deadline
            .saturating_duration_since(tokio::time::Instant::now());
        Some(
            resolve_shop_category_image_urls(&media, context.with_deadline(remaining), categories)
                .await,
        )
    };
    tokio::time::timeout_at(scope.deadline, read)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

#[cfg(feature = "ssr")]
fn filterable_attribute_options(
    attributes: impl IntoIterator<Item = rustok_product::services::ProductAttributeListRecord>,
) -> Vec<crate::model::ProductCatalogSearchOption> {
    attributes
        .into_iter()
        .filter_map(|attribute| attribute.into_search_filter_option())
        .map(|(value, label)| crate::model::ProductCatalogSearchOption { value, label })
        .collect()
}

#[server(
    prefix = "/api/fn",
    endpoint = "product/storefront/catalog-search-options",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_catalog_search_options_native(
    locale: String,
    #[server(default)] categories_only: Option<bool>,
) -> Result<ProductCatalogSearchOptions, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        let scope = product_buyer_scope("storefront_catalog_search_options").await?;
        let locale = rustok_api::normalize_locale_tag(&locale)
            .ok_or_else(|| ServerFnError::new("Invalid storefront locale"))?;
        let context = product_read_context(&scope, locale, scope.request.channel_slug.clone());
        let service = scope.host.shared_get::<Option<std::sync::Arc<dyn rustok_product_ports::ProductCatalogSchemaReadPort>>>()
            .flatten().ok_or_else(map_product_internal_error)?;
        let categories = rustok_product::services::storefront_category_options(
            product_read_call(&scope, service.list_categories(context.clone()))
                .await
                .map_err(map_product_port_error)?,
        );
        let images = if categories_only == Some(true) {
            shop_category_images(&scope, context.clone(), &categories).await
        } else {
            Default::default()
        };
        let category_options = structural_category_options(categories, images);
        let attribute_options = if categories_only.unwrap_or(false) {
            Vec::new()
        } else {
            filterable_attribute_options(
                product_read_call(&scope, service.list_attributes(context))
                    .await
                    .map_err(map_product_port_error)?,
            )
        };

        Ok(ProductCatalogSearchOptions {
            category_options,
            attribute_options,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (locale, categories_only);
        Err(ServerFnError::new(
            "product/storefront/catalog-search-options requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn map_resolution_context(
    value: rustok_pricing_ports::PriceResolutionContext,
) -> crate::model::PricingResolutionContext {
    crate::model::PricingResolutionContext {
        currency_code: value.currency_code,
        region_id: value.region_id.map(|id| id.to_string()),
        price_list_id: value.price_list_id.map(|id| id.to_string()),
        channel_id: value.channel_id.map(|id| id.to_string()),
        channel_slug: value.channel_slug,
        quantity: value.quantity.unwrap_or(1),
    }
}

#[cfg(feature = "ssr")]
async fn admit_product_buyer_request(
    host: &rustok_api::HostRuntimeContext,
    tenant_id: uuid::Uuid,
    request: &rustok_api::RequestContext,
    deadline: tokio::time::Instant,
) -> Result<(), ()> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Err(());
    }
    // Like the mounted GraphQL path, use the Modules owner's effective policy.
    // Stored tenant overrides alone omit deployment defaults and dependencies.
    let reader = host
        .shared_get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>()
        .ok_or(())?;
    let policy = reader.0.resolve(tenant_id).await.map_err(|_| ())?;
    if !["commerce", "product"].iter().all(|slug| {
        policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == *slug && decision.enabled)
    }) {
        return Err(());
    }
    let channel_enabled =
        super::channel_admission::identity_available(host, tenant_id, request, deadline)
            .await
            .map_err(|_| ())?;
    if !channel_enabled {
        return Err(());
    }
    Ok(())
}

#[cfg(feature = "ssr")]
pub(super) struct ProductBuyerScope {
    pub(super) host: rustok_api::HostRuntimeContext,
    pub(super) tenant: rustok_api::TenantContext,
    pub(super) request: rustok_api::RequestContext,
    auth: rustok_api::OptionalAuthContext,
    site_locales: Option<rustok_api::SiteLocaleAdmission>,
    deadline: tokio::time::Instant,
}

#[cfg(feature = "ssr")]
impl ProductBuyerScope {
    async fn channel_identity_available(&self) -> Result<bool, rustok_api::PortError> {
        super::channel_admission::identity_available(
            &self.host,
            self.tenant.id,
            &self.request,
            self.deadline,
        )
        .await
    }

    pub(super) fn locale(&self, requested: Option<&str>) -> String {
        rustok_api::SiteLocaleAdmission::resolve(
            self.site_locales.as_ref(),
            requested,
            Some(&self.request.locale),
            &self.tenant.default_locale,
        )
    }
}

#[cfg(feature = "ssr")]
pub(super) async fn product_buyer_scope(
    operation: &'static str,
) -> Result<ProductBuyerScope, ServerFnError> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    tokio::time::timeout_at(deadline, async {
        let host = use_context::<rustok_api::HostRuntimeContext>()
            .ok_or_else(map_product_internal_error)?;
        let request = require_request_context(operation, "product_storefront_buyer_native").await?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(|_| map_product_internal_error())?;
        let auth = leptos_axum::extract::<rustok_api::OptionalAuthContext>()
            .await
            .map_err(|_| map_product_internal_error())?;
        if !tenant.is_active
            || auth.0.as_ref().is_some_and(|auth| auth.tenant_id != tenant.id)
        {
            return Err(map_product_internal_error());
        }
        admit_product_buyer_request(&host, tenant.id, &request, deadline)
            .await
            .map_err(|_| map_product_internal_error())?;
        // A composed catalog-list runtime can still be present for owner
        // infrastructure. The deployment's selected Product binding controls
        // whether any mounted buyer projection may use it.
        host.shared_get::<Option<std::sync::Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()
            .flatten()
            .ok_or_else(map_product_internal_error)?;
        Ok(ProductBuyerScope {
            host,
            tenant,
            request,
            auth,
            site_locales: leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
                .await
                .ok(),
            deadline,
        })
    })
    .await
    .map_err(|_| map_product_internal_error())?
}

#[cfg(feature = "ssr")]
pub(super) fn product_read_context(
    scope: &ProductBuyerScope,
    locale: String,
    channel: Option<String>,
) -> rustok_api::PortContext {
    let mut context = rustok_api::PortContext::new(
        scope.tenant.id.to_string(),
        scope
            .auth
            .0
            .as_ref()
            .map(|auth| auth.user_id)
            .map(|id| rustok_api::PortActor::user(id.to_string()))
            .unwrap_or_else(|| rustok_api::PortActor::service("rustok-product.storefront")),
        locale,
        scope.request.correlation_id.clone(),
    )
    .with_deadline(
        scope
            .deadline
            .saturating_duration_since(tokio::time::Instant::now()),
    );
    context.channel = channel;
    context
}

/// Enrich the scoped Product snapshot with Media delivery URLs. Keep the
/// Product request budget, limit parallel provider calls and never send a
/// storage key or the old synthetic URL to the browser.
#[cfg(feature = "ssr")]
pub(super) async fn resolve_image_urls<'a>(
    scope: &ProductBuyerScope,
    locale: &str,
    images: impl IntoIterator<Item = (uuid::Uuid, &'a mut String)>,
) {
    use rustok_product::media_presentation::{MediaPublicImageProvider, resolve_product_image_url};

    let provider = scope.host.shared_get::<MediaPublicImageProvider>();
    let context =
        product_read_context(scope, locale.to_owned(), scope.request.channel_slug.clone());
    let mut targets = Vec::new();
    let mut requests = Vec::new();
    for (media_id, url) in images {
        requests.push((media_id, std::mem::take(url)));
        targets.push(url);
    }
    let mut pending = requests.into_iter().enumerate();
    let mut jobs = tokio::task::JoinSet::new();
    loop {
        while jobs.len() < 16 {
            let Some((index, (media_id, url))) = pending.next() else {
                break;
            };
            let provider = provider.clone();
            let context = context.clone();
            jobs.spawn(async move {
                let resolved =
                    resolve_product_image_url(provider.as_ref(), context, media_id, &url).await;
                (index, resolved)
            });
        }
        match tokio::time::timeout_at(scope.deadline, jobs.join_next()).await {
            Ok(Some(Ok((index, Some(url))))) => *targets[index] = url,
            Ok(Some(Ok((_, None)))) => {}
            Ok(Some(Err(error))) => {
                tracing::debug!(
                    cancelled = error.is_cancelled(),
                    "Product image lookup did not complete"
                );
            }
            _ => break,
        }
    }
}

/// Admission, schema, projection and quote reads share one request budget, including remote
/// selected providers. Dropping a timed-out future does not certify database cancellation.
#[cfg(feature = "ssr")]
pub(super) async fn product_read_call<T, F>(
    scope: &ProductBuyerScope,
    call: F,
) -> Result<T, rustok_api::PortError>
where
    F: std::future::Future<Output = Result<T, rustok_api::PortError>>,
{
    tokio::time::timeout_at(scope.deadline, call)
        .await
        .map_err(|_| {
            rustok_api::PortError::timeout(
                "product.storefront_read_timeout",
                "Product storefront read exceeded its request budget",
            )
        })?
}

#[cfg(feature = "ssr")]
pub(super) fn product_read_port(
    scope: &ProductBuyerScope,
) -> Result<std::sync::Arc<dyn rustok_product_ports::ProductCatalogReadPort>, ServerFnError> {
    scope
        .host
        .shared_get::<Option<std::sync::Arc<dyn rustok_product_ports::ProductCatalogReadPort>>>()
        .flatten()
        .ok_or_else(map_product_internal_error)
}

#[cfg(feature = "ssr")]
pub(super) fn product_detail_read_port(
    scope: &ProductBuyerScope,
) -> Result<std::sync::Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>, ServerFnError>
{
    scope.host.shared_get::<Option<std::sync::Arc<dyn rustok_product_ports::ProductStorefrontDetailReadPort>>>()
        .flatten()
        .ok_or_else(map_product_internal_error)
}

#[cfg(feature = "ssr")]
fn selected_pricing_read_port(
    scope: &ProductBuyerScope,
) -> Option<std::sync::Arc<dyn rustok_pricing_ports::PricingReadPort>> {
    scope
        .host
        .shared_get::<Option<std::sync::Arc<dyn rustok_pricing_ports::PricingReadPort>>>()
        .flatten()
}

#[cfg(feature = "ssr")]
pub(super) fn map_product_port_error(error: rustok_api::PortError) -> ServerFnError {
    tracing::warn!(boundary = "product_storefront_buyer_native", kind = ?error.kind,
        code_length = error.code.len(), retryable = error.retryable, "public product projection could not be established");
    map_product_internal_error()
}

#[cfg(feature = "ssr")]
async fn read_recommendations_for_detail(
    scope: &ProductBuyerScope,
    product_id: uuid::Uuid,
    locale: &str,
    currency_code: Option<String>,
) -> rustok_product_relations_storefront::ProductRecommendations {
    use rustok_product_relations::storefront::ProductRecommendations;
    use rustok_product_relations_storefront::{
        RecommendationPrice, RelatedProduct, RelatedProductImage,
    };

    let result = tokio::time::timeout_at(scope.deadline, async {
        use rustok_api::module_policy::SharedModuleEffectivePolicyReader;

        let Some(reader) = scope.host.shared_get::<SharedModuleEffectivePolicyReader>() else {
            return (ProductRecommendations::default(), false);
        };
        let Ok(policy) = reader.0.resolve(scope.tenant.id).await else {
            return (ProductRecommendations::default(), false);
        };
        const REQUIRED_MODULES: [&str; 2] = ["product", "product_relations"];
        if !REQUIRED_MODULES.into_iter().all(|slug| {
            policy
                .decisions
                .iter()
                .any(|decision| decision.module_slug == slug && decision.enabled)
        }) {
            return (ProductRecommendations::default(), false);
        }
        if !scope.channel_identity_available().await.unwrap_or(false) {
            return (ProductRecommendations::default(), false);
        }
        let pricing_enabled = policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == "pricing" && decision.enabled);
        let Ok(product) = product_read_port(scope) else {
            return (ProductRecommendations::default(), false);
        };
        let products = match rustok_product_relations::storefront::read_product_recommendations(
            scope.host.db_clone(),
            product,
            product_read_context(scope, locale.to_owned(), scope.request.channel_slug.clone()),
            product_id,
            scope.tenant.default_locale.clone(),
        )
        .await
        {
            Ok(products) => products,
            Err(error) => {
                tracing::debug!(kind = ?error.kind, "Related products projection unavailable");
                ProductRecommendations::default()
            }
        };
        (products, pricing_enabled)
    })
    .await;
    let (mut recommendations, pricing_enabled) = result.unwrap_or_default();
    let currency_code = crate::catalog_controls::normalize_currency_code(currency_code);
    let pricing_cards = (pricing_enabled
        && currency_code.is_some()
        && !(recommendations.related.is_empty() && recommendations.accessories.is_empty()))
    .then(|| ProductRecommendations {
        related: recommendations.related.clone(),
        accessories: recommendations.accessories.clone(),
    });
    let price_lookup = async {
        let mut cards = pricing_cards?;
        let (Some(currency_code), Some(channel_id), Some(channel_slug)) = (
            currency_code,
            scope.request.channel_id.filter(|id| !id.is_nil()),
            scope
                .request
                .channel_slug
                .as_deref()
                .filter(|slug| !slug.trim().is_empty()),
        ) else {
            return None;
        };
        if !scope.channel_identity_available().await.ok()? {
            return None;
        }
        let pricing = selected_pricing_read_port(scope)?;
        rustok_product_relations::storefront::attach_effective_recommendation_prices(
            &mut cards,
            pricing.as_ref(),
            product_read_context(scope, locale.to_owned(), Some(channel_slug.to_owned())),
            currency_code,
            channel_id,
        )
        .await
        .ok()?;
        Some(cards)
    };
    let (_, priced_cards) = tokio::join!(
        resolve_image_urls(
            scope,
            locale,
            recommendations
                .related
                .iter_mut()
                .chain(&mut recommendations.accessories)
                .filter_map(|product| {
                    product
                        .image
                        .as_mut()
                        .map(|image| (image.media_id, &mut image.url))
                }),
        ),
        tokio::time::timeout_at(scope.deadline, price_lookup),
    );
    let prices: std::collections::HashMap<_, _> = priced_cards
        .ok()
        .flatten()
        .into_iter()
        .flat_map(|cards| cards.related.into_iter().chain(cards.accessories))
        .filter_map(|card| card.price_from.map(|price| (card.id, price)))
        .collect();
    let map_card = |product: rustok_product_relations::storefront::RelatedProduct| RelatedProduct {
        id: product.id,
        title: product.title,
        handle: product.handle,
        price_from: prices.get(&product.id).map(|price| RecommendationPrice {
            currency_code: price.currency_code.clone(),
            amount: price.amount.to_string(),
            compare_at_amount: price.compare_at_amount.map(|amount| amount.to_string()),
            on_sale: price.on_sale,
        }),
        image: product
            .image
            .filter(|image| !image.url.is_empty())
            .map(|image| RelatedProductImage {
                media_id: image.media_id,
                url: image.url,
                alt_text: image.alt_text,
                position: image.position,
            }),
    };
    rustok_product_relations_storefront::ProductRecommendations {
        related: recommendations.related.into_iter().map(map_card).collect(),
        accessories: recommendations
            .accessories
            .into_iter()
            .map(map_card)
            .collect(),
    }
}

#[cfg(feature = "ssr")]
async fn storefront_catalog_module_enabled(
    scope: &ProductBuyerScope,
    owner: &str,
) -> Result<bool, ServerFnError> {
    use rustok_api::module_policy::SharedModuleEffectivePolicyReader;
    let required = ["product", owner];

    let reader = scope
        .host
        .shared_get::<SharedModuleEffectivePolicyReader>()
        .ok_or_else(map_product_internal_error)?;
    let policy = reader
        .0
        .resolve(scope.tenant.id)
        .await
        .map_err(|_| map_product_internal_error())?;
    if !required.into_iter().all(|slug| {
        policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == slug && decision.enabled)
    }) {
        return Ok(false);
    }

    scope
        .channel_identity_available()
        .await
        .map_err(|_| map_product_internal_error())
}

#[cfg(feature = "ssr")]
async fn read_admitted_storefront_brand(
    scope: &ProductBuyerScope,
    brand_id: uuid::Uuid,
    locale: &str,
) -> Option<rustok_brand::BrandDto> {
    use rustok_brand::BrandReadPort;

    tokio::time::timeout_at(scope.deadline, async {
        if !storefront_catalog_module_enabled(scope, "brand")
            .await
            .ok()?
        {
            return None;
        }
        let brand_owner = rustok_brand::BrandService::new(scope.host.db_clone());
        let brand = BrandReadPort::get_brand(&brand_owner, scope.tenant.id, brand_id, Some(locale))
            .await
            .ok()
            .flatten()?;
        (brand.tenant_id == scope.tenant.id && brand.id == brand_id && brand.is_active)
            .then_some(brand)
    })
    .await
    .ok()
    .flatten()
}

pub(super) async fn fetch_catalog_brands(
    locale: Option<String>,
    search: Option<String>,
) -> Result<Option<crate::model::CatalogBrandDirectory>, ApiError> {
    storefront_catalog_brands_native(locale, search)
        .await
        .map_err(ApiError::from)
}

#[server(
    prefix = "/api/fn",
    endpoint = "product/storefront/catalog-brands",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_catalog_brands_native(
    locale: Option<String>,
    search: Option<String>,
) -> Result<Option<crate::model::CatalogBrandDirectory>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_brand::{BrandReadPort, BrandService};
        let scope = product_buyer_scope("storefront_catalog_brands").await?;
        tokio::time::timeout_at(scope.deadline, async {
            if !storefront_catalog_module_enabled(&scope, "brand").await? {
                return Ok(None);
            }
            let locale = scope.locale(locale.as_deref());
            let owner = BrandService::new(scope.host.db_clone());
            let directory = BrandReadPort::storefront_directory(
                &owner,
                scope.tenant.id,
                &locale,
                search.as_deref(),
            )
            .await
            .map_err(|err| match err {
                rustok_brand::BrandError::InvalidInput(_) => {
                    ServerFnError::new("Invalid Brand directory search")
                }
                _ => ServerFnError::new("Brand directory is unavailable"),
            })?;
            Ok(Some(crate::model::CatalogBrandDirectory {
                entries: directory
                    .entries
                    .into_iter()
                    .map(|entry| crate::model::CatalogBrandOption {
                        id: entry.id,
                        name: entry.name,
                    })
                    .collect(),
                has_more: directory.has_more,
            }))
        })
        .await
        .map_err(|_| ServerFnError::new("Brand directory read exceeded its request budget"))?
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (locale, search);
        Err(ServerFnError::new(
            "Product catalog brands requires the SSR server",
        ))
    }
}

#[cfg(feature = "ssr")]
pub(super) async fn catalog_price_filter_probe(
    scope: &ProductBuyerScope,
    requested: bool,
    filter_active: bool,
) -> Result<bool, ServerFnError> {
    if filter_active {
        let enabled = tokio::time::timeout_at(
            scope.deadline,
            storefront_catalog_module_enabled(scope, "pricing"),
        )
        .await
        .map_err(|_| map_product_internal_error())??;
        if !enabled {
            return Err(ServerFnError::new(
                "Price filtering is not available in this storefront",
            ));
        }
        Ok(requested)
    } else if requested {
        Ok(matches!(
            tokio::time::timeout(
                std::time::Duration::from_millis(150),
                storefront_catalog_module_enabled(scope, "pricing"),
            )
            .await,
            Ok(Ok(true))
        ))
    } else {
        Ok(false)
    }
}

#[cfg(feature = "ssr")]
pub(super) async fn require_admitted_catalog_brand(
    scope: &ProductBuyerScope,
    brand_id: Option<uuid::Uuid>,
    locale: &str,
) -> Result<(), ServerFnError> {
    if let Some(id) = brand_id
        && (id.is_nil()
            || read_admitted_storefront_brand(scope, id, locale)
                .await
                .is_none())
    {
        return Err(ServerFnError::new(
            "Brand is not available in this storefront",
        ));
    }
    Ok(())
}

#[cfg(feature = "ssr")]
async fn read_same_brand_for_detail(
    scope: &ProductBuyerScope,
    product_id: uuid::Uuid,
    admitted_brand_id: uuid::Uuid,
    locale: &str,
) -> Vec<crate::model::SameBrandCard> {
    use crate::core::{SAME_BRAND_PAGE_SIZE, same_brand_cards};
    use crate::model::{SameBrandCard, SameBrandImage};
    use rustok_product::StorefrontProductListQuery;

    let mut cards = tokio::time::timeout_at(scope.deadline, async {
        let runtime = scope
            .host
            .shared_get::<Option<rustok_product_ports::ProductStorefrontCatalogListRuntime>>()??;
        let public_channel_slug = scope.request.channel_slug.clone();
        let list = runtime
            .list_filtered_published_products(
                product_read_context(scope, locale.to_owned(), public_channel_slug.clone()),
                rustok_product::FilteredPublishedProductsRequest {
                    brand_id: Some(admitted_brand_id),
                    locale: Some(locale.to_owned()),
                    fallback_locale: Some(scope.tenant.default_locale.clone()),
                    public_channel_slug,
                    query: StorefrontProductListQuery::default()
                        .with_pagination(1, SAME_BRAND_PAGE_SIZE),
                },
            )
            .await
            .ok()?;
        if list.applied_brand_id != Some(admitted_brand_id) {
            return None;
        }
        Some(same_brand_cards(
            product_id,
            list.items
                .into_iter()
                .take(SAME_BRAND_PAGE_SIZE as usize)
                .filter(|item| {
                    item.status == rustok_product::dto::ProductStatus::Active
                        && item.published_at.is_some()
                })
                .map(|item| SameBrandCard {
                    id: item.id,
                    title: item.title,
                    primary_image: item.primary_image.map(|image| SameBrandImage {
                        media_id: image.media_id,
                        url: image.url,
                        alt_text: image.alt_text,
                    }),
                }),
        ))
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    resolve_image_urls(
        scope,
        locale,
        cards.iter_mut().filter_map(|card| {
            card.primary_image
                .as_mut()
                .map(|image| (image.media_id, &mut image.url))
        }),
    )
    .await;
    cards
}

#[cfg(feature = "ssr")]
async fn read_brand_for_detail(
    scope: &ProductBuyerScope,
    product_id: uuid::Uuid,
    brand_id: Option<uuid::Uuid>,
    locale: &str,
    omit_same_brand: bool,
    include_primary_brand: bool,
) -> (Option<String>, Vec<crate::model::SameBrandCard>) {
    if omit_same_brand && !include_primary_brand {
        return (None, Vec::new());
    }
    let Some(brand_id) = brand_id else {
        return (None, Vec::new());
    };
    let Some(brand) = read_admitted_storefront_brand(scope, brand_id, locale).await else {
        return (None, Vec::new());
    };
    let name = include_primary_brand
        .then(|| crate::core::verified_primary_brand_name(brand_id, brand.id, &brand.name))
        .flatten();
    let cards = if omit_same_brand {
        Vec::new()
    } else {
        read_same_brand_for_detail(scope, product_id, brand.id, locale).await
    };
    // Catalog/media failures cannot erase an independently admitted Brand.
    (name, cards)
}

#[server(prefix = "/api/fn", endpoint = "product/storefront-data", client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient)]
async fn storefront_product_detail_native(
    product_id: Option<uuid::Uuid>,
    handle: Option<String>,
    locale: Option<String>,
    currency_code: Option<String>,
    #[server(default)] omit_same_brand: bool,
    #[server(default)] include_primary_brand: Option<bool>,
) -> Result<Option<ProductDetail>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_product::StorefrontProductProjectionSubject;
        let subject = match (product_id, handle) {
            (Some(product_id), None) if !product_id.is_nil() => {
                StorefrontProductProjectionSubject::ProductId { product_id }
            }
            (None, Some(handle)) if !handle.trim().is_empty() && handle.len() <= 255 => {
                StorefrontProductProjectionSubject::Handle { handle }
            }
            _ => return Err(ServerFnError::new("Invalid Product identifier or handle")),
        };
        let scope = product_buyer_scope("storefront_product_detail").await?;
        let locale = scope.locale(locale.as_deref());
        let product = product_read_call(
            &scope,
            product_detail_read_port(&scope)?.read_storefront_detail(
                product_read_context(&scope, locale.clone(), scope.request.channel_slug.clone()),
                rustok_product::StorefrontProductProjectionRequest {
                    subject,
                    locale: Some(locale.clone()),
                    fallback_locale: Some(scope.tenant.default_locale.clone()),
                    public_channel_slug: scope.request.channel_slug.clone(),
                },
            ),
        )
        .await
        .map_err(map_product_port_error)?;
        let Some(mut product) = product else {
            return Ok(None);
        };
        let product_id = product.id;
        let brand_id = (product.tenant_id == scope.tenant.id
            && product.status == rustok_product::ProductStatus::Active
            && product.published_at.is_some())
        .then(|| {
            crate::core::sole_primary_brand(
                product
                    .brands
                    .iter()
                    .map(|link| (link.is_primary, Some(link.brand_id))),
            )
        })
        .flatten();
        let (_, recommendations, (primary_brand_name, same_brand)) = tokio::join!(
            resolve_image_urls(
                &scope,
                &locale,
                product
                    .images
                    .iter_mut()
                    .map(|image| (image.media_id, &mut image.url)),
            ),
            read_recommendations_for_detail(&scope, product_id, &locale, currency_code),
            read_brand_for_detail(
                &scope,
                product_id,
                brand_id,
                &locale,
                omit_same_brand,
                include_primary_brand.unwrap_or(true),
            ),
        );
        let mut detail = map_product_detail(product);
        detail.primary_brand_id = brand_id.filter(|_| primary_brand_name.is_some());
        detail.primary_brand_name = primary_brand_name;
        detail.same_brand = same_brand;
        detail.related_products = recommendations.related;
        detail.accessories = recommendations.accessories;
        Ok(Some(detail))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            product_id,
            handle,
            locale,
            currency_code,
            omit_same_brand,
            include_primary_brand,
        );
        Err(ServerFnError::new(
            "Native product details require the SSR server",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "product/storefront-buyer-quote", input = leptos::server_fn::codec::Json, client = rustok_auth_ui::ui::leptos::OptionalAuthorizedBrowserClient)]
async fn storefront_buyer_quote_native(
    request: crate::core::buyer::BuyerQuoteRequest,
) -> Result<ProductPricingDetail, ServerFnError> {
    crate::core::buyer::validate_quote_request(&request)
        .map_err(|_| ServerFnError::new("Invalid buyer quote request"))?;
    #[cfg(feature = "ssr")]
    {
        use rustok_pricing_ports::{PriceResolutionContext, ResolveProductPricesRequest};
        use std::collections::{BTreeMap, BTreeSet};
        let scope = product_buyer_scope("storefront_buyer_quote").await?;
        let locale = scope.locale(request.locale.as_deref());
        let parse = |id: &str| uuid::Uuid::parse_str(id).map_err(|_| map_product_internal_error());
        let product_id = parse(&request.product_id)?;
        let pricing = &request.pricing;
        // Explicit selectors are one complete request, never half of a channel borrowed from the host.
        let selected_channel = if pricing.channel_id.is_some() || pricing.channel_slug.is_some() {
            pricing.channel_slug.clone()
        } else {
            scope.request.channel_slug.clone()
        };
        let snapshot = product_read_call(
            &scope,
            selected_pricing_read_port(&scope)
                .ok_or_else(map_product_internal_error)?
                .resolve_product_prices(
                    product_read_context(&scope, locale.clone(), selected_channel),
                    ResolveProductPricesRequest {
                        product_id: Some(product_id),
                        variant_ids: request
                            .variant_ids
                            .iter()
                            .map(|id| parse(id))
                            .collect::<Result<Vec<_>, _>>()?,
                        pricing: PriceResolutionContext {
                            currency_code: pricing.currency_code.clone(),
                            region_id: pricing.region_id.as_deref().map(parse).transpose()?,
                            price_list_id: pricing
                                .price_list_id
                                .as_deref()
                                .map(parse)
                                .transpose()?,
                            channel_id: pricing.channel_id.as_deref().map(parse).transpose()?,
                            channel_slug: pricing.channel_slug.clone(),
                            quantity: Some(pricing.quantity),
                        },
                    },
                ),
        )
        .await
        .map_err(|error| {
            ServerFnError::new(rustok_pricing_ports::map_pricing_port_error(&error).to_string())
        })?;
        // No money crosses the public boundary before Product confirms publication in the owner-resolved scope.
        let channel = snapshot.context.channel_slug.clone();
        let product = product_read_call(
            &scope,
            product_read_port(&scope)?.read_storefront_product_projection(
                product_read_context(&scope, locale.clone(), channel.clone()),
                rustok_product::StorefrontProductProjectionRequest {
                    subject: rustok_product::StorefrontProductProjectionSubject::ProductId {
                        product_id,
                    },
                    locale: Some(locale),
                    fallback_locale: Some(scope.tenant.default_locale.clone()),
                    public_channel_slug: channel,
                },
            ),
        )
        .await
        .map_err(map_product_port_error)?
        .ok_or_else(map_product_internal_error)?;
        let expected = request.variant_ids.iter().cloned().collect::<BTreeSet<_>>();
        if product.id != product_id
            || product.variants.len() != expected.len()
            || product
                .variants
                .iter()
                .any(|variant| !expected.contains(&variant.id.to_string()))
            || snapshot.items.len() != expected.len()
            || snapshot
                .items
                .iter()
                .any(|item| item.product_id != product_id)
        {
            return Err(map_product_internal_error());
        }
        let mut prices = BTreeMap::new();
        for item in snapshot.items {
            if !expected.contains(&item.variant_id.to_string())
                || prices.insert(item.variant_id, item.price).is_some()
            {
                return Err(map_product_internal_error());
            }
        }
        let mut variants = Vec::with_capacity(product.variants.len());
        for variant in product.variants {
            let effective_price = prices
                .remove(&variant.id)
                .ok_or_else(map_product_internal_error)?
                .map(map_effective_price);
            variants.push(ProductPricingVariant {
                id: variant.id.to_string(),
                title: variant.title,
                sku: variant.sku,
                effective_price,
            });
        }
        let quote = ProductPricingDetail {
            id: product_id.to_string(),
            variants,
            resolution_context: Some(map_resolution_context(snapshot.context)),
            resolved_at: Some(snapshot.resolved_at.to_rfc3339()),
        };
        if !pricing_quote_matches_request(&quote, Some(&request.pricing)) {
            return Err(map_product_internal_error());
        }
        Ok(quote)
    }
    #[cfg(not(feature = "ssr"))]
    {
        Err(ServerFnError::new(
            "Native buyer quotes require the SSR server",
        ))
    }
}

#[cfg(all(test, feature = "ssr"))]
mod filterable_search_option_tests {
    use super::*;
    use rustok_product::services::{AttributeValueType, ProductAttributeListRecord};

    fn attribute(
        code: &str,
        scope: &str,
        is_filterable: bool,
        is_sortable: bool,
    ) -> ProductAttributeListRecord {
        ProductAttributeListRecord {
            id: uuid::Uuid::new_v4(),
            code: code.to_owned(),
            value_type: AttributeValueType::Select,
            scope: scope.to_owned(),
            is_localized: false,
            is_filterable,
            is_searchable: false,
            is_sortable,
            show_on_storefront: true,
            label: code.to_owned(),
        }
    }

    #[test]
    fn storefront_category_search_options_exclude_virtual_categories() {
        let category = |id: &str, kind| rustok_product::services::CatalogCategoryListRecord {
            image_media_id: None,
            id: uuid::Uuid::new_v4(),
            parent_id: None,
            code: id.to_owned(),
            slug: id.to_owned(),
            path: id.to_owned(),
            kind,
            name: id.to_owned(),
        };
        let options = structural_category_options(
            rustok_product::services::storefront_category_options([
                category(
                    "root",
                    rustok_product::services::CatalogCategoryKind::Structural,
                ),
                category(
                    "smart",
                    rustok_product::services::CatalogCategoryKind::Virtual,
                ),
            ]),
            Default::default(),
        );
        let ids = options
            .into_iter()
            .map(|option| option.label)
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["root".to_owned()]);
    }

    #[test]
    fn storefront_search_options_exclude_non_filterable_and_variant_only_attributes() {
        let options = filterable_attribute_options([
            attribute("color", "product", true, false),
            attribute("internal_rank", "product", false, true),
            attribute("variant_material", "variant", true, false),
            attribute("size", "both", true, true),
        ]);
        let codes = options
            .into_iter()
            .map(|option| option.value)
            .collect::<Vec<_>>();
        assert_eq!(codes, vec!["color", "size"]);
    }
}
