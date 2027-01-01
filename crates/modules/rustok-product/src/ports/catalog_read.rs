use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::dto::ProductResponse;
use crate::entities::product_variant;
use crate::index_channel_visibility::canonical_channel_slug;
use crate::{
    AdminProductList, StorefrontCatalogFacet, StorefrontProductList, StorefrontProductListQueryExt,
};
use rustok_product_ports::{
    LIST_FILTERED_PUBLISHED_PRODUCTS_OPERATION, MAX_PUBLISHED_PRODUCTS_PER_PAGE,
    StorefrontProductCardDetails, StorefrontProductCardDetailsRequest, StorefrontProductListQuery,
};

use super::diagnostics::{
    parse_port_tenant_id, product_error_to_port_error, product_storage_error,
    product_variant_not_found,
};
use super::types::{
    AdminCatalogFacetsRequest, AdminProductsRequest, FilteredPublishedProductsRequest,
    LegacyAdminProductsRequest, LegacyStorefrontProductList, LegacyStorefrontProductsRequest,
    ProductProjectionRequest, PublishedProductsRequest, StorefrontCatalogFacetsRequest,
    StorefrontProductProjectionRequest, StorefrontProductProjectionSubject,
    StorefrontVariantProductProjectionRequest, VariantProductProjectionRequest,
    validate_admin_products_request, validate_legacy_admin_products_request,
    validate_legacy_storefront_products_request, validate_published_products_request,
};

const READ_PRODUCT_PROJECTION_OPERATION: &str = "read_product_projection";
const READ_VARIANT_PRODUCT_PROJECTION_OPERATION: &str = "read_variant_product_projection";
const READ_STOREFRONT_PRODUCT_PROJECTION_OPERATION: &str = "read_storefront_product_projection";
const LIST_PUBLISHED_PRODUCTS_OPERATION: &str = "list_published_products";
const LOAD_STOREFRONT_CATALOG_FACETS_OPERATION: &str = "load_storefront_catalog_facets";
const LOAD_ADMIN_CATALOG_FACETS_OPERATION: &str = "load_admin_catalog_facets";
const LIST_LEGACY_STOREFRONT_PRODUCTS_OPERATION: &str = "list_legacy_storefront_products";
const LIST_ADMIN_PRODUCTS_OPERATION: &str = "list_admin_products";
const LIST_LEGACY_ADMIN_PRODUCTS_OPERATION: &str = "list_legacy_admin_products";

fn map_storefront_detail_error(
    context: &PortContext,
    operation: &'static str,
    error: crate::error::CommerceError,
) -> PortError {
    use crate::error::CommerceError;
    use crate::services::catalog::helpers::is_catalog_read_sql_timeout;
    match &error {
        CommerceError::Database(cause) if is_catalog_read_sql_timeout(cause) => PortError::timeout(
            "product.storefront_detail_deadline",
            "Product storefront detail deadline elapsed",
        ),
        _ => product_error_to_port_error(context, operation, error),
    }
}

pub use rustok_product_ports::ProductCatalogReadPort;

#[async_trait]
impl rustok_product_ports::ProductStorefrontCategoryReadPort for crate::CatalogService {
    async fn resolve_storefront_category_subtree(
        &self,
        context: PortContext,
        root: Uuid,
    ) -> Result<Vec<Uuid>, PortError> {
        use crate::error::CommerceError;
        use crate::services::catalog::helpers::{
            begin_catalog_read_snapshot, catalog_sql_deadline, is_catalog_read_sql_timeout,
        };

        const OPERATION: &str = "resolve_storefront_category_subtree";
        let started = std::time::Instant::now();
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, OPERATION)?;
        if root.is_nil() {
            return Err(PortError::validation(
                "product.storefront_category_invalid",
                "A non-nil Product category identity is required",
            ));
        }

        let sql_deadline = catalog_sql_deadline(started, context.deadline_ms);
        let map_read_error = |error| match &error {
            CommerceError::Database(error) if is_catalog_read_sql_timeout(error) => {
                PortError::timeout(
                    "product.storefront_category_deadline",
                    "Product category subtree deadline elapsed",
                )
            }
            _ => product_error_to_port_error(&context, OPERATION, error),
        };
        let tx = begin_catalog_read_snapshot(self.database())
            .await
            .map_err(|error| map_read_error(error.into()))?;
        let result = self
            .storefront_category_subtree_on(&tx, tenant_id, root, Some(&context), sql_deadline)
            .await;
        tx.rollback()
            .await
            .map_err(|error| map_read_error(error.into()))?;
        let ids = result.map_err(map_read_error)?;
        if sql_deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            return Err(PortError::timeout(
                "product.storefront_category_deadline",
                "Product category subtree deadline elapsed",
            ));
        }
        Ok(ids)
    }
}

// ── CatalogService adapter ──────────────────────────────────────────

#[async_trait]
impl ProductCatalogReadPort for crate::CatalogService {
    async fn read_product_projection(
        &self,
        context: PortContext,
        request: ProductProjectionRequest,
    ) -> Result<ProductResponse, PortError> {
        let owner_operation = READ_PRODUCT_PROJECTION_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let locale = request.locale.as_deref().unwrap_or(context.locale.as_str());
        self.get_product_for_catalog_read(
            tenant_id,
            request.product_id,
            locale,
            request.fallback_locale.as_deref(),
            None,
            &context,
        )
        .await
        .map_err(|error| product_error_to_port_error(&context, owner_operation, error))
    }

    async fn read_variant_product_projection(
        &self,
        context: PortContext,
        request: VariantProductProjectionRequest,
    ) -> Result<ProductResponse, PortError> {
        let owner_operation = READ_VARIANT_PRODUCT_PROJECTION_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let variant = product_variant::Entity::find_by_id(request.variant_id)
            .filter(product_variant::Column::TenantId.eq(tenant_id))
            .one(self.database())
            .await
            .map_err(|error| product_storage_error(&context, owner_operation, error))?
            .ok_or_else(|| {
                product_variant_not_found(&context, owner_operation, request.variant_id)
            })?;
        let locale = request.locale.as_deref().unwrap_or(context.locale.as_str());

        self.get_product_for_catalog_read(
            tenant_id,
            variant.product_id,
            locale,
            request.fallback_locale.as_deref(),
            None,
            &context,
        )
        .await
        .map_err(|error| product_error_to_port_error(&context, owner_operation, error))
    }

    async fn list_published_products(
        &self,
        context: PortContext,
        request: PublishedProductsRequest,
    ) -> Result<StorefrontProductList, PortError> {
        let owner_operation = LIST_PUBLISHED_PRODUCTS_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        validate_published_products_request(&context, owner_operation, &request)?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let locale = request.locale.as_deref().unwrap_or(context.locale.as_str());
        self.list_published_products_with_locale_fallback(
            tenant_id,
            locale,
            request.fallback_locale.as_deref(),
            request.public_channel_slug.as_deref(),
            request.page,
            request.per_page,
        )
        .await
        .map_err(|error| product_error_to_port_error(&context, owner_operation, error))
    }

    async fn list_filtered_published_products(
        &self,
        context: PortContext,
        request: FilteredPublishedProductsRequest,
    ) -> Result<StorefrontProductList, PortError> {
        let started = std::time::Instant::now();
        let owner_operation = LIST_FILTERED_PUBLISHED_PRODUCTS_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let locale = request.locale.as_deref().unwrap_or(context.locale.as_str());
        let currencies = request.query.currency_code.clone();
        let apply_external_after_page =
            self.storefront_card_price_port.is_some() && request.query.price_filter.is_none();
        let mut page = crate::CatalogService::list_published_products_in_brand_scope(
            self,
            tenant_id,
            locale,
            request.fallback_locale.as_deref(),
            request.public_channel_slug.as_deref(),
            request.query,
            request.brand_id,
            Some(&context),
        )
        .await
        .map_err(|error| match &error {
            crate::error::CommerceError::Database(error)
                if crate::services::catalog::helpers::is_catalog_read_sql_timeout(error) =>
            {
                PortError::timeout(
                    "product.storefront_list_sql_deadline",
                    "Product storefront list SQL deadline elapsed",
                )
            }
            _ => product_error_to_port_error(&context, owner_operation, error),
        })?;
        if apply_external_after_page && !page.items.is_empty() {
            let channel = request.public_channel_slug.as_deref().ok_or_else(|| {
                PortError::validation(
                    "product.storefront_card_pricing_channel_required",
                    "storefront pricing requires a public channel",
                )
            })?;
            let prices = self
                .read_external_storefront_prices(
                    &context,
                    started,
                    channel.to_owned(),
                    page.items.iter().map(|item| item.id).collect(),
                    currencies,
                )
                .await?;
            for (item, price) in page.items.iter_mut().zip(prices) {
                item.price_from = price;
            }
        }
        Ok(page)
    }

    async fn load_storefront_product_card_details(
        &self,
        context: PortContext,
        request: StorefrontProductCardDetailsRequest,
    ) -> Result<Vec<StorefrontProductCardDetails>, PortError> {
        const OPERATION: &str = "load_storefront_product_card_details";
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, OPERATION)?;
        let invalid_request = || {
            PortError::validation(
                "product.storefront_card_details_request_invalid",
                "card details require the current public channel and a bounded page of unique Product IDs",
            )
        };
        let normalized_channel =
            canonical_channel_slug(&request.public_channel_slug).map_err(|_| invalid_request())?;
        let context_channel = context
            .channel
            .as_deref()
            .map(canonical_channel_slug)
            .transpose()
            .map_err(|_| invalid_request())?;
        let mut ids = std::collections::HashSet::with_capacity(
            request
                .product_ids
                .len()
                .min(MAX_PUBLISHED_PRODUCTS_PER_PAGE as usize),
        );
        if request.product_ids.len() > MAX_PUBLISHED_PRODUCTS_PER_PAGE as usize
            || request
                .product_ids
                .iter()
                .any(|id| id.is_nil() || !ids.insert(*id))
            || context_channel
                .as_ref()
                .is_some_and(|scope| scope != &normalized_channel)
        {
            return Err(invalid_request());
        }
        let currency = StorefrontProductListQuery::default()
            .with_currency_code(request.currency_code)
            .map_err(|error| product_error_to_port_error(&context, OPERATION, error))?;
        if request.product_ids.is_empty() {
            return Ok(Vec::new());
        }
        let external_pricing = self.storefront_card_price_port.as_ref();
        if currency.currency_code.is_some()
            && self.pricing_port.is_none()
            && external_pricing.is_none()
        {
            return Err(PortError::unavailable(
                "product.storefront_card_pricing_unavailable",
                "Product card pricing is unavailable for this storefront",
            ));
        }
        use crate::{
            error::CommerceError,
            services::catalog::helpers::{
                begin_catalog_read_snapshot, catalog_sql_deadline, configure_catalog_read_sql,
                is_catalog_read_sql_timeout,
            },
        };
        let started = std::time::Instant::now();
        let sql_deadline = catalog_sql_deadline(started, context.deadline_ms);
        let map_card_error = |error| match &error {
            CommerceError::Database(error) if is_catalog_read_sql_timeout(error) => {
                PortError::timeout(
                    "product.storefront_card_details_sql_deadline",
                    "Product card details SQL deadline elapsed",
                )
            }
            _ => product_error_to_port_error(&context, OPERATION, error),
        };
        // Visibility, media, and native Pricing share one owner snapshot.
        let tx = begin_catalog_read_snapshot(self.database())
            .await
            .map_err(|error| product_storage_error(&context, OPERATION, error))?;
        let result = async {
            let channel = Some(normalized_channel.as_str());
            configure_catalog_read_sql(&tx, sql_deadline)
                .await
                .map_err(|error| map_card_error(error.into()))?;
            let scoped = self
                .visible_published_product_ids_on(&tx, tenant_id, &request.product_ids, channel)
                .await
                .map_err(&map_card_error)?;
            if scoped.len() != request.product_ids.len() {
                return Err(PortError::not_found(
                    "product.storefront_card_details_scope_changed",
                    "one or more cards are not visible in this storefront",
                ));
            }
            let locale = context.locale.as_str();
            let fallback = request
                .fallback_locale
                .as_deref()
                .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE);
            let mut media = self
                .load_storefront_product_list_media(
                    &tx,
                    tenant_id,
                    &request.product_ids,
                    locale,
                    fallback,
                    sql_deadline,
                )
                .await
                .map_err(&map_card_error)?;
            let mut prices = if external_pricing.is_some() {
                std::collections::HashMap::new()
            } else {
                self.load_storefront_product_list_prices(
                    &tx,
                    tenant_id,
                    &request.product_ids,
                    currency.currency_code.as_deref(),
                    channel,
                    sql_deadline,
                    None,
                )
                .await
                .map_err(&map_card_error)?
            };
            Ok(request
                .product_ids
                .into_iter()
                .map(|product_id| StorefrontProductCardDetails {
                    product_id,
                    primary_image: media.remove(&product_id),
                    price_from: prices.remove(&product_id),
                })
                .collect::<Vec<_>>())
        }
        .await;
        match result {
            Ok(mut details) => {
                tx.commit()
                    .await
                    .map_err(|error| product_storage_error(&context, OPERATION, error))?;
                // No RPC or reentrant Product identity read under the Product snapshot.
                if external_pricing.is_some() {
                    let prices = self
                        .read_external_storefront_prices(
                            &context,
                            started,
                            normalized_channel,
                            details.iter().map(|card| card.product_id).collect(),
                            currency.currency_code,
                        )
                        .await?;
                    for (card, price) in details.iter_mut().zip(prices) {
                        card.price_from = price;
                    }
                }
                Ok(details)
            }
            Err(error) => {
                tx.rollback()
                    .await
                    .map_err(|error| product_storage_error(&context, OPERATION, error))?;
                Err(error)
            }
        }
    }

    async fn load_storefront_catalog_facets(
        &self,
        context: PortContext,
        request: StorefrontCatalogFacetsRequest,
    ) -> Result<Vec<StorefrontCatalogFacet>, PortError> {
        let owner_operation = LOAD_STOREFRONT_CATALOG_FACETS_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let locale = request.locale.as_deref().unwrap_or(context.locale.as_str());
        self.storefront_catalog_facets_with_context(
            tenant_id,
            locale,
            request.fallback_locale.as_deref(),
            request.public_channel_slug.as_deref(),
            &request.query,
            &request.facet_codes,
            request.brand_id,
            Some(&context),
        )
        .await
        .map_err(|error| match &error {
            crate::error::CommerceError::Database(error)
                if crate::services::catalog::helpers::is_catalog_read_sql_timeout(error) =>
            {
                PortError::timeout(
                    "product.storefront_facets_sql_deadline",
                    "Product storefront facets deadline elapsed",
                )
            }
            _ => product_error_to_port_error(&context, owner_operation, error),
        })
    }

    async fn load_admin_catalog_facets(
        &self,
        context: PortContext,
        request: AdminCatalogFacetsRequest,
    ) -> Result<Vec<StorefrontCatalogFacet>, PortError> {
        let owner_operation = LOAD_ADMIN_CATALOG_FACETS_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let locale = request.locale.as_deref().unwrap_or(context.locale.as_str());
        crate::CatalogService::admin_catalog_facets(
            self,
            tenant_id,
            locale,
            request.fallback_locale.as_deref(),
            &request.query,
            request.vendor.as_deref(),
            request.facet_codes.as_slice(),
        )
        .await
        .map_err(|error| product_error_to_port_error(&context, owner_operation, error))
    }

    async fn read_storefront_product_projection(
        &self,
        context: PortContext,
        request: StorefrontProductProjectionRequest,
    ) -> Result<Option<ProductResponse>, PortError> {
        let owner_operation = READ_STOREFRONT_PRODUCT_PROJECTION_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let StorefrontProductProjectionRequest {
            subject,
            locale,
            fallback_locale,
            public_channel_slug,
        } = request;
        let locale = locale.as_deref().unwrap_or(context.locale.as_str());
        let result = match subject {
            StorefrontProductProjectionSubject::ProductId { product_id } => {
                self.get_published_product_by_id_with_locale_fallback_in_context(
                    tenant_id,
                    product_id,
                    locale,
                    fallback_locale.as_deref(),
                    public_channel_slug.as_deref(),
                    Some(&context),
                )
                .await
            }
            StorefrontProductProjectionSubject::Handle { handle } => {
                self.get_published_product_by_handle_with_locale_fallback_in_context(
                    tenant_id,
                    handle.as_str(),
                    locale,
                    fallback_locale.as_deref(),
                    public_channel_slug.as_deref(),
                    Some(&context),
                )
                .await
            }
        };
        result.map_err(|error| map_storefront_detail_error(&context, owner_operation, error))
    }

    async fn read_storefront_variant_product_projection(
        &self,
        context: PortContext,
        request: StorefrontVariantProductProjectionRequest,
    ) -> Result<Option<ProductResponse>, PortError> {
        let owner_operation = "read_storefront_variant_product_projection";
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let variant = product_variant::Entity::find_by_id(request.variant_id)
            .filter(product_variant::Column::TenantId.eq(tenant_id))
            .one(self.database())
            .await
            .map_err(|error| product_storage_error(&context, owner_operation, error))?;

        let Some(variant) = variant else {
            return Ok(None);
        };

        let locale = request.locale.as_deref().unwrap_or(context.locale.as_str());
        let product = self
            .get_published_product_by_id_with_locale_fallback_in_context(
                tenant_id,
                variant.product_id,
                locale,
                request.fallback_locale.as_deref(),
                request.public_channel_slug.as_deref(),
                Some(&context),
            )
            .await
            .map_err(|error| map_storefront_detail_error(&context, owner_operation, error))?;

        Ok(product.and_then(|product| {
            product
                .variants
                .iter()
                .any(|item| item.id == request.variant_id)
                .then_some(product)
        }))
    }

    async fn list_legacy_storefront_products(
        &self,
        context: PortContext,
        request: LegacyStorefrontProductsRequest,
    ) -> Result<LegacyStorefrontProductList, PortError> {
        let owner_operation = LIST_LEGACY_STOREFRONT_PRODUCTS_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        validate_legacy_storefront_products_request(&context, owner_operation, &request)?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let LegacyStorefrontProductsRequest {
            locale,
            fallback_locale,
            public_channel_slug,
            vendor,
            product_type,
            search,
            page,
            per_page,
        } = request;
        let locale = locale.as_deref().unwrap_or(context.locale.as_str());
        self.list_legacy_storefront_products_with_locale_fallback(
            tenant_id,
            locale,
            fallback_locale.as_deref(),
            public_channel_slug.as_deref(),
            vendor.as_deref(),
            product_type.as_deref(),
            search.as_deref(),
            page,
            per_page,
            &context,
        )
        .await
        .map_err(|error| product_error_to_port_error(&context, owner_operation, error))
    }

    async fn list_admin_products(
        &self,
        context: PortContext,
        request: AdminProductsRequest,
    ) -> Result<AdminProductList, PortError> {
        let owner_operation = LIST_ADMIN_PRODUCTS_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        validate_admin_products_request(&context, owner_operation, &request)?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let AdminProductsRequest {
            locale,
            fallback_locale,
            query,
            raw_status,
            vendor,
            product_type,
            empty_missing_title,
            page,
            per_page,
        } = request;
        let locale = locale.as_deref().unwrap_or(context.locale.as_str());
        let page = page.max(1);
        self.list_admin_products_with_compatibility_query(
            tenant_id,
            locale,
            fallback_locale.as_deref(),
            query,
            page,
            per_page,
            raw_status.as_deref(),
            vendor.as_deref(),
            product_type.as_deref(),
            empty_missing_title,
            false,
        )
        .await
        .map_err(|error| product_error_to_port_error(&context, owner_operation, error))
    }

    async fn list_legacy_admin_products(
        &self,
        context: PortContext,
        request: LegacyAdminProductsRequest,
    ) -> Result<AdminProductList, PortError> {
        let owner_operation = LIST_LEGACY_ADMIN_PRODUCTS_OPERATION;
        context.require_policy(PortCallPolicy::read())?;
        validate_legacy_admin_products_request(&context, owner_operation, &request)?;
        let tenant_id = parse_port_tenant_id(&context, owner_operation)?;
        let LegacyAdminProductsRequest {
            locale,
            fallback_locale,
            search,
            status,
            vendor,
            page,
            per_page,
        } = request;
        let page = page.max(1);
        let locale = locale.as_deref().unwrap_or(context.locale.as_str());
        self.list_admin_products_with_compatibility_query(
            tenant_id,
            locale,
            fallback_locale.as_deref(),
            crate::AdminProductListQuery {
                search,
                status,
                category_id: None,
                sort_by: crate::StorefrontProductSortBy::CreatedAt,
                sort_direction: crate::StorefrontProductSortDirection::Desc,
                attribute_filters: Vec::new(),
            },
            page,
            per_page,
            None,
            vendor.as_deref(),
            None,
            false,
            true,
        )
        .await
        .map_err(|error| product_error_to_port_error(&context, owner_operation, error))
    }
}

// ── Tests ────────────────────────────────────────────────────────────

impl crate::CatalogService {
    async fn read_external_storefront_prices(
        &self,
        context: &PortContext,
        started: std::time::Instant,
        channel: String,
        product_ids: Vec<Uuid>,
        currency_code: Option<String>,
    ) -> Result<Vec<Option<crate::StorefrontProductListPrice>>, PortError> {
        let port = self.storefront_card_price_port.as_ref().ok_or_else(|| {
            PortError::unavailable(
                "product.storefront_card_pricing_unavailable",
                "Product card pricing is unavailable for this storefront",
            )
        })?;
        let channel = canonical_channel_slug(&channel).map_err(|_| invalid_pricing_channel())?;
        if let Some(trusted) = context.channel.as_deref() {
            let trusted = canonical_channel_slug(trusted).map_err(|_| invalid_pricing_channel())?;
            if trusted != channel {
                return Err(invalid_pricing_channel());
            }
        }
        let budget = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default())
            .saturating_sub(started.elapsed());
        let timeout = || {
            PortError::timeout(
                "product.storefront_card_pricing_deadline",
                "Product card pricing deadline elapsed",
            )
        };
        if budget.as_millis() == 0 {
            return Err(timeout());
        }
        let lookup_context = context.clone().with_channel(channel).with_deadline(budget);
        let prices = tokio::time::timeout(
            budget,
            port.read_storefront_card_prices(
                lookup_context,
                rustok_pricing_ports::StorefrontCardPriceRequest {
                    product_ids: product_ids.clone(),
                    currency_code,
                },
            ),
        )
        .await
        .map_err(|_| timeout())??;
        if prices.len() != product_ids.len()
            || prices
                .iter()
                .zip(product_ids)
                .any(|(price, id)| price.product_id != id)
        {
            return Err(PortError::invariant_violation(
                "product.storefront_card_pricing_response_invalid",
                "Pricing returned an inconsistent Product page",
            ));
        }
        Ok(prices
            .into_iter()
            .map(|item| {
                item.price.map(|price| crate::StorefrontProductListPrice {
                    currency_code: price.currency_code,
                    amount: price.amount,
                    compare_at_amount: price.compare_at_amount,
                    on_sale: price.on_sale,
                })
            })
            .collect())
    }
}

fn invalid_pricing_channel() -> PortError {
    PortError::validation(
        "product.storefront_card_pricing_channel_mismatch",
        "Pricing channel does not match the storefront context",
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::error::CommerceError;
    use rustok_api::{PortActor, PortErrorKind};

    use super::super::types::MAX_PUBLISHED_PRODUCTS_PER_PAGE;
    use super::*;
    use uuid::Uuid;

    fn base_context() -> PortContext {
        PortContext::new(
            Uuid::new_v4().to_string(),
            PortActor::service("product-contract-test"),
            "ru",
            "corr-product-a",
        )
    }

    fn published_request() -> PublishedProductsRequest {
        PublishedProductsRequest {
            locale: None,
            fallback_locale: Some("en".to_string()),
            public_channel_slug: Some("web".to_string()),
            page: 1,
            per_page: 24,
        }
    }

    #[test]
    fn product_read_ports_require_deadline_policy() {
        let error = base_context()
            .require_policy(PortCallPolicy::read())
            .expect_err("product read ports require deadline semantics");

        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert_eq!(error.code, "port.deadline_required");
        assert!(error.retryable);

        assert!(
            base_context()
                .with_deadline(Duration::from_secs(3))
                .require_policy(PortCallPolicy::read())
                .is_ok()
        );
    }

    #[test]
    fn product_port_tenant_scope_requires_uuid_context() {
        let context = PortContext::new(
            "tenant-slug",
            PortActor::service("product-contract-test"),
            "ru",
            "corr-product-b",
        );
        let error = parse_port_tenant_id(&context, READ_PRODUCT_PROJECTION_OPERATION)
            .expect_err("product tenant ids must be uuid-backed");

        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "product.tenant_id_invalid");
        assert_eq!(error.message, "product request context is invalid");

        let nil_context = PortContext::new(
            Uuid::nil().to_string(),
            PortActor::service("product-contract-test"),
            "ru",
            "corr-product-nil",
        );
        let nil_error = parse_port_tenant_id(&nil_context, READ_PRODUCT_PROJECTION_OPERATION)
            .expect_err("nil tenant UUID must be rejected");
        assert_eq!(nil_error.kind, PortErrorKind::Validation);
        assert_eq!(nil_error.code, "product.tenant_id_invalid");
    }

    #[test]
    fn published_products_request_enforces_bounded_pagination() {
        let context = base_context().with_deadline(Duration::from_secs(3));
        let mut request = published_request();

        request.page = 0;
        let page_error = validate_published_products_request(
            &context,
            LIST_PUBLISHED_PRODUCTS_OPERATION,
            &request,
        )
        .expect_err("page 0 must be rejected");
        assert_eq!(page_error.kind, PortErrorKind::Validation);
        assert_eq!(page_error.code, "product.page_invalid");
        assert_eq!(page_error.message, "published products page is invalid");

        request.page = 1;
        request.per_page = 0;
        let zero_per_page = validate_published_products_request(
            &context,
            LIST_PUBLISHED_PRODUCTS_OPERATION,
            &request,
        )
        .expect_err("per_page 0 must be rejected");
        assert_eq!(zero_per_page.kind, PortErrorKind::Validation);
        assert_eq!(zero_per_page.code, "product.per_page_invalid");
        assert_eq!(
            zero_per_page.message,
            "published products page size is invalid"
        );

        request.per_page = MAX_PUBLISHED_PRODUCTS_PER_PAGE + 1;
        let large_per_page = validate_published_products_request(
            &context,
            LIST_PUBLISHED_PRODUCTS_OPERATION,
            &request,
        )
        .expect_err("oversized per_page must be rejected");
        assert_eq!(large_per_page.kind, PortErrorKind::Validation);
        assert_eq!(large_per_page.code, "product.per_page_invalid");
        assert_eq!(
            large_per_page.message,
            "published products page size is invalid"
        );

        request.per_page = MAX_PUBLISHED_PRODUCTS_PER_PAGE;
        assert!(
            validate_published_products_request(
                &context,
                LIST_PUBLISHED_PRODUCTS_OPERATION,
                &request,
            )
            .is_ok()
        );
    }

    #[test]
    fn product_database_error_maps_to_unavailable() {
        let context = base_context().with_deadline(Duration::from_secs(3));
        let error = product_storage_error(
            &context,
            READ_PRODUCT_PROJECTION_OPERATION,
            sea_orm::DbErr::Custom("connection pool exhausted".to_string()),
        );

        assert_eq!(error.kind, PortErrorKind::Unavailable);
        assert_eq!(error.code, "product.database_unavailable");
        assert_eq!(
            error.message,
            "the requested capability is temporarily unavailable"
        );
        assert!(error.retryable);
    }

    #[test]
    fn commerce_errors_map_to_typed_product_port_errors() {
        let context = base_context().with_deadline(Duration::from_secs(3));

        let not_found = product_error_to_port_error(
            &context,
            READ_PRODUCT_PROJECTION_OPERATION,
            CommerceError::ProductNotFound(Uuid::nil()),
        );
        assert_eq!(not_found.kind, PortErrorKind::NotFound);
        assert_eq!(not_found.code, "product.product_not_found");
        assert_eq!(not_found.message, "product was not found");
        assert!(!not_found.retryable);

        let duplicate = product_error_to_port_error(
            &context,
            READ_PRODUCT_PROJECTION_OPERATION,
            CommerceError::DuplicateHandle {
                handle: "sample-product".to_string(),
                locale: "ru".to_string(),
            },
        );
        assert_eq!(duplicate.kind, PortErrorKind::Conflict);
        assert_eq!(duplicate.code, "product.duplicate_handle");
        assert_eq!(
            duplicate.message,
            "product handle conflicts with an existing product"
        );
        assert!(!duplicate.retryable);

        let variant_not_found = product_error_to_port_error(
            &context,
            READ_PRODUCT_PROJECTION_OPERATION,
            CommerceError::VariantNotFound(Uuid::nil()),
        );
        assert_eq!(variant_not_found.kind, PortErrorKind::NotFound);
        assert_eq!(variant_not_found.code, "product.variant_not_found");
        assert_eq!(variant_not_found.message, "product variant was not found");
        assert!(!variant_not_found.retryable);

        let cannot_delete_only = product_error_to_port_error(
            &context,
            READ_PRODUCT_PROJECTION_OPERATION,
            CommerceError::CannotDeleteOnlyVariant,
        );
        assert_eq!(cannot_delete_only.kind, PortErrorKind::Conflict);
        assert_eq!(
            cannot_delete_only.code,
            "product.cannot_delete_only_variant"
        );
        assert_eq!(
            cannot_delete_only.message,
            "cannot delete the only variant of a product"
        );
        assert!(!cannot_delete_only.retryable);

        let image_not_found = product_error_to_port_error(
            &context,
            READ_PRODUCT_PROJECTION_OPERATION,
            CommerceError::ImageNotFound(Uuid::nil()),
        );
        assert_eq!(image_not_found.kind, PortErrorKind::NotFound);
        assert_eq!(image_not_found.code, "product.image_not_found");
        assert_eq!(image_not_found.message, "product image was not found");
        assert!(!image_not_found.retryable);
    }
}
