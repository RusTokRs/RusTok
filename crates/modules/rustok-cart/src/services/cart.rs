mod checkout;
mod context;
pub mod helpers;
mod pricing;
mod promotions;
pub mod types;

use crate::pricing_context_guard::CartPricingLockedProof;
pub use types::{
    CartContextPricing, CartContextPricingPlan, CartLineItemPricingUpdate,
    CartPricingAdjustmentUpdate, CartPromotionKind, CartPromotionPreview, DeliveryGroupKey,
    DeliveryGroupSnapshot,
};

use chrono::Utc;
use rust_decimal::Decimal;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait,
    QueryFilter, Set, TransactionTrait,
};
use std::{collections::BTreeSet, sync::Arc};
use tracing::instrument;
use uuid::Uuid;
use validator::Validate;

use rustok_core::{generate_id, money};
use rustok_fulfillment_ports::ShippingOptionReadPort;
use rustok_tax_ports::TaxCalculationPort;

use crate::dto::{AddCartLineItemInput, CartResponse, CreateCartInput, SetCartAdjustmentInput};
use crate::entities;
use crate::error::{CartError, CartResult};

use crate::locale_policy::{
    CartLocalePolicy, authoring_locale, create_policy_on, observe_authoring_policy,
    verify_channel_binding,
};
use helpers::*;

#[derive(Clone)]
pub struct CartService {
    db: DatabaseConnection,
    tax_calculation_port: Arc<dyn TaxCalculationPort>,
    shipping_option_read_port: Arc<dyn ShippingOptionReadPort>,
    region_tax_policy: crate::CartRegionTaxPolicyRuntime,
    locales: Option<CartLocalePolicy>,
}

impl CartService {
    /// Creates an unbound Cart; locale, shipping, Region, and tax require selected providers.
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            shipping_option_read_port: crate::CartShippingRuntime::default().reader(),
            region_tax_policy: crate::CartRegionTaxPolicyRuntime::default(),
            db,
            tax_calculation_port: crate::CartShippingRuntime::default().tax_calculation_port(),
            locales: None,
        }
    }

    pub fn with_locale_policy(mut self, locales: Option<CartLocalePolicy>) -> Self {
        self.locales = locales;
        self
    }

    async fn response_on(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        cart_id: Uuid,
        admitted_default: Option<&str>,
    ) -> CartResult<CartResponse> {
        let cart = load_cart_in_tx(txn, tenant_id, cart_id).await?;
        let selected_default;
        let fallback = match admitted_default {
            Some(locale) => locale,
            None => {
                selected_default =
                    crate::locale_policy::default_locale_on(self.locales.as_ref(), txn, &cart)
                        .await?;
                selected_default.as_str()
            }
        };
        build_response(txn, cart, fallback).await
    }

    async fn finish_with_response(
        &self,
        txn: DatabaseTransaction,
        tenant_id: Uuid,
        cart_id: Uuid,
        admitted_default: Option<&str>,
    ) -> CartResult<CartResponse> {
        match self
            .response_on(&txn, tenant_id, cart_id, admitted_default)
            .await
        {
            Ok(response) => {
                txn.commit().await?;
                Ok(response)
            }
            Err(error) => {
                txn.rollback().await?;
                Err(error)
            }
        }
    }

    pub fn with_region_tax_policy(mut self, region: crate::CartRegionTaxPolicyRuntime) -> Self {
        self.region_tax_policy = region;
        self
    }

    pub fn with_shipping_option_read_port(
        mut self,
        shipping_option_read_port: Arc<dyn ShippingOptionReadPort>,
    ) -> Self {
        self.shipping_option_read_port = shipping_option_read_port;
        self
    }

    /// Selects the explicitly composed Tax provider.
    pub fn with_tax_calculation_port(
        mut self,
        tax_calculation_port: Arc<dyn TaxCalculationPort>,
    ) -> Self {
        self.tax_calculation_port = tax_calculation_port;
        self
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id))]
    pub async fn create_cart(
        &self,
        tenant_id: Uuid,
        input: CreateCartInput,
    ) -> CartResult<CartResponse> {
        self.create_cart_with_channel(tenant_id, input, None, None)
            .await
    }

    #[instrument(skip(self, input), fields(tenant_id = %tenant_id, channel_id = ?channel_id, channel_slug = ?channel_slug))]
    pub async fn create_cart_with_channel(
        &self,
        tenant_id: Uuid,
        input: CreateCartInput,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
    ) -> CartResult<CartResponse> {
        if tenant_id.is_nil() {
            return Err(CartError::Validation(
                "tenant_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(channel_id, Some(id) if id.is_nil()) {
            return Err(CartError::Validation(
                "channel_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.customer_id, Some(id) if id.is_nil()) {
            return Err(CartError::Validation(
                "customer_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.region_id, Some(id) if id.is_nil()) {
            return Err(CartError::Validation(
                "region_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.selected_shipping_option_id, Some(id) if id.is_nil()) {
            return Err(CartError::Validation(
                "selected_shipping_option_id must not be a nil UUID".to_string(),
            ));
        }
        input
            .validate()
            .map_err(|error| CartError::Validation(error.to_string()))?;

        let currency_code = input.currency_code.trim().to_ascii_uppercase();
        if currency_code.len() != 3 {
            return Err(CartError::Validation(
                "currency_code must be a 3-letter code".to_string(),
            ));
        }
        let country_code = input
            .country_code
            .as_deref()
            .map(normalize_country_code)
            .transpose()?;
        let locale_code = input
            .locale_code
            .as_deref()
            .map(normalize_locale_code)
            .transpose()?;
        let channel_slug = channel_slug
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let email = input
            .email
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        let txn = self.db.begin().await?;
        let policy = create_policy_on(
            self.locales.as_ref(),
            &txn,
            tenant_id,
            channel_id,
            channel_slug.as_deref(),
        )
        .await?;
        let (effective, fallback) = authoring_locale(
            policy.as_ref(),
            tenant_id,
            channel_id,
            channel_slug.as_deref(),
            locale_code.as_deref(),
            true,
        )?;
        // Creation has no previous quote. Materialize the admitted Channel
        // locale before any pricing observation; do not change detached scope.
        let locale_code = if channel_id.is_some() {
            Some(normalize_locale_code(&effective)?)
        } else {
            locale_code
        };
        // Preserve the admitted ID-only selector when no slug was supplied.
        // The exact Channel UUID is sufficient and must not be replaced by page scope.
        let cart_id = generate_id();
        let now = Utc::now();

        entities::cart::ActiveModel {
            id: Set(cart_id),
            tenant_id: Set(tenant_id),
            channel_id: Set(channel_id),
            channel_slug: Set(channel_slug),
            customer_id: Set(input.customer_id),
            email: Set(email),
            region_id: Set(input.region_id),
            country_code: Set(country_code),
            locale_code: Set(locale_code),
            selected_shipping_option_id: Set(input.selected_shipping_option_id),
            status: Set(STATUS_ACTIVE.to_string()),
            currency_code: Set(currency_code),
            shipping_total: Set(Decimal::ZERO),
            total_amount: Set(Decimal::ZERO),
            tax_total: Set(Decimal::ZERO),
            metadata: Set(input.metadata),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
            completed_at: Set(None),
        }
        .insert(&txn)
        .await?;

        self.finish_with_response(txn, tenant_id, cart_id, Some(&fallback))
            .await
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, cart_id = %cart_id))]
    pub async fn get_cart(&self, tenant_id: Uuid, cart_id: Uuid) -> CartResult<CartResponse> {
        let txn = if self.db.get_database_backend() == sea_orm::DatabaseBackend::Postgres {
            self.db
                .begin_with_config(
                    Some(sea_orm::IsolationLevel::RepeatableRead),
                    Some(sea_orm::AccessMode::ReadOnly),
                )
                .await?
        } else {
            self.db.begin().await?
        };
        self.finish_with_response(txn, tenant_id, cart_id, None)
            .await
    }

    pub(crate) async fn read_checkout_identity(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
    ) -> CartResult<rustok_cart_ports::CartCheckoutIdentity> {
        let cart = load_cart(&self.db, tenant_id, cart_id).await?;
        Ok(rustok_cart_ports::CartCheckoutIdentity {
            tenant_id: cart.tenant_id,
            cart_id: cart.id,
        })
    }

    /// Reads a tenant-owned Cart line binding in the caller's embedded checkout transaction.
    pub(crate) async fn get_line_item_binding_in_tx(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        cart_id: Uuid,
        line_item_id: Uuid,
    ) -> CartResult<Option<crate::dto::CartLineItemBindingSnapshot>> {
        if tenant_id.is_nil() || cart_id.is_nil() || line_item_id.is_nil() {
            return Err(CartError::Validation(
                "tenant_id, cart_id, and line_item_id must not be nil UUIDs".to_string(),
            ));
        }
        let cart = load_cart_in_tx(txn, tenant_id, cart_id).await?;
        let line = entities::cart_line_item::Entity::find_by_id(line_item_id)
            .filter(entities::cart_line_item::Column::CartId.eq(cart.id))
            .one(txn)
            .await?;
        Ok(line.map(|line| crate::dto::CartLineItemBindingSnapshot {
            id: line.id,
            cart_id: line.cart_id,
            variant_id: line.variant_id,
            quantity: line.quantity,
        }))
    }

    pub async fn add_line_item(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
        input: AddCartLineItemInput,
    ) -> CartResult<CartResponse> {
        self.add_line_item_with_pricing_adjustment(tenant_id, cart_id, input, None)
            .await
    }

    pub async fn add_line_item_with_pricing_adjustment(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
        input: AddCartLineItemInput,
        pricing_adjustment: Option<CartPricingAdjustmentUpdate>,
    ) -> CartResult<CartResponse> {
        self.add_line_item_in_context(tenant_id, cart_id, input, pricing_adjustment, None)
            .await
    }

    pub(crate) async fn add_line_item_in_context(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
        input: AddCartLineItemInput,
        pricing_adjustment: Option<CartPricingAdjustmentUpdate>,
        pricing_context: Option<crate::CartPricingContextGuard>,
    ) -> CartResult<CartResponse> {
        input
            .validate()
            .map_err(|error| CartError::Validation(error.to_string()))?;
        if matches!(input.product_id, Some(id) if id.is_nil()) {
            return Err(CartError::Validation(
                "product_id must not be a nil UUID".to_string(),
            ));
        }
        if matches!(input.variant_id, Some(id) if id.is_nil()) {
            return Err(CartError::Validation(
                "variant_id must not be a nil UUID".to_string(),
            ));
        }
        if input.unit_price < Decimal::ZERO {
            return Err(CartError::Validation(
                "unit_price cannot be negative".to_string(),
            ));
        }

        let txn = self.db.begin().await?;
        let (observed, policy) =
            observe_authoring_policy(self.locales.as_ref(), &txn, tenant_id, cart_id).await?;
        let cart = load_cart_for_update_in_tx(&txn, tenant_id, cart_id).await?;
        verify_channel_binding(&observed, &cart)?;
        ensure_active(&cart.status, "add_line_item")?;
        // The guard is checked under the same row lock as insertion, not in a transport
        // preflight that could race a region/locale/context update during Pricing IO.
        if let Some(context) = pricing_context {
            context.verify_locked(&txn, &cart).await?;
            context.verify_add_capacity()?;
        }
        let total_price =
            pricing::line_total(input.quantity, input.unit_price, &cart.currency_code)?;
        let now = Utc::now();
        let metadata = sanitize_line_item_metadata(input.metadata);
        let (locale, fallback) = authoring_locale(
            policy.as_ref(),
            tenant_id,
            cart.channel_id,
            cart.channel_slug.as_deref(),
            cart.locale_code.as_deref(),
            false,
        )?;
        let line_item_id = generate_id();
        let title = input.title.trim().to_string();
        if title.is_empty() {
            return Err(CartError::Validation("title must not be empty".to_string()));
        }
        let sku = input
            .sku
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let shipping_profile_slug = normalize_line_item_shipping_profile(
            input.fulfillment_requirement,
            input.shipping_profile_slug.as_deref(),
        )?;

        entities::cart_line_item::ActiveModel {
            id: Set(line_item_id),
            cart_id: Set(cart_id),
            product_id: Set(input.product_id),
            variant_id: Set(input.variant_id),
            fulfillment_requirement: Set(input.fulfillment_requirement.as_str().to_string()),
            shipping_profile_slug: Set(shipping_profile_slug.clone().unwrap_or_default()),
            sku: Set(sku),
            quantity: Set(input.quantity),
            unit_price: Set(input.unit_price),
            total_price: Set(total_price),
            currency_code: Set(cart.currency_code.clone()),
            metadata: Set(metadata.clone()),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&txn)
        .await?;
        entities::cart_line_item_translation::ActiveModel {
            id: Set(generate_id()),
            cart_line_item_id: Set(line_item_id),
            locale: Set(locale),
            title: Set(title),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&txn)
        .await?;

        if let (Some(product_id), Some(variant_id)) = (input.product_id, input.variant_id) {
            let seller_id = metadata
                .get("seller")
                .and_then(|v| v.get("id"))
                .and_then(|v| v.as_str())
                .and_then(|s| Uuid::parse_str(s).ok());
            if let Some(seller_id) = seller_id {
                let exponent = money::currency_exponent(&cart.currency_code)
                    .map_err(|error| CartError::Validation(error.to_string()))?;
                let unit_amount =
                    money::to_fixed_point_units(input.unit_price, exponent).map_err(|error| {
                        CartError::Validation(format!(
                            "marketplace unit price {} is not convertible to minor units: {error}",
                            input.unit_price
                        ))
                    })?;
                let subtotal_amount = unit_amount
                    .checked_mul(i64::from(input.quantity))
                    .ok_or_else(|| {
                        CartError::Validation("marketplace subtotal overflow".to_string())
                    })?;
                let discount_amount = match pricing_adjustment.as_ref() {
                    Some(adjustment) => money::to_fixed_point_units(adjustment.amount, exponent)
                        .map_err(|error| {
                            CartError::Validation(format!(
                                "marketplace discount {} is not convertible to minors: {error}",
                                adjustment.amount
                            ))
                        })?
                        .min(subtotal_amount),
                    None => 0,
                };
                let total_amount = subtotal_amount.saturating_sub(discount_amount);
                entities::cart_line_item_marketplace_snapshot::ActiveModel {
                    cart_line_item_id: Set(line_item_id),
                    seller_id: Set(seller_id),
                    listing_id: Set(variant_id),
                    master_product_id: Set(product_id),
                    master_variant_id: Set(variant_id),
                    listing_terms_version: Set(1),
                    currency_code: Set(cart.currency_code.clone().to_uppercase()),
                    currency_exponent: Set(i16::from(exponent)),
                    unit_amount: Set(unit_amount),
                    subtotal_amount: Set(subtotal_amount),
                    discount_amount: Set(discount_amount),
                    tax_amount: Set(0),
                    total_amount: Set(total_amount),
                    pricing_reference: Set(None),
                    inventory_reference: Set(None),
                    fulfillment_profile_slug: Set(shipping_profile_slug.clone()),
                    created_at: Set(now.into()),
                    updated_at: Set(now.into()),
                }
                .insert(&txn)
                .await?;
            }
        }
        replace_pricing_adjustments(
            &txn,
            cart_id,
            cart.currency_code.as_str(),
            vec![(line_item_id, pricing_adjustment)],
        )
        .await?;

        recalculate_totals(
            &txn,
            self.tax_calculation_port.as_ref(),
            self.shipping_option_read_port.as_ref(),
            &self.region_tax_policy,
            cart,
        )
        .await?;
        reconcile_cart_shipping_state(&txn, cart_id).await?;
        self.finish_with_response(txn, tenant_id, cart_id, Some(&fallback))
            .await
    }

    #[tracing::instrument(skip(self, adjustments))]
    pub async fn set_adjustments(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
        adjustments: Vec<SetCartAdjustmentInput>,
    ) -> CartResult<CartResponse> {
        for adjustment in &adjustments {
            adjustment
                .validate()
                .map_err(|error| CartError::Validation(error.to_string()))?;
            if matches!(adjustment.line_item_id, Some(id) if id.is_nil()) {
                return Err(CartError::Validation(
                    "line_item_id must not be a nil UUID".to_string(),
                ));
            }
            if adjustment.amount <= Decimal::ZERO {
                return Err(CartError::Validation(
                    "adjustment amount must be greater than zero".to_string(),
                ));
            }
        }

        let txn = self.db.begin().await?;
        let cart = load_cart_for_update_in_tx(&txn, tenant_id, cart_id).await?;
        ensure_active(&cart.status, "set_adjustments")?;

        let line_items = entities::cart_line_item::Entity::find()
            .filter(entities::cart_line_item::Column::CartId.eq(cart_id))
            .all(&txn)
            .await?;
        let line_item_ids = line_items
            .iter()
            .map(|item| item.id)
            .collect::<BTreeSet<_>>();
        let subtotal_amount = subtotal_amount(&line_items);
        let adjustment_total = adjustments
            .iter()
            .fold(Decimal::ZERO, |acc, adjustment| acc + adjustment.amount);
        if adjustment_total > subtotal_amount {
            return Err(CartError::Validation(
                "adjustment total cannot exceed cart subtotal".to_string(),
            ));
        }

        for adjustment in &adjustments {
            if let Some(line_item_id) = adjustment.line_item_id
                && !line_item_ids.contains(&line_item_id)
            {
                return Err(CartError::Validation(format!(
                    "cart line item {line_item_id} does not belong to cart {cart_id}"
                )));
            }
        }

        entities::cart_adjustment::Entity::delete_many()
            .filter(entities::cart_adjustment::Column::CartId.eq(cart_id))
            .exec(&txn)
            .await?;

        let now = Utc::now();
        for adjustment in adjustments {
            entities::cart_adjustment::ActiveModel {
                id: Set(generate_id()),
                cart_id: Set(cart_id),
                cart_line_item_id: Set(adjustment.line_item_id),
                source_type: Set(normalize_adjustment_source_type(&adjustment.source_type)?),
                source_id: Set(normalize_adjustment_source_id(
                    adjustment.source_id.as_deref(),
                )),
                amount: Set(adjustment.amount),
                currency_code: Set(cart.currency_code.clone()),
                metadata: Set(sanitize_adjustment_metadata(adjustment.metadata)),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&txn)
            .await?;
        }

        recalculate_totals(
            &txn,
            self.tax_calculation_port.as_ref(),
            self.shipping_option_read_port.as_ref(),
            &self.region_tax_policy,
            cart,
        )
        .await?;
        self.finish_with_response(txn, tenant_id, cart_id, None)
            .await
    }

    pub async fn remove_line_item(
        &self,
        tenant_id: Uuid,
        cart_id: Uuid,
        line_item_id: Uuid,
        pricing_context: crate::CartPricingContextGuard,
    ) -> CartResult<CartResponse> {
        if line_item_id.is_nil() {
            return Err(CartError::Validation(
                "line_item_id must not be a nil UUID".to_string(),
            ));
        }

        let txn = self.db.begin().await?;
        let cart = load_cart_for_update_in_tx(&txn, tenant_id, cart_id).await?;
        ensure_active(&cart.status, "remove_line_item")?;
        pricing_context
            .verify_removal_locked(&txn, &cart, line_item_id)
            .await?;

        let line_item = entities::cart_line_item::Entity::find_by_id(line_item_id)
            .filter(entities::cart_line_item::Column::CartId.eq(cart_id))
            .one(&txn)
            .await?
            .ok_or(CartError::CartLineItemNotFound(line_item_id))?;
        entities::cart_adjustment::Entity::delete_many()
            .filter(entities::cart_adjustment::Column::CartLineItemId.eq(line_item_id))
            .exec(&txn)
            .await?;
        entities::cart_tax_line::Entity::delete_many()
            .filter(entities::cart_tax_line::Column::CartLineItemId.eq(line_item_id))
            .exec(&txn)
            .await?;
        entities::cart_line_item_translation::Entity::delete_many()
            .filter(entities::cart_line_item_translation::Column::CartLineItemId.eq(line_item_id))
            .exec(&txn)
            .await?;
        let active: entities::cart_line_item::ActiveModel = line_item.into();
        active.delete(&txn).await?;

        recalculate_totals(
            &txn,
            self.tax_calculation_port.as_ref(),
            self.shipping_option_read_port.as_ref(),
            &self.region_tax_policy,
            cart,
        )
        .await?;
        reconcile_cart_shipping_state(&txn, cart_id).await?;
        self.finish_with_response(txn, tenant_id, cart_id, None)
            .await
    }
}
