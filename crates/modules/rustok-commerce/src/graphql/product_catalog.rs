use async_graphql::{
    ComplexObject, Context, ErrorExtensions, InputObject, Object, Result, SimpleObject,
};
use rustok_api::{
    Permission, PortActor, PortContext, PortError, PortErrorKind, RequestContext, TenantContext,
    graphql::require_module_enabled,
};
use rustok_product_ports::{
    AdminProductListQuery, AdminProductListQueryInputExt, StorefrontCatalogFacet,
    StorefrontCatalogFacetValue, StorefrontCatalogFacetsRequest, StorefrontPriceFilter,
    StorefrontProductListQuery, StorefrontProductListQueryInputExt,
};
use uuid::Uuid;

use super::{
    GqlProduct, GqlProductList, GqlProductListItem, GqlProductRelation, GqlProductStatus,
    GqlRelationType, GqlStorefrontPrimaryBrand, PRODUCT_MODULE_SLUG,
    catalog_channel::{catalog_channel_identity_available, require_catalog_channel_enabled},
    map_product_query_input_error, product_query_tenant, require_commerce_permission,
};

fn product_catalog_correlation_id(request_context: Option<&RequestContext>) -> String {
    request_context
        .map(|context| context.correlation_id.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string())
}

pub(crate) fn product_catalog_port_error(
    context: &PortContext,
    error: PortError,
    operation: &'static str,
) -> async_graphql::Error {
    let (code, message, retryable, error_kind) = match &error.kind {
        PortErrorKind::Validation => (
            "PRODUCT_VALIDATION",
            if error.message.is_empty() {
                "Product request is invalid".to_string()
            } else {
                error.message.clone()
            },
            false,
            "validation",
        ),
        PortErrorKind::NotFound => (
            "PRODUCT_NOT_FOUND",
            "Product was not found".to_string(),
            false,
            "not_found",
        ),
        PortErrorKind::Conflict => (
            "PRODUCT_OPERATION_FAILED",
            "Product operation could not be completed safely".to_string(),
            false,
            "conflict",
        ),
        PortErrorKind::Forbidden => (
            "PRODUCT_ACCESS_DENIED",
            "Product operation is not permitted".to_string(),
            false,
            "forbidden",
        ),
        PortErrorKind::Unavailable | PortErrorKind::Timeout => (
            "PRODUCT_TEMPORARILY_UNAVAILABLE",
            "Product data is temporarily unavailable".to_string(),
            true,
            "unavailable",
        ),
        PortErrorKind::InvariantViolation => (
            "PRODUCT_OPERATION_FAILED",
            "Product operation could not be completed safely".to_string(),
            false,
            "invariant_violation",
        ),
    };

    tracing::error!(
        correlation_id_present = !context.correlation_id.is_empty(),
        correlation_id_length = context.correlation_id.chars().count(),
        tenant_id_length = context.tenant_id.chars().count(),
        operation,
        owner_code_length = error.code.chars().count(),
        owner_message_length = error.message.chars().count(),
        owner_kind = error_kind,
        owner_retryable = error.retryable,
        public_code = code,
        retryable,
        boundary = "commerce_graphql_product",
        "commerce GraphQL Product catalog owner port failed"
    );

    async_graphql::Error::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set("retryable", retryable);
        extensions.set("correlation_id", context.correlation_id.to_string());
    })
}

/// Use the same Brand module and channel admission for both detail and catalog.
async fn admit_storefront_brand_scope(
    ctx: &Context<'_>,
    tenant: &TenantContext,
    request: Option<&RequestContext>,
    port_context: &PortContext,
    operation: &'static str,
) -> Result<()> {
    require_module_enabled(ctx, "brand").await?;
    if let Some(request) = request {
        if request.tenant_id != tenant.id
            || request.channel_id.is_some() != request.channel_slug.is_some()
            || request.channel_id.is_some_and(|id| id.is_nil())
            || request
                .channel_slug
                .as_deref()
                .is_some_and(|slug| slug.trim().is_empty())
        {
            return Err(product_catalog_port_error(
                port_context,
                PortError::forbidden(
                    "product.brand_channel_scope_invalid",
                    "Invalid channel scope",
                ),
                operation,
            ));
        }
        let enabled = catalog_channel_identity_available(ctx, request)
            .await
            .map_err(|_| {
                product_catalog_port_error(
                    port_context,
                    PortError::unavailable(
                        "product.brand_channel_unavailable",
                        "Channel identity is unavailable",
                    ),
                    operation,
                )
            })?;
        if !enabled {
            return Err(
                async_graphql::Error::new("The current storefront channel is unavailable")
                    .extend_with(|_, ext| ext.set("code", "MODULE_NOT_ENABLED")),
            );
        }
    }
    Ok(())
}

async fn admit_storefront_price_filter(
    ctx: &Context<'_>,
    request: Option<&RequestContext>,
    port_context: &PortContext,
    operation: &'static str,
) -> Result<()> {
    require_module_enabled(ctx, "pricing").await?;
    if let Some(request) = request {
        let enabled = catalog_channel_identity_available(ctx, request)
            .await
            .map_err(|_| {
                product_catalog_port_error(
                    port_context,
                    PortError::unavailable(
                        "product.pricing_channel_unavailable",
                        "Pricing channel identity is unavailable",
                    ),
                    operation,
                )
            })?;
        if !enabled {
            return Err(
                async_graphql::Error::new("The current storefront channel is unavailable")
                    .extend_with(|_, ext| ext.set("code", "MODULE_NOT_ENABLED")),
            );
        }
    }
    Ok(())
}

fn brand_query_error(error: PortError) -> async_graphql::Error {
    let (code, message) = match error.kind {
        PortErrorKind::NotFound => ("BRAND_NOT_FOUND", "Brand was not found"),
        PortErrorKind::Validation => ("BRAND_VALIDATION", "Invalid Brand request"),
        PortErrorKind::Forbidden => ("BRAND_ACCESS_DENIED", "Brand access is not permitted"),
        PortErrorKind::Conflict | PortErrorKind::InvariantViolation => {
            ("BRAND_OPERATION_FAILED", "Brand data could not be verified")
        }
        _ => (
            "BRAND_TEMPORARILY_UNAVAILABLE",
            "Brand data is temporarily unavailable",
        ),
    };
    async_graphql::Error::new(message).extend_with(|_, e| {
        e.set("code", code);
        e.set("retryable", error.retryable);
    })
}
fn missing_brand_provider() -> PortError {
    PortError::unavailable(
        "brand.read_provider_missing",
        "Brand read provider is unavailable",
    )
}
fn brand_read_port(
    ctx: &Context<'_>,
) -> Result<std::sync::Arc<dyn rustok_brand_ports::BrandCatalogReadPort>> {
    crate::graphql_runtime::selected_brand_read_port(ctx)
        .ok_or_else(|| brand_query_error(missing_brand_provider()))
}
fn brand_read_context(
    ctx: &Context<'_>,
    tenant: &TenantContext,
    locale: Option<&str>,
) -> PortContext {
    let request = ctx.data_opt::<RequestContext>();
    let actor = ctx
        .data_opt::<rustok_api::AuthContext>()
        .map(|auth| PortActor::user(auth.user_id.to_string()))
        .unwrap_or_else(|| PortActor::service("commerce-graphql-brand"));
    let mut context = PortContext::new(
        tenant.id.to_string(),
        actor,
        locale
            .or_else(|| request.map(|r| r.locale.as_str()))
            .unwrap_or(&tenant.default_locale),
        product_catalog_correlation_id(request),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    context.channel = request.and_then(|r| r.channel_slug.clone());
    context
}
async fn selected_brand_read<T>(
    future: impl std::future::Future<Output = std::result::Result<T, PortError>>,
) -> std::result::Result<T, PortError> {
    tokio::time::timeout(std::time::Duration::from_secs(2), future)
        .await
        .map_err(|_| {
            PortError::timeout(
                "brand.read_timeout",
                "Brand data is temporarily unavailable",
            )
        })?
}
pub(crate) fn valid_brand_scope(brand: &rustok_brand_ports::BrandDto, tenant: Uuid) -> bool {
    brand.tenant_id == tenant
        && !brand.id.is_nil()
        && !brand.slug.trim().is_empty()
        && !brand.name.trim().is_empty()
}
fn brand_read_mismatch() -> PortError {
    PortError::invariant_violation(
        "brand.response_mismatch",
        "Brand data could not be verified",
    )
}
fn valid_brand_batch(
    brands: &[rustok_brand_ports::BrandDto],
    tenant: Uuid,
    predicate: impl Fn(&rustok_brand_ports::BrandDto) -> bool,
) -> bool {
    let mut seen = std::collections::HashSet::new();
    brands
        .iter()
        .all(|brand| valid_brand_scope(brand, tenant) && seen.insert(brand.id) && predicate(brand))
}

/// Membership remains the selected Product catalog provider's responsibility.
async fn admit_storefront_catalog_brand(
    ctx: &Context<'_>,
    tenant: &TenantContext,
    request: Option<&RequestContext>,
    brand_id: Uuid,
    port_context: &PortContext,
) -> Result<()> {
    const OPERATION: &str = "storefront_product_catalog_brand";
    admit_storefront_brand_scope(ctx, tenant, request, port_context, OPERATION).await?;
    if brand_id.is_nil() {
        return Err(product_catalog_port_error(
            port_context,
            PortError::validation("product.invalid_brand_id", "Brand ID cannot be nil"),
            OPERATION,
        ));
    }

    let owner = crate::graphql_runtime::selected_brand_read_port(ctx).ok_or_else(|| {
        product_catalog_port_error(port_context, missing_brand_provider(), OPERATION)
    })?;
    let mut context = port_context
        .clone()
        .with_deadline(std::time::Duration::from_secs(2));
    context.channel = request.and_then(|r| r.channel_slug.clone());
    let active = selected_brand_read(owner.validate_brand_ids(context, vec![brand_id]))
        .await
        .map_err(|error| product_catalog_port_error(port_context, error, OPERATION))?;
    if active.tenant_id != tenant.id
        || (!active.brand_ids.is_empty() && active.brand_ids.as_slice() != &[brand_id])
    {
        return Err(product_catalog_port_error(
            port_context,
            brand_read_mismatch(),
            OPERATION,
        ));
    }
    if active.brand_ids.is_empty() {
        return Err(
            async_graphql::Error::new("Brand is not available in this storefront")
                .extend_with(|_, ext| ext.set("code", "BRAND_NOT_FOUND")),
        );
    }
    Ok(())
}

#[ComplexObject]
impl GqlProduct {
    /// Active primary Brand on an admitted published storefront Product.
    /// An optional Brand failure leaves the Product and buyer information intact.
    async fn primary_brand(&self, ctx: &Context<'_>) -> Option<GqlStorefrontPrimaryBrand> {
        let locale = self.storefront_brand_locale.as_deref()?;
        let mut primary = self.brands.iter().filter(|link| link.is_primary);
        let brand_id = primary.next()?.brand_id;
        if brand_id.is_nil() || primary.next().is_some() {
            return None;
        }
        let tenant = ctx.data_opt::<TenantContext>()?;
        let request = ctx.data_opt::<RequestContext>();
        const OPERATION: &str = "storefront_product_primary_brand";
        let mut port_context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("commerce-storefront-graphql"),
            locale,
            product_catalog_correlation_id(request),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        port_context.channel = request.and_then(|r| r.channel_slug.clone());
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            admit_storefront_brand_scope(ctx, tenant, request, &port_context, OPERATION)
                .await
                .ok()?;
            let owner = crate::graphql_runtime::selected_brand_read_port(ctx)?;
            let brand = owner
                .get_brand(port_context.clone(), brand_id, Some(locale.to_owned()))
                .await
                .ok()??;
            let name = brand.name.trim();
            if brand.id != brand_id
                || brand.tenant_id != tenant.id
                || !brand.is_active
                || name.is_empty()
            {
                return None;
            }
            Some(GqlStorefrontPrimaryBrand {
                id: brand.id,
                name: name.to_owned(),
            })
        })
        .await
        .ok()
        .flatten()
    }
}

async fn read_product_brand_links(
    ctx: &Context<'_>,
    tenant: &TenantContext,
    product_id: Uuid,
    locale: Option<&str>,
) -> Result<Vec<rustok_product_ports::dto::ProductBrandResponse>> {
    let request_context = ctx.data_opt::<RequestContext>();
    let mut port_context = PortContext::new(
        tenant.id.to_string(),
        PortActor::service("rustok-commerce.graphql-product-brands"),
        locale
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(tenant.default_locale.as_str()),
        request_context
            .map(|request| request.correlation_id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    if let Some(channel) = request_context.and_then(|request| request.channel_slug.as_deref()) {
        port_context = port_context.with_channel(channel);
    }
    let port =
        crate::graphql_runtime::selected_product_catalog_read_port(ctx).ok_or_else(|| {
            product_catalog_port_error(
                &port_context,
                PortError::unavailable(
                    "product.catalog_read_unavailable",
                    "Product read provider is unavailable",
                ),
                "read_product_brand_links",
            )
        })?;
    match port
        .read_product_projection(
            port_context.clone(),
            rustok_product_ports::ProductProjectionRequest {
                product_id,
                locale: None,
                fallback_locale: Some(tenant.default_locale.clone()),
            },
        )
        .await
    {
        Ok(product) if product.tenant_id == tenant.id && product.id == product_id => {
            Ok(product.brands)
        }
        Ok(_) => Err(product_catalog_port_error(
            &port_context,
            PortError::invariant_violation(
                "product.brand_links_scope_mismatch",
                "Product brand links could not be read safely",
            ),
            "read_product_brand_links",
        )),
        Err(error) if error.kind == PortErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(product_catalog_port_error(
            &port_context,
            error,
            "read_product_brand_links",
        )),
    }
}

fn require_product_bundle_read(ctx: &Context<'_>) -> Result<()> {
    require_commerce_permission(
        ctx,
        &[Permission::PRODUCTS_READ],
        "Permission denied: products:read required",
    )?;
    Ok(())
}

fn bundle_query_error(operation: &'static str, error: PortError) -> async_graphql::Error {
    tracing::error!(kind=?error.kind, operation, "Product Bundle GraphQL query failed");
    let (message, code, retryable) = match error.kind {
        PortErrorKind::Validation => ("Invalid bundle query", "BUNDLE_INVALID_QUERY", false),
        _ => (
            "Bundle data is temporarily unavailable",
            "BUNDLE_TEMPORARILY_UNAVAILABLE",
            true,
        ),
    };
    async_graphql::Error::new(message).extend_with(|_, extensions| {
        extensions.set("code", code);
        extensions.set("retryable", retryable);
    })
}

fn bundle_read_port(
    ctx: &Context<'_>,
    operation: &'static str,
) -> Result<std::sync::Arc<dyn rustok_product_bundles_ports::ProductBundlesReadPort>> {
    crate::graphql_runtime::selected_bundles_read_port(ctx).ok_or_else(|| {
        bundle_query_error(
            operation,
            PortError::unavailable(
                "product_bundle.read_provider_missing",
                "Product Bundles read provider is unavailable",
            ),
        )
    })
}

fn bundle_read_context(ctx: &Context<'_>, tenant: &TenantContext) -> Result<PortContext> {
    let auth = ctx.data::<rustok_api::AuthContext>()?;
    let request = ctx.data_opt::<RequestContext>();
    let mut context = PortContext::new(
        tenant.id.to_string(),
        PortActor::user(auth.user_id.to_string()),
        request
            .map(|r| r.locale.as_str())
            .unwrap_or(tenant.default_locale.as_str()),
        product_catalog_correlation_id(request),
    )
    .with_deadline(std::time::Duration::from_secs(2));
    context.channel = request.and_then(|r| r.channel_slug.clone());
    context.claims.push(Permission::PRODUCTS_READ.to_string());
    Ok(context)
}

async fn selected_bundle_read<T>(
    future: impl std::future::Future<Output = std::result::Result<T, PortError>>,
) -> std::result::Result<T, PortError> {
    tokio::time::timeout(std::time::Duration::from_secs(2), future)
        .await
        .map_err(|_| {
            PortError::timeout(
                "product_bundle.read_timeout",
                "Product bundle data is temporarily unavailable",
            )
        })?
}

pub(crate) fn valid_bundle_scope(
    bundle: &rustok_product_bundles_ports::BundleDto,
    tenant_id: Uuid,
) -> bool {
    let mut positions = std::collections::HashSet::new();
    let mut items = std::collections::HashSet::new();
    bundle.tenant_id == tenant_id
        && !bundle.id.is_nil()
        && bundle.items.iter().all(|item| {
            item.bundle_id == bundle.id
                && !item.id.is_nil()
                && !item.product_id.is_nil()
                && item.quantity > 0
                && item.position >= 0
                && items.insert(item.id)
                && positions.insert(item.position)
        })
}

fn bundle_read_mismatch(operation: &'static str) -> async_graphql::Error {
    bundle_query_error(
        operation,
        PortError::invariant_violation(
            "product_bundle.response_mismatch",
            "Product bundle read result is inconsistent",
        ),
    )
}

#[derive(InputObject, Default)]
pub struct StorefrontProductCatalogFilter {
    pub search: Option<String>,
    pub category_id: Option<Uuid>,
    /// Exact Product tag attachment, not a label or search term.
    pub tag_id: Option<Uuid>,
    /// Exact Brand membership; shared by the result grid and attribute counts.
    pub brand_id: Option<Uuid>,
    pub sort_by: Option<String>,
    pub sort_direction: Option<String>,
    /// Typed EAV filters, `code=value` entries; omitted means "no attribute filter".
    #[graphql(default)]
    pub attribute_filters: Vec<String>,
    /// Display currency of the catalog-card price snapshot (ISO 4217).
    pub currency_code: Option<String>,
    /// Inclusive exact decimal bound on the current catalog card's "from" price.
    pub min_price: Option<String>,
    pub max_price: Option<String>,
    /// Request an optional capability observation from the selected Product owner.
    pub probe_price_filter: Option<bool>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(InputObject, Default)]
pub struct AdminProductCatalogFilter {
    pub search: Option<String>,
    pub status: Option<String>,
    pub vendor: Option<String>,
    pub category_id: Option<Uuid>,
    pub sort_by: Option<String>,
    pub sort_direction: Option<String>,
    /// Typed EAV filters, `code=value` entries; omitted means "no attribute filter".
    #[graphql(default)]
    pub attribute_filters: Vec<String>,
    pub page: Option<u64>,
    pub per_page: Option<u64>,
}

#[derive(SimpleObject)]
pub struct AdminProductCatalogList {
    pub items: Vec<AdminProductCatalogItem>,
    pub total: u64,
    pub page: u64,
    pub per_page: u64,
    pub has_next: bool,
}

#[derive(SimpleObject)]
pub struct AdminProductCatalogItem {
    pub id: Uuid,
    pub status: GqlProductStatus,
    pub title: String,
    pub handle: String,
    pub seller_id: Option<String>,
    pub vendor: Option<String>,
    pub product_type: Option<String>,
    pub shipping_profile_slug: Option<String>,
    pub primary_category_id: Option<Uuid>,
    pub tags: Vec<String>,
    pub created_at: String,
    pub published_at: Option<String>,
}

/// One bucket of an enumerable storefront facet.
#[derive(SimpleObject)]
pub struct GqlStorefrontCatalogFacetValue {
    /// `code=<value>` value of this bucket: an option id for dictionary attributes, `true` or
    /// `false` for booleans.
    pub value: String,
    pub label: String,
    pub count: u64,
}

/// Storefront facet: bucket counts of one attribute under the current filter set.
#[derive(SimpleObject)]
pub struct GqlStorefrontCatalogFacet {
    pub code: String,
    pub label: String,
    /// Stored attribute value type, e.g. `select`.
    pub value_type: String,
    pub is_localized: bool,
    /// False when the value domain is unbounded (text, numeric, date): `values` stays empty and
    /// the storefront keeps its free-form input.
    pub is_enumerable: bool,
    pub is_truncated: bool,
    /// Products matching every other active facet that carry a value for this attribute.
    pub total_products: u64,
    pub values: Vec<GqlStorefrontCatalogFacetValue>,
}

impl From<StorefrontCatalogFacetValue> for GqlStorefrontCatalogFacetValue {
    fn from(value: StorefrontCatalogFacetValue) -> Self {
        Self {
            value: value.value,
            label: value.label,
            count: value.count,
        }
    }
}

impl From<StorefrontCatalogFacet> for GqlStorefrontCatalogFacet {
    fn from(facet: StorefrontCatalogFacet) -> Self {
        Self {
            code: facet.code,
            label: facet.label,
            value_type: facet.value_type,
            is_localized: facet.is_localized,
            is_enumerable: facet.is_enumerable,
            is_truncated: facet.is_truncated,
            total_products: facet.total_products,
            values: facet.values.into_iter().map(Into::into).collect(),
        }
    }
}

/// One bucket of an enumerable admin facet; same contract as the storefront bucket.
#[derive(SimpleObject)]
pub struct GqlAdminCatalogFacetValue {
    /// `code=<value>` value of this bucket: an option id for dictionary attributes, `true` or
    /// `false` for booleans.
    pub value: String,
    pub label: String,
    pub count: u64,
}

/// Admin facet: bucket counts of one attribute under the current admin filter set.
///
/// The counts cover every lifecycle status the admin list shows — drafts and archived rows
/// included — which is what separates an admin facet from its storefront counterpart.
#[derive(SimpleObject)]
pub struct GqlAdminCatalogFacet {
    pub code: String,
    pub label: String,
    /// Stored attribute value type, e.g. `select`.
    pub value_type: String,
    pub is_localized: bool,
    /// False when the value domain is unbounded (text, numeric, date): `values` stays empty.
    pub is_enumerable: bool,
    pub is_truncated: bool,
    /// Products matching every other active facet that carry a value for this attribute.
    pub total_products: u64,
    pub values: Vec<GqlAdminCatalogFacetValue>,
}

impl From<StorefrontCatalogFacetValue> for GqlAdminCatalogFacetValue {
    fn from(value: StorefrontCatalogFacetValue) -> Self {
        Self {
            value: value.value,
            label: value.label,
            count: value.count,
        }
    }
}

impl From<StorefrontCatalogFacet> for GqlAdminCatalogFacet {
    fn from(facet: StorefrontCatalogFacet) -> Self {
        Self {
            code: facet.code,
            label: facet.label,
            value_type: facet.value_type,
            is_localized: facet.is_localized,
            is_enumerable: facet.is_enumerable,
            is_truncated: facet.is_truncated,
            total_products: facet.total_products,
            values: facet.values.into_iter().map(Into::into).collect(),
        }
    }
}

pub(super) fn storefront_catalog_locale(
    ctx: &Context<'_>,
    requested: Option<&str>,
    tenant: &TenantContext,
) -> String {
    rustok_api::SiteLocaleAdmission::resolve(
        ctx.data_opt::<rustok_api::SiteLocaleAdmission>(),
        requested,
        ctx.data_opt::<RequestContext>()
            .map(|context| context.locale.as_str()),
        &tenant.default_locale,
    )
}

/// A curated, public Product card, not an administrative relation record.
#[derive(SimpleObject)]
#[graphql(name = "GqlStorefrontRelatedProduct")]
struct GqlStorefrontRelatedProduct {
    id: Uuid,
    title: String,
    handle: String,
    image: Option<super::GqlProductListImage>,
    price_from: Option<super::GqlProductListPrice>,
}

#[derive(Default, SimpleObject)]
struct GqlStorefrontProductRecommendations {
    related: Vec<GqlStorefrontRelatedProduct>,
    accessories: Vec<GqlStorefrontRelatedProduct>,
}

impl From<rustok_product_relations_ports::RelatedProductCard> for GqlStorefrontRelatedProduct {
    fn from(product: rustok_product_relations_ports::RelatedProductCard) -> Self {
        Self {
            id: product.id,
            title: product.title,
            handle: product.handle,
            image: product.image.map(Into::into),
            price_from: product.price_from.map(Into::into),
        }
    }
}

async fn load_storefront_recommendations(
    ctx: &Context<'_>,
    product_id: Uuid,
    locale: Option<String>,
    include_accessories: bool,
    currency_code: Option<String>,
) -> Result<GqlStorefrontProductRecommendations> {
    use rustok_api::graphql::require_modules_enabled;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
    let tenant = ctx.data::<TenantContext>()?;
    let request = ctx.data_opt::<RequestContext>();
    let locale = storefront_catalog_locale(ctx, locale.as_deref(), tenant);

    tokio::time::timeout_at(deadline, async {
        require_modules_enabled(ctx, &[PRODUCT_MODULE_SLUG, "product_relations"]).await?;
        require_catalog_channel_enabled(ctx).await?;
        if let Some(request) = request {
            if request.tenant_id != tenant.id {
                return Err(async_graphql::Error::new("Invalid storefront scope"));
            }
            if !catalog_channel_identity_available(ctx, request)
                .await
                .map_err(|_| {
                    async_graphql::Error::new("Related products are temporarily unavailable")
                })?
            {
                return Ok(GqlStorefrontProductRecommendations::default());
            }
        }
        let mut context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("commerce-storefront-product-relations"),
            locale,
            product_catalog_correlation_id(request),
        )
        .with_deadline(deadline.saturating_duration_since(tokio::time::Instant::now()));
        context.channel =
            request.and_then(crate::storefront_channel::public_channel_slug_from_request);
        let err = |error| {
            product_catalog_port_error(&context, error, "storefront_product_recommendations")
        };
        let owner = crate::graphql_runtime::selected_relations_read_port(ctx).ok_or_else(|| {
            err(PortError::unavailable(
                "product_relation.read_provider_missing",
                "Product Relations read provider is unavailable",
            ))
        })?;
        let pricing = if include_accessories {
            match (currency_code, request) {
                (Some(currency), Some(request)) if context.channel.is_some() => {
                    if let Some(channel_id) = request.channel_id.filter(|id| !id.is_nil()) {
                        let price_deadline = deadline
                            .checked_sub(std::time::Duration::from_millis(30))
                            .unwrap_or_else(tokio::time::Instant::now)
                            .min(
                                tokio::time::Instant::now() + std::time::Duration::from_millis(550),
                            );
                        let admitted = tokio::time::timeout_at(price_deadline, async {
                            require_module_enabled(ctx, "pricing").await.is_ok()
                                && catalog_channel_identity_available(ctx, request)
                                    .await
                                    .unwrap_or(false)
                        })
                        .await
                        .unwrap_or(false);
                        admitted.then_some(
                            rustok_product_relations_ports::RecommendationPriceScope {
                                currency_code: currency,
                                channel_id,
                            },
                        )
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        let expected_currency = pricing
            .as_ref()
            .map(|scope| scope.currency_code.trim().to_ascii_uppercase());
        let context =
            context.with_deadline(deadline.saturating_duration_since(tokio::time::Instant::now()));
        let result = owner
            .read_recommendations(
                context.clone(),
                rustok_product_relations_ports::ProductRecommendationsRequest {
                    product_id,
                    fallback_locale: tenant.default_locale.clone(),
                    include_accessories,
                    pricing,
                },
            )
            .await
            .map_err(|error| {
                product_catalog_port_error(&context, error, "storefront_product_recommendations")
            })?;
        let valid = |cards: &[rustok_product_relations_ports::RelatedProductCard]| {
            let ids = cards
                .iter()
                .map(|card| card.id)
                .collect::<std::collections::BTreeSet<_>>();
            cards.len() <= 8
                && ids.len() == cards.len()
                && ids.iter().all(|id| !id.is_nil() && *id != product_id)
                && cards.iter().all(|card| {
                    card.price_from.as_ref().is_none_or(|price| {
                        expected_currency.as_deref() == Some(price.currency_code.as_str())
                            && price.amount >= rust_decimal::Decimal::ZERO
                    })
                })
        };
        if result.tenant_id != tenant.id
            || result.product_id != product_id
            || (!include_accessories && !result.accessories.is_empty())
            || !valid(&result.related)
            || !valid(&result.accessories)
        {
            return Err(product_catalog_port_error(
                &context,
                PortError::invariant_violation(
                    "product_relation.recommendation_scope_invalid",
                    "Product recommendation scope is inconsistent",
                ),
                "storefront_product_recommendations",
            ));
        }
        Ok(GqlStorefrontProductRecommendations {
            related: result.related.into_iter().map(Into::into).collect(),
            accessories: result.accessories.into_iter().map(Into::into).collect(),
        })
    })
    .await
    .map_err(|_| async_graphql::Error::new("Related products are temporarily unavailable"))?
}

#[derive(SimpleObject)]
struct GqlStorefrontCatalogBrandOption {
    id: Uuid,
    name: String,
}

#[derive(SimpleObject)]
struct GqlStorefrontCatalogBrandDirectory {
    entries: Vec<GqlStorefrontCatalogBrandOption>,
    has_more: bool,
}

#[derive(Default)]
pub struct ProductCatalogQuery;

#[Object]
impl ProductCatalogQuery {
    /// The optional Brand directory does not change the Product list's filters.
    async fn storefront_catalog_brands(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        search: Option<String>,
    ) -> Result<Option<GqlStorefrontCatalogBrandDirectory>> {
        const OPERATION: &str = "storefront_catalog_brands";
        let tenant = ctx.data::<TenantContext>()?;
        let request = ctx.data_opt::<RequestContext>();
        let locale = storefront_catalog_locale(ctx, locale.as_deref(), tenant);
        let mut context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("commerce-storefront-graphql"),
            &locale,
            product_catalog_correlation_id(request),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        context.channel = request.and_then(|r| r.channel_slug.clone());
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let admitted = async {
                require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
                require_catalog_channel_enabled(ctx).await?;
                admit_storefront_brand_scope(ctx, tenant, request, &context, OPERATION).await
            }
            .await;
            if let Err(error) = admitted {
                let code = error
                    .extensions
                    .as_ref()
                    .and_then(|values| values.get("code"));
                if code == Some(&async_graphql::Value::from("MODULE_NOT_ENABLED")) {
                    return Ok(None);
                }
                return Err(error);
            }

            let owner = crate::graphql_runtime::selected_brand_read_port(ctx).ok_or_else(|| {
                product_catalog_port_error(&context, missing_brand_provider(), OPERATION)
            })?;
            let snapshot = owner
                .storefront_directory(context.clone(), search)
                .await
                .map_err(|error| product_catalog_port_error(&context, error, OPERATION))?;
            let directory = snapshot.directory;
            let mut seen = std::collections::HashSet::new();
            let limit = rustok_brand_ports::STOREFRONT_BRAND_DIRECTORY_LIMIT;
            if snapshot.tenant_id != tenant.id
                || directory.entries.len() > limit
                || (directory.has_more && directory.entries.len() != limit)
                || directory.entries.iter().any(|entry| {
                    entry.id.is_nil() || entry.name.trim().is_empty() || !seen.insert(entry.id)
                })
            {
                return Err(product_catalog_port_error(
                    &context,
                    brand_read_mismatch(),
                    OPERATION,
                ));
            }
            Ok(Some(GqlStorefrontCatalogBrandDirectory {
                entries: directory
                    .entries
                    .into_iter()
                    .map(|entry| GqlStorefrontCatalogBrandOption {
                        id: entry.id,
                        name: entry.name,
                    })
                    .collect(),
                has_more: directory.has_more,
            }))
        })
        .await
        .map_err(|_| {
            product_catalog_port_error(
                &context,
                PortError::timeout(
                    "brand.directory_timeout",
                    "Brand directory read exceeded its request budget",
                ),
                OPERATION,
            )
        })?
    }

    async fn storefront_product_catalog(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        filter: Option<StorefrontProductCatalogFilter>,
        // Exact Product-owned brand membership, including non-primary assignments.
        brand_id: Option<Uuid>,
    ) -> Result<GqlProductList> {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let tenant = ctx.data::<TenantContext>()?;
        let request_context = ctx.data_opt::<RequestContext>();
        let requested_locale = storefront_catalog_locale(ctx, locale.as_deref(), tenant);
        let public_channel_slug = request_context
            .and_then(|context| context.channel_slug.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.to_ascii_lowercase());
        let port_context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("commerce-storefront-graphql"),
            requested_locale.as_str(),
            product_catalog_correlation_id(request_context),
        );
        let filter = filter.unwrap_or_default();
        let brand_id = match (brand_id, filter.brand_id) {
            (Some(argument), Some(input)) if argument != input => {
                return Err(product_catalog_port_error(
                    &port_context,
                    PortError::validation(
                        "product.conflicting_brand_scope",
                        "Conflicting Brand filters",
                    ),
                    "storefront_product_catalog",
                ));
            }
            (argument, input) => argument.or(input),
        };
        let mut port_context = match public_channel_slug.as_deref() {
            Some(channel) => port_context.with_channel(channel),
            None => port_context,
        };
        port_context.traceparent = ctx
            .data_opt::<axum::http::HeaderMap>()
            .and_then(rustok_api::extract_traceparent)
            .map(str::to_owned);
        let timeout = || {
            product_catalog_port_error(
                &port_context,
                PortError::timeout(
                    "product.storefront_read_timeout",
                    "Product storefront read exceeded its request budget",
                ),
                "storefront_product_catalog",
            )
        };
        let price_filter = StorefrontPriceFilter::from_wire(
            filter.currency_code.as_deref(),
            filter.min_price.as_deref(),
            filter.max_price.as_deref(),
        )
        .map_err(|error| {
            product_catalog_port_error(&port_context, error, "storefront_product_catalog_input")
        })?;
        // Scope admission and the one selected owner call spend the same resolver budget.
        let probe_price_filter = tokio::time::timeout_at(deadline, async {
            require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
            require_catalog_channel_enabled(ctx).await?;
            if let Some(brand_id) = brand_id {
                admit_storefront_catalog_brand(
                    ctx,
                    tenant,
                    request_context,
                    brand_id,
                    &port_context,
                )
                .await?;
            }
            let probe_requested = filter.probe_price_filter.unwrap_or(false);
            let admitted = if price_filter.is_some() {
                admit_storefront_price_filter(
                    ctx,
                    request_context,
                    &port_context,
                    "storefront_product_catalog",
                )
                .await?;
                probe_requested
            } else if probe_requested {
                // Keep this optional policy probe within a small fraction of the
                // catalog budget. Failed/missing policy cannot enable the form.
                matches!(
                    tokio::time::timeout(
                        std::time::Duration::from_millis(150),
                        admit_storefront_price_filter(
                            ctx,
                            request_context,
                            &port_context,
                            "storefront_product_catalog"
                        ),
                    )
                    .await,
                    Ok(Ok(()))
                )
            } else {
                false
            };
            Ok::<bool, async_graphql::Error>(admitted)
        })
        .await
        .map_err(|_| timeout())??;

        let page = filter.page.unwrap_or(1);
        let per_page = filter.per_page.unwrap_or(12);
        let list_query = StorefrontProductListQuery::try_new_with_attribute_filters(
            filter.search,
            filter.category_id,
            filter.sort_by,
            filter.sort_direction,
            filter.attribute_filters,
        )
        .map_err(|error| map_product_query_input_error(error, "storefront_product_catalog_input"))?
        .with_tag_id(filter.tag_id)
        .with_pagination(page, per_page)
        .with_price_filter(price_filter)
        .with_price_filter_probe(probe_price_filter)
        .with_currency_code(filter.currency_code)
        .map_err(|error| {
            map_product_query_input_error(error, "storefront_product_catalog_input")
        })?;

        let list_runtime = crate::graphql_runtime::selected_product_storefront_list_port(ctx)
            .ok_or_else(|| {
                product_catalog_port_error(
                    &port_context,
                    rustok_product_ports::ProductStorefrontCatalogListRuntime::missing_binding(),
                    "storefront_product_catalog",
                )
            })?;
        let owner_context = port_context
            .clone()
            .with_deadline(deadline.saturating_duration_since(tokio::time::Instant::now()));
        if owner_context.deadline_ms == Some(0) {
            return Err(timeout());
        }
        let products = tokio::time::timeout_at(
            deadline,
            list_runtime.list_filtered_published_products(
                owner_context,
                rustok_product_ports::FilteredPublishedProductsRequest {
                    brand_id,
                    locale: Some(requested_locale),
                    fallback_locale: Some(tenant.default_locale.clone()),
                    public_channel_slug,
                    query: list_query,
                },
            ),
        )
        .await
        .map_err(|_| timeout())?
        .map_err(|error| {
            product_catalog_port_error(&port_context, error, "storefront_product_catalog")
        })?;

        if products.applied_brand_id != brand_id {
            return Err(product_catalog_port_error(
                &port_context,
                PortError::unavailable(
                    "product.brand_scope_unconfirmed",
                    "Product did not confirm the requested brand scope",
                ),
                "storefront_product_catalog",
            ));
        }

        Ok(GqlProductList {
            price_filter_available: probe_price_filter
                .then(|| products.price_filter_available.unwrap_or(false)),
            total: products.total,
            page: products.page,
            per_page: products.per_page,
            has_next: products.has_next,
            items: products
                .items
                .into_iter()
                .map(|item| GqlProductListItem {
                    id: item.id,
                    status: item.status.into(),
                    title: item.title,
                    handle: item.handle,
                    seller_id: item.seller_id,
                    vendor: item.vendor,
                    product_type: item.product_type,
                    shipping_profile_slug: None,
                    tags: item.tags,
                    primary_image: item.primary_image.map(Into::into),
                    price_from: item.price_from.map(Into::into),
                    created_at: item.created_at.to_rfc3339(),
                    published_at: item.published_at.map(|value| value.to_rfc3339()),
                })
                .collect(),
        })
    }

    /// Bucket counts for typed EAV facets under the current storefront filter set.
    ///
    /// `facet_codes` lists the attribute codes to count; facets come back in that order. Each
    /// facet ignores its own selection, so the counts are drill-down numbers (OR inside one
    /// attribute, AND between attributes).
    async fn storefront_product_catalog_facets(
        &self,
        ctx: &Context<'_>,
        locale: Option<String>,
        filter: Option<StorefrontProductCatalogFilter>,
        #[graphql(default)] facet_codes: Vec<String>,
    ) -> Result<Vec<GqlStorefrontCatalogFacet>> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        require_catalog_channel_enabled(ctx).await?;

        let tenant = ctx.data::<TenantContext>()?;
        let request_context = ctx.data_opt::<RequestContext>();
        let requested_locale = storefront_catalog_locale(ctx, locale.as_deref(), tenant);
        let public_channel_slug = request_context
            .and_then(|context| context.channel_slug.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.to_ascii_lowercase());
        let filter = filter.unwrap_or_default();
        let brand_id = filter.brand_id;
        let mut list_query = StorefrontProductListQuery::try_new_with_attribute_filters(
            filter.search,
            filter.category_id,
            filter.sort_by,
            filter.sort_direction,
            filter.attribute_filters,
        )
        .map_err(|error| {
            map_product_query_input_error(error, "storefront_product_catalog_facets_input")
        })?
        .with_tag_id(filter.tag_id);

        let port_context = PortContext::new(
            tenant.id.to_string(),
            PortActor::service("commerce-storefront-graphql"),
            requested_locale.as_str(),
            product_catalog_correlation_id(request_context),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let port_context = match public_channel_slug.as_deref() {
            Some(channel) => port_context.with_channel(channel),
            None => port_context,
        };
        if let Some(brand_id) = brand_id {
            admit_storefront_catalog_brand(ctx, tenant, request_context, brand_id, &port_context)
                .await?;
        }
        let price_filter = StorefrontPriceFilter::from_wire(
            filter.currency_code.as_deref(),
            filter.min_price.as_deref(),
            filter.max_price.as_deref(),
        )
        .map_err(|error| {
            product_catalog_port_error(
                &port_context,
                error,
                "storefront_product_catalog_facets_input",
            )
        })?;
        if price_filter.is_some() {
            admit_storefront_price_filter(
                ctx,
                request_context,
                &port_context,
                "storefront_product_catalog_facets",
            )
            .await?;
            list_query = list_query
                .with_currency_code(filter.currency_code)
                .map_err(|error| {
                    map_product_query_input_error(error, "storefront_product_catalog_facets_input")
                })?
                .with_price_filter(price_filter.clone());
        }
        let product_read_port = crate::graphql_runtime::selected_product_catalog_read_port(ctx)
            .ok_or_else(|| {
                product_catalog_port_error(
                    &port_context,
                    PortError::unavailable(
                        "product.catalog_read_unavailable",
                        "Product read provider is unavailable",
                    ),
                    "storefront_product_catalog_facets",
                )
            })?;
        let facets = product_read_port
            .load_storefront_catalog_facets(
                port_context.clone(),
                StorefrontCatalogFacetsRequest {
                    brand_id,
                    locale: Some(requested_locale),
                    fallback_locale: Some(tenant.default_locale.clone()),
                    public_channel_slug,
                    query: list_query,
                    facet_codes,
                },
            )
            .await
            .map_err(|error| {
                product_catalog_port_error(
                    &port_context,
                    error,
                    "storefront_product_catalog_facets",
                )
            })?;

        if facets
            .iter()
            .any(|facet| facet.applied_brand_id != brand_id)
        {
            return Err(product_catalog_port_error(
                &port_context,
                PortError::unavailable(
                    "product.brand_scope_unconfirmed",
                    "Product did not confirm the requested brand scope",
                ),
                "storefront_product_catalog_facets",
            ));
        }
        if facets
            .iter()
            .any(|facet| facet.applied_price_filter != price_filter)
        {
            return Err(product_catalog_port_error(
                &port_context,
                PortError::unavailable(
                    "product.price_filter_unconfirmed",
                    "Product did not confirm the requested price filter",
                ),
                "storefront_product_catalog_facets",
            ));
        }
        Ok(facets.into_iter().map(Into::into).collect())
    }

    /// Bucket counts for typed EAV facets under the current admin filter set.
    ///
    /// `facet_codes` lists the attribute codes to count; facets come back in that order. The admin
    /// scope counts every lifecycle status the admin list shows, and pagination is ignored because
    /// facets describe the whole filtered catalog.
    async fn admin_product_catalog_facets(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        locale: Option<String>,
        filter: Option<AdminProductCatalogFilter>,
        #[graphql(default)] facet_codes: Vec<String>,
    ) -> Result<Vec<GqlAdminCatalogFacet>> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_LIST, Permission::PRODUCTS_READ],
            "Permission denied: products:list or products:read required",
        )?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;

        let tenant = ctx.data::<TenantContext>()?;
        let request_context = ctx.data_opt::<RequestContext>();
        let requested_locale = locale
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or_else(|| request_context.map(|context| context.locale.clone()))
            .unwrap_or_else(|| tenant.default_locale.clone());
        let filter = filter.unwrap_or_default();
        let vendor = filter
            .vendor
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let list_query = AdminProductListQuery::try_from_transport_with_attribute_filters(
            filter.search,
            filter.status,
            filter.category_id.map(|value| value.to_string()),
            filter.sort_by,
            filter.sort_direction,
            filter.attribute_filters,
        )
        .map_err(|error| {
            map_product_query_input_error(error, "admin_product_catalog_facets_input")
        })?;

        let port_context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            requested_locale.as_str(),
            product_catalog_correlation_id(request_context),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let port_context = match request_context.and_then(|context| context.channel_slug.as_deref())
        {
            Some(channel) => port_context.with_channel(channel),
            None => port_context,
        };
        let product_read_port = crate::graphql_runtime::selected_product_catalog_read_port(ctx)
            .ok_or_else(|| {
                product_catalog_port_error(
                    &port_context,
                    PortError::unavailable(
                        "product.catalog_read_unavailable",
                        "Product read provider is unavailable",
                    ),
                    "admin_product_catalog_facets",
                )
            })?;
        let facets = product_read_port
            .load_admin_catalog_facets(
                port_context.clone(),
                rustok_product_ports::AdminCatalogFacetsRequest {
                    locale: Some(requested_locale),
                    fallback_locale: Some(tenant.default_locale.clone()),
                    query: list_query,
                    vendor,
                    facet_codes,
                },
            )
            .await
            .map_err(|error| {
                product_catalog_port_error(&port_context, error, "admin_product_catalog_facets")
            })?;

        Ok(facets.into_iter().map(Into::into).collect())
    }

    async fn admin_product_catalog(
        &self,
        ctx: &Context<'_>,
        tenant_id: Uuid,
        locale: Option<String>,
        filter: Option<AdminProductCatalogFilter>,
    ) -> Result<AdminProductCatalogList> {
        require_module_enabled(ctx, PRODUCT_MODULE_SLUG).await?;
        let auth = require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_LIST, Permission::PRODUCTS_READ],
            "Permission denied: products:list or products:read required",
        )?;
        let tenant_id = product_query_tenant(ctx, tenant_id)?;

        let tenant = ctx.data::<TenantContext>()?;
        let request_context = ctx.data_opt::<RequestContext>();
        let requested_locale = locale
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or_else(|| request_context.map(|context| context.locale.clone()))
            .unwrap_or_else(|| tenant.default_locale.clone());
        let filter = filter.unwrap_or_default();
        let vendor = filter
            .vendor
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let page = filter.page.unwrap_or(1);
        let per_page = filter.per_page.unwrap_or(24);
        if page == 0 || per_page == 0 || per_page > 100 {
            return Err(map_product_query_input_error(
                rustok_product_ports::ProductQueryInputError(
                    "page must be at least 1 and per_page must be between 1 and 100".to_string(),
                ),
                "admin_product_catalog",
            ));
        }
        let list_query = AdminProductListQuery::try_from_transport_with_attribute_filters(
            filter.search,
            filter.status,
            filter.category_id.map(|value| value.to_string()),
            filter.sort_by,
            filter.sort_direction,
            filter.attribute_filters,
        )
        .map_err(|error| map_product_query_input_error(error, "admin_product_catalog_input"))?;

        let port_context = PortContext::new(
            tenant_id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            requested_locale.as_str(),
            product_catalog_correlation_id(request_context),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let port_context = match request_context.and_then(|context| context.channel_slug.as_deref())
        {
            Some(channel) => port_context.with_channel(channel),
            None => port_context,
        };
        let product_read_port = crate::graphql_runtime::selected_product_catalog_read_port(ctx)
            .ok_or_else(|| {
                product_catalog_port_error(
                    &port_context,
                    PortError::unavailable(
                        "product.catalog_read_unavailable",
                        "Product read provider is unavailable",
                    ),
                    "admin_product_catalog",
                )
            })?;
        let products = product_read_port
            .list_admin_products(
                port_context.clone(),
                rustok_product_ports::AdminProductsRequest {
                    locale: Some(requested_locale),
                    fallback_locale: Some(tenant.default_locale.clone()),
                    query: list_query,
                    raw_status: None,
                    vendor,
                    product_type: None,
                    empty_missing_title: false,
                    page,
                    per_page,
                },
            )
            .await
            .map_err(|error| {
                product_catalog_port_error(&port_context, error, "admin_product_catalog")
            })?;

        Ok(AdminProductCatalogList {
            total: products.total,
            page: products.page,
            per_page: products.per_page,
            has_next: products.has_next,
            items: products
                .items
                .into_iter()
                .map(|item| AdminProductCatalogItem {
                    id: item.id,
                    status: item.status.into(),
                    title: item.title,
                    handle: item.handle,
                    seller_id: item.seller_id,
                    vendor: item.vendor,
                    product_type: item.product_type,
                    shipping_profile_slug: item.shipping_profile_slug,
                    primary_category_id: item.primary_category_id,
                    tags: item.tags,
                    created_at: item.created_at.to_rfc3339(),
                    published_at: item.published_at.map(|value| value.to_rfc3339()),
                })
                .collect(),
        })
    }

    /// Ordered, visible targets of the public Product's Related group.
    async fn storefront_related_products(
        &self,
        ctx: &Context<'_>,
        product_id: Uuid,
        locale: Option<String>,
    ) -> Result<Vec<GqlStorefrontRelatedProduct>> {
        load_storefront_recommendations(ctx, product_id, locale, false, None)
            .await
            .map(|result| result.related)
    }

    /// Separate merchant-curated Related and Accessory groups.
    async fn storefront_product_recommendations(
        &self,
        ctx: &Context<'_>,
        product_id: Uuid,
        locale: Option<String>,
        currency_code: Option<String>,
    ) -> Result<GqlStorefrontProductRecommendations> {
        load_storefront_recommendations(ctx, product_id, locale, true, currency_code).await
    }

    async fn product_relations(
        &self,
        ctx: &Context<'_>,
        product_id: Uuid,
        relation_type: Option<GqlRelationType>,
    ) -> Result<Vec<GqlProductRelation>> {
        require_module_enabled(ctx, "product_relations").await?;
        require_commerce_permission(
            ctx,
            &[Permission::PRODUCTS_READ],
            "Permission denied: products:read required",
        )?;
        let tenant = ctx.data::<TenantContext>()?;
        let owner = crate::graphql_runtime::selected_relations_read_port(ctx).ok_or_else(|| {
            async_graphql::Error::new("Product relations are temporarily unavailable")
        })?;
        let auth = ctx.data::<rustok_api::AuthContext>()?;
        let request = ctx.data_opt::<rustok_api::RequestContext>();
        let port_context = PortContext::new(
            tenant.id.to_string(),
            PortActor::user(auth.user_id.to_string()),
            request
                .map(|r| r.locale.as_str())
                .unwrap_or(tenant.default_locale.as_str()),
            product_catalog_correlation_id(request),
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let expected_type: Option<rustok_product_relations_ports::RelationType> =
            relation_type.map(Into::into);
        let relations = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            owner.list_relations(
                port_context,
                rustok_product_relations_ports::ListProductRelationsRequest {
                    product_id,
                    relation_type: expected_type.clone(),
                },
            ),
        )
        .await
        .map_err(|_| async_graphql::Error::new("Product relations are temporarily unavailable"))?
        .map_err(|error| {
            tracing::warn!(kind=?error.kind, "Product relation GraphQL query failed");
            async_graphql::Error::new("Product relations are temporarily unavailable")
        })?;
        if relations.iter().any(|item| {
            item.tenant_id != tenant.id
                || item.product_id != product_id
                || item.related_product_id.is_nil()
                || item.related_product_id == product_id
                || expected_type
                    .as_ref()
                    .is_some_and(|expected| item.relation_type != *expected)
        }) {
            return Err(async_graphql::Error::new(
                "Product relations are temporarily unavailable",
            ));
        }
        let mut groups = std::collections::BTreeMap::<String, Vec<i32>>::new();
        let mut ids = std::collections::BTreeSet::new();
        for item in &relations {
            if item.id.is_nil() || !ids.insert(item.id) {
                return Err(async_graphql::Error::new(
                    "Product relations are temporarily unavailable",
                ));
            }
            groups
                .entry(item.relation_type.as_str().to_owned())
                .or_default()
                .push(item.position);
        }
        if groups.values_mut().any(|positions| {
            positions.sort_unstable();
            positions
                .iter()
                .enumerate()
                .any(|(index, position)| i32::try_from(index).ok() != Some(*position))
        }) {
            return Err(async_graphql::Error::new(
                "Product relation order is inconsistent",
            ));
        }
        relations
            .into_iter()
            .map(TryInto::try_into)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| {
                tracing::error!(%error, "Product relation cannot be represented by GraphQL");
                async_graphql::Error::new("Product relation is unavailable through GraphQL")
            })
    }

    async fn brand(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<super::GqlBrand>> {
        require_module_enabled(ctx, "brand").await?;
        let tenant = ctx.data::<TenantContext>()?;
        let service = brand_read_port(ctx)?;
        let context = brand_read_context(ctx, tenant, locale.as_deref());
        let brand = selected_brand_read(service.get_brand(context, id, locale))
            .await
            .map_err(brand_query_error)?
            .ok_or_else(|| {
                brand_query_error(PortError::not_found(
                    "brand.not_found",
                    "Brand was not found",
                ))
            })?;
        if !valid_brand_scope(&brand, tenant.id) || brand.id != id {
            return Err(brand_query_error(brand_read_mismatch()));
        }
        Ok(Some(brand.into()))
    }

    async fn brand_by_slug(
        &self,
        ctx: &Context<'_>,
        slug: String,
        locale: Option<String>,
    ) -> Result<Option<super::GqlBrand>> {
        require_module_enabled(ctx, "brand").await?;
        let tenant = ctx.data::<TenantContext>()?;
        let service = brand_read_port(ctx)?;
        let context = brand_read_context(ctx, tenant, locale.as_deref());
        let expected = slug.trim().to_lowercase();
        let brand = selected_brand_read(service.get_brand_by_slug(context, slug, locale))
            .await
            .map_err(brand_query_error)?;
        if brand
            .as_ref()
            .is_some_and(|brand| !valid_brand_scope(brand, tenant.id) || brand.slug != expected)
        {
            return Err(brand_query_error(brand_read_mismatch()));
        }
        Ok(brand.map(Into::into))
    }

    async fn brands(
        &self,
        ctx: &Context<'_>,
        filter: Option<super::GqlBrandFilter>,
        page: Option<u64>,
        per_page: Option<u64>,
        locale: Option<String>,
    ) -> Result<super::GqlBrandListResponse> {
        require_module_enabled(ctx, "brand").await?;
        let tenant = ctx.data::<TenantContext>()?;
        let service = brand_read_port(ctx)?;
        let context = brand_read_context(ctx, tenant, locale.as_deref());
        let f = filter.unwrap_or_default();
        let active = f.is_active;
        let page = page.unwrap_or(1).max(1);
        let per_page = match per_page.unwrap_or(20) {
            0 => 20,
            value => value.min(100),
        };
        let response = selected_brand_read(service.list_brands(
            context,
            rustok_brand_ports::BrandFilter {
                search: f.search,
                is_active: active,
                category_id: f.category_id,
            },
            page,
            per_page,
            locale,
        ))
        .await
        .map_err(brand_query_error)?;
        let remaining = response
            .total
            .saturating_sub(page.saturating_sub(1).saturating_mul(per_page));
        if response.page != page
            || response.per_page != per_page
            || response.items.len() as u64 > remaining.min(per_page)
            || !valid_brand_batch(&response.items, tenant.id, |brand| {
                active.is_none_or(|active| brand.is_active == active)
            })
        {
            return Err(brand_query_error(brand_read_mismatch()));
        }
        Ok(super::GqlBrandListResponse {
            items: response.items.into_iter().map(Into::into).collect(),
            total: response.total,
            page: response.page,
            per_page: response.per_page,
        })
    }

    async fn product_brand(
        &self,
        ctx: &Context<'_>,
        product_id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<super::GqlBrand>> {
        require_module_enabled(ctx, "brand").await?;
        let tenant = ctx.data::<TenantContext>()?;
        let links = read_product_brand_links(ctx, tenant, product_id, locale.as_deref()).await?;
        let mut primary = links.iter().filter(|link| link.is_primary);
        let Some(link) = primary.next() else {
            return Ok(None);
        };
        if link.brand_id.is_nil() || primary.next().is_some() {
            return Err(brand_query_error(brand_read_mismatch()));
        }
        let service = brand_read_port(ctx)?;
        let context = brand_read_context(ctx, tenant, locale.as_deref());
        let brand = selected_brand_read(service.get_brand(context, link.brand_id, locale))
            .await
            .map_err(brand_query_error)?;
        if brand
            .as_ref()
            .is_some_and(|brand| !valid_brand_scope(brand, tenant.id) || brand.id != link.brand_id)
        {
            return Err(brand_query_error(brand_read_mismatch()));
        }
        Ok(brand.map(Into::into))
    }

    async fn product_brands(
        &self,
        ctx: &Context<'_>,
        product_id: Uuid,
        locale: Option<String>,
    ) -> Result<Vec<super::GqlProductBrand>> {
        require_module_enabled(ctx, "brand").await?;
        let tenant = ctx.data::<TenantContext>()?;
        let links = read_product_brand_links(ctx, tenant, product_id, locale.as_deref()).await?;
        if links.is_empty() {
            return Ok(Vec::new());
        }
        let brand_ids: Vec<Uuid> = links.iter().map(|link| link.brand_id).collect();
        let scope: std::collections::HashSet<_> = brand_ids.iter().copied().collect();
        if scope.len() != brand_ids.len() || scope.contains(&Uuid::nil()) {
            return Err(brand_query_error(brand_read_mismatch()));
        }
        let service = brand_read_port(ctx)?;
        let context = brand_read_context(ctx, tenant, locale.as_deref());
        let brands = selected_brand_read(service.get_brands_batch(context, brand_ids, locale))
            .await
            .map_err(brand_query_error)?;
        if !valid_brand_batch(&brands, tenant.id, |brand| scope.contains(&brand.id)) {
            return Err(brand_query_error(brand_read_mismatch()));
        }
        let mut brands_map: std::collections::HashMap<_, _> =
            brands.into_iter().map(|brand| (brand.id, brand)).collect();
        Ok(links
            .into_iter()
            .map(|link| super::GqlProductBrand {
                brand_id: link.brand_id,
                is_primary: link.is_primary,
                role: link.role,
                position: link.position,
                brand: brands_map.remove(&link.brand_id).map(Into::into),
            })
            .collect())
    }

    async fn category_brands(
        &self,
        ctx: &Context<'_>,
        category_id: Uuid,
        locale: Option<String>,
    ) -> Result<Vec<super::GqlBrand>> {
        require_module_enabled(ctx, "brand").await?;
        let tenant = ctx.data::<TenantContext>()?;
        let service = brand_read_port(ctx)?;
        let context = brand_read_context(ctx, tenant, locale.as_deref());
        let brands =
            selected_brand_read(service.list_brands_for_category(context, category_id, locale))
                .await
                .map_err(brand_query_error)?;
        if !valid_brand_batch(&brands, tenant.id, |brand| brand.is_active) {
            return Err(brand_query_error(brand_read_mismatch()));
        }
        Ok(brands.into_iter().map(Into::into).collect())
    }

    async fn bundle(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        locale: Option<String>,
    ) -> Result<Option<super::GqlBundle>> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_product_bundle_read(ctx)?;
        let tenant = ctx.data::<TenantContext>()?;
        let operation = "bundle";
        let service = bundle_read_port(ctx, operation)?;
        let context = bundle_read_context(ctx, tenant)?;
        match selected_bundle_read(service.get_bundle(context, id, locale)).await {
            Ok(bundle) if valid_bundle_scope(&bundle, tenant.id) && bundle.id == id => {
                Ok(Some(bundle.into()))
            }
            Ok(_) => Err(bundle_read_mismatch(operation)),
            Err(error) if error.kind == PortErrorKind::NotFound => Ok(None),
            Err(error) => Err(bundle_query_error("bundle", error)),
        }
    }

    async fn bundle_by_slug(
        &self,
        ctx: &Context<'_>,
        slug: String,
        locale: Option<String>,
    ) -> Result<Option<super::GqlBundle>> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_product_bundle_read(ctx)?;
        let tenant = ctx.data::<TenantContext>()?;
        let operation = "bundle_by_slug";
        let service = bundle_read_port(ctx, operation)?;
        let context = bundle_read_context(ctx, tenant)?;
        let expected_slug = slug.trim().to_lowercase();
        match selected_bundle_read(service.get_bundle_by_slug(context, slug, locale)).await {
            Ok(bundle)
                if valid_bundle_scope(&bundle, tenant.id) && bundle.slug == expected_slug =>
            {
                Ok(Some(bundle.into()))
            }
            Ok(_) => Err(bundle_read_mismatch(operation)),
            Err(error) if error.kind == PortErrorKind::NotFound => Ok(None),
            Err(error) => Err(bundle_query_error("bundle_by_slug", error)),
        }
    }

    async fn bundles(
        &self,
        ctx: &Context<'_>,
        filter: Option<super::GqlBundleFilter>,
        page: Option<u64>,
        per_page: Option<u64>,
        locale: Option<String>,
    ) -> Result<super::GqlBundleListResponse> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_product_bundle_read(ctx)?;
        let tenant = ctx.data::<TenantContext>()?;
        let operation = "bundles";
        let service = bundle_read_port(ctx, operation)?;
        let context = bundle_read_context(ctx, tenant)?;
        let requested_page = page.unwrap_or(1);
        let requested_size = per_page.unwrap_or(20);
        let res = selected_bundle_read(service.list_bundles(
            context,
            rustok_product_bundles_ports::dto::BundleFilter {
                search: filter.as_ref().and_then(|f| f.search.clone()),
                status: filter.as_ref().and_then(|f| f.status.clone()),
                bundle_type: filter.as_ref().and_then(|f| f.bundle_type.clone()),
                owner_product_id: filter.as_ref().and_then(|f| f.product_id),
            },
            requested_page,
            requested_size,
            locale,
        ))
        .await
        .map_err(|error| bundle_query_error("bundles", error))?;

        let mut ids = std::collections::HashSet::new();
        if res.page != requested_page.max(1)
            || res.per_page != requested_size.clamp(1, 100)
            || res.items.len() as u64 > res.per_page
            || res.items.len() as u64 > res.total
            || (res.page > res.total.div_ceil(res.per_page) && !res.items.is_empty())
            || res.items.iter().any(|bundle| {
                !valid_bundle_scope(bundle, tenant.id)
                    || !ids.insert(bundle.id)
                    || filter.as_ref().is_some_and(|f| {
                        f.product_id
                            .is_some_and(|product| bundle.bundle_product_id != Some(product))
                            || f.status.as_ref().is_some_and(|status| {
                                bundle.status != status.trim().to_ascii_lowercase()
                            })
                            || f.bundle_type.as_ref().is_some_and(|kind| {
                                bundle.bundle_type != kind.trim().to_ascii_lowercase()
                            })
                    })
            })
        {
            return Err(bundle_read_mismatch(operation));
        }
        Ok(super::GqlBundleListResponse {
            items: res.items.into_iter().map(Into::into).collect(),
            total: res.total,
            page: res.page,
            per_page: res.per_page,
        })
    }

    /// Returns the zero-or-one Bundle owned by the Product. A Product appearing as a component in
    /// another Bundle does not appear here.
    async fn product_bundles(
        &self,
        ctx: &Context<'_>,
        product_id: Uuid,
        locale: Option<String>,
    ) -> Result<Vec<super::GqlBundle>> {
        require_module_enabled(ctx, "product_bundles").await?;
        require_product_bundle_read(ctx)?;
        let tenant = ctx.data::<TenantContext>()?;
        let operation = "product_bundles";
        let service = bundle_read_port(ctx, operation)?;
        let context = bundle_read_context(ctx, tenant)?;
        let owned_bundle =
            selected_bundle_read(service.get_owned_bundle_for_product(context, product_id, locale))
                .await
                .map_err(|error| bundle_query_error("product_bundles", error))?;
        if owned_bundle.as_ref().is_some_and(|bundle| {
            !valid_bundle_scope(bundle, tenant.id) || bundle.bundle_product_id != Some(product_id)
        }) {
            return Err(bundle_read_mismatch(operation));
        }
        // This GraphQL field is list-shaped, but its canonical value is the Product-owned bundle
        // (zero or one), never reverse component usage.
        Ok(owned_bundle.into_iter().map(Into::into).collect())
    }
}
