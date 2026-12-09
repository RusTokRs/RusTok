use std::collections::{HashMap, HashSet};
use std::time::Instant;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_commerce_foundation::CommerceError;
use rustok_pricing_ports::{
    MAX_STOREFRONT_CARD_PRICE_PRODUCTS, STOREFRONT_CARD_PRICE_READ_CLAIM, StorefrontCardPrice,
    StorefrontCardPriceItem, StorefrontCardPriceReadPort, StorefrontCardPriceRequest,
};
use rustok_product::{
    ProductVariantIdentityListRequest, validate_product_variant_identity_list_response,
};
use sea_orm::{
    AccessMode, ColumnTrait, ConnectionTrait, DatabaseBackend, DbErr, EntityTrait, QueryFilter,
    QuerySelect, RuntimeErr, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::PricingService;
use super::projections::pricing_identity_port_error;
use super::types::{MAX_PUBLIC_PRICE_CATALOG_ROWS, validate_price_precision};
use crate::entities::price;
use crate::integrations::product_pricing_port::project_storefront_list_prices;
use crate::ports::{
    canonical_channel_scope, parse_port_tenant_id, pricing_error_to_port_error, read_with_deadline,
};

const OPERATION: &str = "read_storefront_card_prices";

#[async_trait]
impl StorefrontCardPriceReadPort for PricingService {
    async fn read_storefront_card_prices(
        &self,
        context: PortContext,
        request: StorefrontCardPriceRequest,
    ) -> Result<Vec<StorefrontCardPriceItem>, PortError> {
        let started = Instant::now();
        read_with_deadline(&context, self.read_card_prices(&context, request, started)).await
    }
}

impl PricingService {
    async fn read_card_prices(
        &self,
        context: &PortContext,
        request: StorefrontCardPriceRequest,
        started: Instant,
    ) -> Result<Vec<StorefrontCardPriceItem>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        parse_port_tenant_id(context, OPERATION)?;
        if context.actor.kind != PortActorKind::Service
            || !context
                .claims
                .iter()
                .any(|claim| claim == STOREFRONT_CARD_PRICE_READ_CLAIM)
        {
            return Err(PortError::forbidden(
                "pricing.storefront_card_delegation_required",
                "storefront card prices require the trusted catalog caller",
            ));
        }
        let channel = context
            .channel
            .as_deref()
            .filter(|slug| !slug.trim().is_empty() && slug.len() <= 255 && !slug.contains('\0'))
            .ok_or_else(|| {
                PortError::validation(
                    "pricing.storefront_card_channel_required",
                    "storefront card prices require a selected channel",
                )
            })?;
        let currency = request
            .currency_code
            .map(|code| {
                let code = code.trim().to_ascii_uppercase();
                if code.len() != 3 || !code.bytes().all(|byte| byte.is_ascii_uppercase()) {
                    return Err(PortError::validation(
                        "pricing.storefront_card_currency_invalid",
                        "storefront card prices require a three-letter currency code",
                    ));
                }
                Ok(code)
            })
            .transpose()?;
        if request.product_ids.is_empty()
            || request.product_ids.len() > MAX_STOREFRONT_CARD_PRICE_PRODUCTS
        {
            return Err(invalid_page());
        }
        let mut products = HashSet::with_capacity(request.product_ids.len());
        if request
            .product_ids
            .iter()
            .any(|id| id.is_nil() || !products.insert(*id))
        {
            return Err(invalid_page());
        }

        let identity_port = self.variant_identity_read_port()?;
        let (_, channel) = canonical_channel_scope(
            self,
            &remaining_context(context, started)?,
            None,
            Some(channel.to_owned()),
        )
        .await?;
        let channel = channel.ok_or_else(|| {
            PortError::invariant_violation(
                "pricing.storefront_card_channel_missing",
                "the selected Channel owner omitted the storefront channel",
            )
        })?;
        let query = ProductVariantIdentityListRequest {
            product_ids: request.product_ids,
        };
        let identity_context = remaining_context(context, started)?;
        let variants = identity_port
            .list_product_variant_identities(identity_context.clone(), query.clone())
            .await
            .map_err(pricing_identity_port_error)?;
        validate_product_variant_identity_list_response(&identity_context, &query, &variants)
            .map_err(|error| {
                PortError::new(
                    error.kind,
                    "pricing.variant_identity_invalid",
                    "the selected Product owner returned inconsistent SKU ownership",
                    error.retryable,
                )
            })?;

        let observed: HashSet<_> = variants.iter().map(|sku| sku.product_id).collect();
        if observed != products {
            return Err(PortError::invariant_violation(
                "pricing.storefront_card_skus_incomplete",
                "the selected Product owner omitted required SKU identities",
            ));
        }
        let product_by_variant: HashMap<Uuid, Uuid> = variants
            .into_iter()
            .map(|sku| (sku.variant_id, sku.product_id))
            .collect();
        // INVARIANT: the selected Product owner proved all SKU IDs tenant-scoped above.
        let prices = self
            .load_card_price_rows(context, started, &product_by_variant)
            .await?;
        if prices.len() > MAX_PUBLIC_PRICE_CATALOG_ROWS {
            return Err(PortError::new(
                PortErrorKind::Conflict,
                "pricing.storefront_card_price_row_limit",
                "storefront card prices exceed the bounded row budget",
                false,
            ));
        }
        let mut projected = project_storefront_list_prices(
            &prices,
            &product_by_variant,
            currency.as_deref(),
            Some(channel.as_str()),
        );
        let mut result = Vec::with_capacity(query.product_ids.len());
        for product_id in query.product_ids {
            let price = projected
                .remove(&product_id)
                .map(|price| {
                    validate_price_precision(
                        price.amount,
                        price.compare_at_amount,
                        &price.currency_code,
                    )
                    .map_err(|_| {
                        PortError::invariant_violation(
                            "pricing.storefront_card_amount_invalid",
                            "a stored storefront price cannot be represented",
                        )
                    })?;
                    Ok(StorefrontCardPrice {
                        currency_code: price.currency_code,
                        amount: price.amount,
                        compare_at_amount: price.compare_at_amount,
                        on_sale: price.on_sale,
                    })
                })
                .transpose()?;
            result.push(StorefrontCardPriceItem { product_id, price });
        }
        remaining_context(context, started)?;
        Ok(result)
    }

    async fn load_card_price_rows(
        &self,
        context: &PortContext,
        started: Instant,
        product_by_variant: &HashMap<Uuid, Uuid>,
    ) -> Result<Vec<price::Model>, PortError> {
        let map_error = |error| match &error {
            DbErr::Query(RuntimeErr::SqlxError(driver))
            | DbErr::Exec(RuntimeErr::SqlxError(driver))
                if driver
                    .as_database_error()
                    .and_then(|error| error.code())
                    .as_deref()
                    == Some("57014") =>
            {
                PortError::timeout(
                    "pricing.storefront_card_sql_deadline",
                    "Pricing card SQL deadline elapsed",
                )
            }
            _ => pricing_error_to_port_error(context, OPERATION, CommerceError::Database(error)),
        };
        let query = price::Entity::find()
            .filter(price::Column::VariantId.is_in(product_by_variant.keys().copied()))
            .filter(price::Column::PriceListId.is_null())
            .filter(price::Column::RegionId.is_null())
            .filter(price::Column::MinQuantity.is_null())
            .filter(price::Column::MaxQuantity.is_null())
            .limit((MAX_PUBLIC_PRICE_CATALOG_ROWS + 1) as u64);
        remaining_context(context, started)?;
        if self.db.get_database_backend() != DatabaseBackend::Postgres {
            return query.all(&self.db).await.map_err(map_error);
        }
        let tx = self
            .db
            .begin_with_config(None, Some(AccessMode::ReadOnly))
            .await
            .map_err(map_error)?;
        let result = async {
            let remaining = remaining_context(context, started)?.deadline_ms.unwrap_or_default();
            let sql_budget = remaining.saturating_sub((remaining / 4).clamp(1, 25));
            if sql_budget == 0 {
                return Err(PortError::timeout("pricing.storefront_card_sql_deadline", "Pricing card SQL deadline elapsed"));
            }
            tx.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT set_config('statement_timeout', LEAST(COALESCE(NULLIF(setting::bigint, 0), $1::bigint), $1::bigint)::text, true) FROM pg_settings WHERE name = 'statement_timeout'",
                [(sql_budget as i64).into()],
            )).await.map_err(map_error)?;
            query.all(&tx).await.map_err(map_error)
        }.await;
        match result {
            Ok(prices) => {
                tx.commit().await.map_err(map_error)?;
                Ok(prices)
            }
            Err(error) => {
                tx.rollback().await.map_err(map_error)?;
                Err(error)
            }
        }
    }
}

fn invalid_page() -> PortError {
    PortError::validation(
        "pricing.storefront_card_product_page_invalid",
        "request a bounded page of unique non-nil Product IDs",
    )
}

fn remaining_context(context: &PortContext, started: Instant) -> Result<PortContext, PortError> {
    let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let remaining = context
        .deadline_ms
        .unwrap_or_default()
        .saturating_sub(elapsed);
    if remaining == 0 {
        return Err(PortError::timeout(
            "pricing.resolution_timeout",
            "pricing exceeded its read deadline",
        ));
    }
    let mut scoped = context.clone();
    scoped.deadline_ms = Some(remaining);
    Ok(scoped)
}
