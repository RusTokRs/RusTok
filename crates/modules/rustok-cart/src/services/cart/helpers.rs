use chrono::Utc;
use rust_decimal::Decimal;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set, Statement,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    time::Duration,
};
use uuid::Uuid;

use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortError, normalize_locale_tag,
};
use rustok_core::{generate_id, money};
use rustok_fulfillment_ports::{
    ReadShippingOptionProjectionRequest, ShippingOptionReadPort, ShippingOptionResponse,
};
use rustok_region_ports::RegionTaxPolicyReadRequest;
use rustok_tax_ports::{
    TaxCalculationInput, TaxCalculationPort, TaxPolicyCountryRule, TaxPolicySnapshot, TaxableAmount,
};

use crate::dto::{
    CartAdjustmentResponse, CartDeliveryGroupResponse, CartLineFulfillmentRequirement,
    CartLineItemResponse, CartResponse, CartTaxLineResponse, UpdateCartContextInput,
};
use crate::entities;
use crate::error::{CartError, CartResult};

use super::types::*;

pub const STATUS_ACTIVE: &str = "active";
pub const STATUS_CHECKING_OUT: &str = "checking_out";
pub const STATUS_COMPLETED: &str = "completed";
pub const STATUS_ABANDONED: &str = "abandoned";

pub const DEFAULT_SHIPPING_PROFILE_SLUG: &str = "default";
pub const PRICING_ADJUSTMENT_SOURCE_TYPE: &str = "pricing";
pub const PROMOTION_ADJUSTMENT_SOURCE_TYPE: &str = "promotion";
pub const CART_PROMOTION_SCOPE: &str = "cart";
pub const LINE_ITEM_PROMOTION_SCOPE: &str = "line_item";
pub const SHIPPING_PROMOTION_SCOPE: &str = "shipping";

fn cart_tax_port_context(cart: &entities::cart::Model) -> PortContext {
    let context = PortContext::new(
        cart.tenant_id.to_string(),
        PortActor::service("rustok-cart.tax"),
        cart.locale_code
            .as_deref()
            .unwrap_or(PLATFORM_FALLBACK_LOCALE),
        format!("cart-tax:{}", cart.id),
    )
    .with_deadline(Duration::from_secs(2));

    match cart.channel_id {
        Some(channel_id) => context.with_channel(channel_id.to_string()),
        None => context,
    }
}

fn cart_tax_port_error(error: PortError) -> CartError {
    CartError::TaxBoundary {
        kind: error.kind,
        code: error.code,
        message: error.message,
        retryable: error.retryable,
    }
}

pub fn ensure_active(status: &str, action: &str) -> CartResult<()> {
    if status == STATUS_ACTIVE {
        Ok(())
    } else {
        Err(CartError::InvalidTransition {
            from: status.to_string(),
            to: action.to_string(),
        })
    }
}

pub fn normalize_country_code(value: &str) -> CartResult<String> {
    let normalized = value.trim().to_ascii_uppercase();
    if normalized.len() == 2 && normalized.chars().all(|ch| ch.is_ascii_alphabetic()) {
        Ok(normalized)
    } else {
        Err(CartError::Validation(format!(
            "country_code `{value}` is invalid"
        )))
    }
}

pub fn normalize_locale_code(value: &str) -> CartResult<String> {
    let normalized = normalize_locale_tag(value)
        .map(|tag| tag.to_ascii_lowercase())
        .filter(|tag| (2..=10).contains(&tag.len()));
    normalized.ok_or_else(|| CartError::Validation(format!("locale_code `{value}` is invalid")))
}

pub fn normalize_shipping_profile_slug(value: Option<&str>) -> String {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_else(|| DEFAULT_SHIPPING_PROFILE_SLUG.to_string())
}

pub fn normalize_optional_shipping_profile_slug(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase())
}

pub fn normalize_line_item_shipping_profile(
    requirement: CartLineFulfillmentRequirement,
    value: Option<&str>,
) -> CartResult<Option<String>> {
    let normalized = normalize_optional_shipping_profile_slug(value);
    match requirement {
        CartLineFulfillmentRequirement::Digital => {
            if normalized.is_some() {
                return Err(CartError::Validation(
                    "digital cart lines must not have a shipping profile".to_string(),
                ));
            }
            Ok(None)
        }
        CartLineFulfillmentRequirement::Physical => {
            if value.is_some() && normalized.is_none() {
                return Err(CartError::Validation(
                    "physical cart lines require a non-empty shipping profile".to_string(),
                ));
            }
            let slug = normalized.unwrap_or_else(|| DEFAULT_SHIPPING_PROFILE_SLUG.to_string());
            if slug.len() > 100 {
                return Err(CartError::Validation(
                    "shipping profile slug must be 1-100 characters".to_string(),
                ));
            }
            Ok(Some(slug))
        }
    }
}

pub fn line_item_fulfillment_requirement(
    value: &str,
) -> CartResult<CartLineFulfillmentRequirement> {
    CartLineFulfillmentRequirement::parse(value).map_err(|e| CartError::Validation(e.to_string()))
}

pub fn normalize_seller_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_owned())
}

pub fn normalize_adjustment_source_type(value: &str) -> CartResult<String> {
    let normalized = value.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized.len() > 64 {
        return Err(CartError::Validation(
            "adjustment source_type must be 1-64 characters".to_string(),
        ));
    }
    Ok(normalized)
}

pub fn normalize_adjustment_source_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_owned())
}

pub fn subtotal_amount(line_items: &[entities::cart_line_item::Model]) -> Decimal {
    line_items
        .iter()
        .fold(Decimal::ZERO, |acc, item| acc + item.total_price)
}

pub fn adjustment_total(adjustments: &[entities::cart_adjustment::Model]) -> Decimal {
    adjustments
        .iter()
        .fold(Decimal::ZERO, |acc, adjustment| acc + adjustment.amount)
}

pub fn net_total(subtotal_amount: Decimal, adjustment_total: Decimal) -> Decimal {
    if adjustment_total > subtotal_amount {
        Decimal::ZERO
    } else {
        subtotal_amount - adjustment_total
    }
}

/// A shipping-scoped adjustment discounts the shipping charge and never the goods subtotal.
pub fn is_shipping_adjustment(adjustment: &entities::cart_adjustment::Model) -> bool {
    adjustment.cart_line_item_id.is_none()
        && adjustment_scope(adjustment) == Some(SHIPPING_PROMOTION_SCOPE)
}

/// Splits adjustment amounts into `(goods, shipping)` totals.
///
/// Goods adjustments are line-level and cart-level discounts; shipping adjustments are the
/// shipping-scoped promotions. They have different bases and must be clamped independently.
pub fn split_adjustment_totals(
    adjustments: &[entities::cart_adjustment::Model],
) -> (Decimal, Decimal) {
    adjustments.iter().fold(
        (Decimal::ZERO, Decimal::ZERO),
        |(goods, shipping), adjustment| {
            if is_shipping_adjustment(adjustment) {
                (goods, shipping + adjustment.amount)
            } else {
                (goods + adjustment.amount, shipping)
            }
        },
    )
}

/// Amount payable before tax. Goods and shipping are clamped independently, so a fully discounted
/// goods subtotal can neither swallow a shipping discount nor be charged for it.
pub fn payable_before_tax(
    subtotal_amount: Decimal,
    goods_adjustment_total: Decimal,
    shipping_total: Decimal,
    shipping_adjustment_total: Decimal,
) -> Decimal {
    net_total(subtotal_amount, goods_adjustment_total)
        + net_total(shipping_total, shipping_adjustment_total)
}

/// Spreads `discount` over `nets` so the taxable base shrinks together with the discount.
///
/// Each share is proportional to the remaining base, rounded at the currency precision, so the
/// last non-zero entry absorbs the rounding remainder and the shares never exceed their entry or
/// the discount.
pub fn allocate_discount_over_nets(
    nets: &[Decimal],
    discount: Decimal,
    currency_code: &str,
) -> CartResult<Vec<Decimal>> {
    let total = nets.iter().fold(Decimal::ZERO, |acc, net| acc + *net);
    let mut discount_left = discount.max(Decimal::ZERO).min(total);
    let mut net_left = total;
    let mut shares = Vec::with_capacity(nets.len());
    for net in nets {
        let share = if net_left <= Decimal::ZERO || discount_left <= Decimal::ZERO {
            Decimal::ZERO
        } else {
            round_to_currency(discount_left * *net / net_left, currency_code)?
                .min(*net)
                .min(discount_left)
        };
        discount_left -= share;
        net_left -= *net;
        shares.push(share);
    }
    Ok(shares)
}

pub fn seller_id_from_metadata(metadata: &Value) -> Option<String> {
    metadata
        .get("seller")
        .and_then(|seller| seller.get("id"))
        .and_then(Value::as_str)
        .and_then(|value| normalize_seller_id(Some(value)))
        .or_else(|| {
            metadata
                .get("seller_id")
                .and_then(Value::as_str)
                .and_then(|value| normalize_seller_id(Some(value)))
        })
}

pub fn delivery_group_snapshot_for_line_item(
    item: &entities::cart_line_item::Model,
) -> CartResult<Option<DeliveryGroupSnapshot>> {
    let requirement = line_item_fulfillment_requirement(&item.fulfillment_requirement)?;
    if requirement == CartLineFulfillmentRequirement::Digital {
        return Ok(None);
    }
    let shipping_profile_slug =
        normalize_optional_shipping_profile_slug(Some(item.shipping_profile_slug.as_str()))
            .ok_or_else(|| {
                CartError::Validation(format!(
                    "physical cart line {} has no shipping profile",
                    item.id
                ))
            })?;
    let seller_id = seller_id_from_metadata(&item.metadata);
    Ok(Some(DeliveryGroupSnapshot {
        key: DeliveryGroupKey {
            shipping_profile_slug,
            seller_id,
            seller_scope: None,
        },
    }))
}

pub fn collect_delivery_group_snapshots(
    line_items: &[entities::cart_line_item::Model],
) -> CartResult<BTreeSet<DeliveryGroupSnapshot>> {
    let mut groups = BTreeSet::new();
    for item in line_items {
        if let Some(snapshot) = delivery_group_snapshot_for_line_item(item)? {
            groups.insert(snapshot);
        }
    }
    Ok(groups)
}

impl PartialEq for DeliveryGroupSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for DeliveryGroupSnapshot {}

impl PartialOrd for DeliveryGroupSnapshot {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DeliveryGroupSnapshot {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key.cmp(&other.key)
    }
}

pub fn matching_delivery_group_keys(
    available_groups: &BTreeSet<DeliveryGroupSnapshot>,
    shipping_profile_slug: &str,
    seller_id: Option<&str>,
    _seller_scope: Option<&str>,
) -> Vec<DeliveryGroupKey> {
    available_groups
        .iter()
        .filter(|group| {
            if group.key.shipping_profile_slug != shipping_profile_slug {
                return false;
            }

            if let Some(seller_id) = seller_id {
                return group.key.seller_id.as_deref() == Some(seller_id);
            }

            group.key.seller_id.is_none()
        })
        .map(|group| group.key.clone())
        .collect()
}

pub fn selection_map_from_records<I>(
    available_groups: &BTreeSet<DeliveryGroupSnapshot>,
    records: I,
) -> BTreeMap<DeliveryGroupKey, Option<Uuid>>
where
    I: IntoIterator<Item = entities::cart_shipping_selection::Model>,
{
    let mut desired = BTreeMap::new();

    for record in records {
        let seller_id = normalize_seller_id(record.seller_id.as_deref());
        for key in matching_delivery_group_keys(
            available_groups,
            record.shipping_profile_slug.as_str(),
            seller_id.as_deref(),
            None,
        ) {
            desired.insert(key, record.selected_shipping_option_id);
        }
    }

    desired
}

pub fn build_delivery_groups(
    cart_selected_shipping_option_id: Option<Uuid>,
    line_items: &[entities::cart_line_item::Model],
    selection_map: &BTreeMap<DeliveryGroupKey, Option<Uuid>>,
) -> CartResult<Vec<CartDeliveryGroupResponse>> {
    let mut groups = BTreeMap::<DeliveryGroupKey, Vec<Uuid>>::new();
    for item in line_items {
        let Some(snapshot) = delivery_group_snapshot_for_line_item(item)? else {
            continue;
        };
        groups
            .entry(snapshot.key)
            .and_modify(|line_item_ids| line_item_ids.push(item.id))
            .or_insert_with(|| vec![item.id]);
    }

    let is_single_group = groups.len() == 1;

    Ok(groups
        .into_iter()
        .map(|(group_key, line_item_ids)| {
            let selected_shipping_option_id = match selection_map.get(&group_key) {
                Some(selected) => *selected,
                None => {
                    if is_single_group {
                        cart_selected_shipping_option_id
                    } else {
                        None
                    }
                }
            };

            CartDeliveryGroupResponse {
                selected_shipping_option_id,
                shipping_profile_slug: group_key.shipping_profile_slug,
                seller_id: group_key.seller_id,
                seller_scope: group_key.seller_scope,
                line_item_ids,
                available_shipping_options: Vec::new(),
            }
        })
        .collect())
}

pub fn sanitize_line_item_metadata(metadata: Value) -> Value {
    let mut metadata = match metadata {
        Value::Object(object) => object,
        value => return value,
    };

    metadata.remove("seller_label");
    metadata.remove("customer_tax_exempt");

    if let Some(Value::Object(mut seller)) = metadata.remove("seller") {
        seller.remove("label");
        metadata.insert("seller".to_string(), Value::Object(seller));
    }

    Value::Object(metadata)
}

pub fn sanitize_adjustment_metadata(metadata: Value) -> Value {
    let mut metadata = match metadata {
        Value::Object(object) => object,
        value => return value,
    };

    metadata.remove("label");
    metadata.remove("display_label");
    metadata.remove("localized_label");

    Value::Object(metadata)
}

pub fn validate_promotion_percent(discount_percent: Decimal) -> CartResult<()> {
    if discount_percent <= Decimal::ZERO || discount_percent > Decimal::from(100) {
        return Err(CartError::Validation(
            "discount_percent must be greater than 0 and less than or equal to 100".to_string(),
        ));
    }
    Ok(())
}

pub fn validate_fixed_promotion_amount(amount: Decimal) -> CartResult<()> {
    if amount <= Decimal::ZERO {
        return Err(CartError::Validation(
            "promotion amount must be greater than zero".to_string(),
        ));
    }
    Ok(())
}

pub fn normalize_required_adjustment_source_id(value: &str) -> CartResult<String> {
    normalize_adjustment_source_id(Some(value)).ok_or_else(|| {
        CartError::Validation("promotion source_id must be 1-191 characters".to_string())
    })
}

pub fn matches_promotion_adjustment(
    adjustment: &entities::cart_adjustment::Model,
    line_item_id: Option<Uuid>,
    source_id: &str,
) -> bool {
    adjustment.source_type == PROMOTION_ADJUSTMENT_SOURCE_TYPE
        && adjustment.cart_line_item_id == line_item_id
        && normalize_adjustment_source_id(adjustment.source_id.as_deref()).as_deref()
            == Some(source_id)
}

pub fn resolve_promotion_base_amount(
    line_items: &[entities::cart_line_item::Model],
    adjustments: &[entities::cart_adjustment::Model],
    line_item_id: Option<Uuid>,
    source_id: &str,
) -> CartResult<Decimal> {
    match line_item_id {
        Some(line_item_id) => {
            let line_item = line_items
                .iter()
                .find(|item| item.id == line_item_id)
                .ok_or(CartError::CartLineItemNotFound(line_item_id))?;
            let existing_adjustments = adjustments
                .iter()
                .filter(|adjustment| adjustment.cart_line_item_id == Some(line_item_id))
                .filter(|adjustment| {
                    !matches_promotion_adjustment(adjustment, Some(line_item_id), source_id)
                })
                .fold(Decimal::ZERO, |acc, adjustment| acc + adjustment.amount);
            Ok((line_item.total_price - existing_adjustments).max(Decimal::ZERO))
        }
        None => {
            let subtotal_amount = subtotal_amount(line_items);
            // Shipping-scoped adjustments discount the shipping charge, not the goods subtotal.
            let existing_adjustments = adjustments
                .iter()
                .filter(|adjustment| !is_shipping_adjustment(adjustment))
                .filter(|adjustment| !matches_promotion_adjustment(adjustment, None, source_id))
                .fold(Decimal::ZERO, |acc, adjustment| acc + adjustment.amount);
            Ok((subtotal_amount - existing_adjustments).max(Decimal::ZERO))
        }
    }
}

pub fn resolve_shipping_promotion_base_amount(
    shipping_total: Decimal,
    adjustments: &[entities::cart_adjustment::Model],
    source_id: &str,
) -> Decimal {
    let existing_adjustments = adjustments
        .iter()
        .filter(|adjustment| adjustment.cart_line_item_id.is_none())
        .filter(|adjustment| adjustment_scope(adjustment) == Some(SHIPPING_PROMOTION_SCOPE))
        .filter(|adjustment| !matches_promotion_adjustment(adjustment, None, source_id))
        .fold(Decimal::ZERO, |acc, adjustment| acc + adjustment.amount);
    (shipping_total - existing_adjustments).max(Decimal::ZERO)
}

pub fn promotion_metadata(
    metadata: Value,
    kind: CartPromotionKind,
    scope: &str,
    discount_percent: Option<Decimal>,
    fixed_amount: Option<Decimal>,
) -> Value {
    let mut metadata = match metadata {
        Value::Object(object) => object,
        _ => serde_json::Map::new(),
    };

    metadata.insert(
        "kind".to_string(),
        Value::from(match kind {
            CartPromotionKind::PercentageDiscount => "percentage_discount",
            CartPromotionKind::FixedDiscount => "fixed_discount",
        }),
    );
    metadata.insert("scope".to_string(), Value::from(scope));
    if let Some(discount_percent) = discount_percent {
        metadata.insert(
            "discount_percent".to_string(),
            Value::from(discount_percent.normalize().to_string()),
        );
    }
    if let Some(fixed_amount) = fixed_amount {
        metadata.insert(
            "fixed_amount".to_string(),
            Value::from(fixed_amount.normalize().to_string()),
        );
    }

    Value::Object(metadata)
}

pub fn adjustment_scope(adjustment: &entities::cart_adjustment::Model) -> Option<&str> {
    adjustment.metadata.get("scope").and_then(Value::as_str)
}

pub fn line_item_tax_class(metadata: &Value) -> Option<String> {
    metadata
        .get("tax_class")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub fn shipping_tax_class(metadata: &Value) -> Option<String> {
    metadata
        .get("tax_class")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub fn customer_tax_exempt(metadata: &Value) -> bool {
    metadata
        .get("customer_tax_exempt")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

pub async fn load_line_item_titles<C>(
    conn: &C,
    line_items: &[entities::cart_line_item::Model],
    preferred_locale: Option<&str>,
    tenant_default_locale: Option<&str>,
) -> CartResult<HashMap<Uuid, String>>
where
    C: sea_orm::ConnectionTrait,
{
    let mut titles = HashMap::new();
    if line_items.is_empty() {
        return Ok(titles);
    }

    let preferred_locale = preferred_locale.and_then(normalize_locale_tag);
    let fallback_locale = tenant_default_locale.and_then(normalize_locale_tag);
    let line_item_ids = line_items.iter().map(|item| item.id).collect::<Vec<_>>();
    let rows = entities::cart_line_item_translation::Entity::find()
        .filter(
            entities::cart_line_item_translation::Column::CartLineItemId
                .is_in(line_item_ids.clone()),
        )
        .all(conn)
        .await?;

    let mut rows_by_item = HashMap::<Uuid, Vec<entities::cart_line_item_translation::Model>>::new();
    for row in rows {
        rows_by_item
            .entry(row.cart_line_item_id)
            .or_default()
            .push(row);
    }

    for line_item in line_items {
        if let Some(title) = rows_by_item.remove(&line_item.id).and_then(|rows| {
            select_cart_line_item_title(
                &rows,
                preferred_locale.as_deref(),
                fallback_locale.as_deref(),
            )
        }) {
            titles.insert(line_item.id, title);
        }
    }

    Ok(titles)
}

pub fn select_cart_line_item_title(
    rows: &[entities::cart_line_item_translation::Model],
    preferred_locale: Option<&str>,
    fallback_locale: Option<&str>,
) -> Option<String> {
    let preferred_locale = preferred_locale.and_then(normalize_locale_tag);
    let fallback_locale = fallback_locale.and_then(normalize_locale_tag);

    preferred_locale
        .as_deref()
        .and_then(|preferred_locale| {
            rows.iter()
                .find(|row| normalize_locale_tag(&row.locale).as_deref() == Some(preferred_locale))
        })
        .or_else(|| {
            fallback_locale.as_deref().and_then(|fallback_locale| {
                rows.iter().find(|row| {
                    normalize_locale_tag(&row.locale).as_deref() == Some(fallback_locale)
                })
            })
        })
        .or_else(|| rows.first())
        .map(|row| row.title.clone())
}

pub async fn load_tenant_default_locale<C>(conn: &C, tenant_id: Uuid) -> CartResult<String>
where
    C: ConnectionTrait,
{
    let backend = conn.get_database_backend();
    let query = match backend {
        DatabaseBackend::Postgres => "SELECT default_locale FROM tenants WHERE id = $1",
        _ => "SELECT default_locale FROM tenants WHERE id = ?",
    };
    let row = conn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            query,
            vec![tenant_id.into()],
        ))
        .await?;

    let default_locale = row
        .and_then(|row| row.try_get::<String>("", "default_locale").ok())
        .as_deref()
        .map(normalize_locale_code)
        .transpose()?
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());

    Ok(default_locale)
}

// Database helper functions relocated from cart.rs for modular service sizing

pub async fn load_cart<C>(
    conn: &C,
    tenant_id: Uuid,
    cart_id: Uuid,
) -> CartResult<entities::cart::Model>
where
    C: ConnectionTrait,
{
    load_cart_in_tx(conn, tenant_id, cart_id).await
}

pub async fn load_cart_in_tx<C>(
    conn: &C,
    tenant_id: Uuid,
    cart_id: Uuid,
) -> CartResult<entities::cart::Model>
where
    C: ConnectionTrait,
{
    if tenant_id.is_nil() {
        return Err(CartError::Validation(
            "tenant_id must not be a nil UUID".to_string(),
        ));
    }
    if cart_id.is_nil() {
        return Err(CartError::Validation(
            "cart_id must not be a nil UUID".to_string(),
        ));
    }
    let cart = entities::cart::Entity::find_by_id(cart_id)
        .filter(entities::cart::Column::TenantId.eq(tenant_id))
        .one(conn)
        .await?
        .ok_or(CartError::CartNotFound(cart_id))?;
    Ok(cart)
}

pub async fn load_cart_for_update_in_tx<C>(
    conn: &C,
    tenant_id: Uuid,
    cart_id: Uuid,
) -> CartResult<entities::cart::Model>
where
    C: ConnectionTrait,
{
    if tenant_id.is_nil() {
        return Err(CartError::Validation(
            "tenant_id must not be a nil UUID".to_string(),
        ));
    }
    if cart_id.is_nil() {
        return Err(CartError::Validation(
            "cart_id must not be a nil UUID".to_string(),
        ));
    }
    let query = entities::cart::Entity::find_by_id(cart_id)
        .filter(entities::cart::Column::TenantId.eq(tenant_id));
    let cart = match conn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => {
            query.lock_exclusive().one(conn).await?
        }
        DatabaseBackend::Sqlite => {
            let statement = Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "UPDATE carts SET updated_at = updated_at WHERE tenant_id = ?1 AND id = ?2",
                [tenant_id.into(), cart_id.into()],
            );
            conn.execute_raw(statement).await?;
            query.one(conn).await?
        }
        _ => query.one(conn).await?,
    };
    cart.ok_or(CartError::CartNotFound(cart_id))
}

pub async fn build_response<C>(conn: &C, cart: entities::cart::Model) -> CartResult<CartResponse>
where
    C: ConnectionTrait,
{
    let line_items = entities::cart_line_item::Entity::find()
        .filter(entities::cart_line_item::Column::CartId.eq(cart.id))
        .order_by_asc(entities::cart_line_item::Column::CreatedAt)
        .all(conn)
        .await?;
    let tenant_default_locale = load_tenant_default_locale(conn, cart.tenant_id).await?;
    let title_map = load_line_item_titles(
        conn,
        &line_items,
        cart.locale_code.as_deref(),
        Some(tenant_default_locale.as_str()),
    )
    .await?;
    let adjustments = entities::cart_adjustment::Entity::find()
        .filter(entities::cart_adjustment::Column::CartId.eq(cart.id))
        .order_by_asc(entities::cart_adjustment::Column::CreatedAt)
        .all(conn)
        .await?;
    let tax_lines = entities::cart_tax_line::Entity::find()
        .filter(entities::cart_tax_line::Column::CartId.eq(cart.id))
        .order_by_asc(entities::cart_tax_line::Column::CreatedAt)
        .all(conn)
        .await?;
    let shipping_selections = entities::cart_shipping_selection::Entity::find()
        .filter(entities::cart_shipping_selection::Column::CartId.eq(cart.id))
        .all(conn)
        .await?;
    let subtotal_amount = subtotal_amount(&line_items);
    let adjustment_total = adjustment_total(&adjustments);
    let shipping_total = cart.shipping_total;
    let total_amount = cart.total_amount;
    let delivery_group_snapshots = collect_delivery_group_snapshots(&line_items)?;
    let selection_map = selection_map_from_records(&delivery_group_snapshots, shipping_selections);
    let delivery_groups = build_delivery_groups(
        cart.selected_shipping_option_id,
        &line_items,
        &selection_map,
    )?;
    let selected_shipping_option_id = match delivery_groups.len() {
        0 => cart.selected_shipping_option_id,
        1 => delivery_groups[0].selected_shipping_option_id,
        _ => None,
    };

    Ok(CartResponse {
        id: cart.id,
        tenant_id: cart.tenant_id,
        channel_id: cart.channel_id,
        channel_slug: cart.channel_slug,
        customer_id: cart.customer_id,
        email: cart.email,
        region_id: cart.region_id,
        country_code: cart.country_code,
        locale_code: cart.locale_code,
        selected_shipping_option_id,
        status: cart.status,
        currency_code: cart.currency_code,
        subtotal_amount,
        adjustment_total,
        shipping_total,
        total_amount,
        tax_total: cart.tax_total,
        metadata: cart.metadata,
        created_at: cart.created_at.with_timezone(&Utc),
        updated_at: cart.updated_at.with_timezone(&Utc),
        completed_at: cart.completed_at.map(|value| value.with_timezone(&Utc)),
        line_items: {
            let mut projected = Vec::with_capacity(line_items.len());
            for item in &line_items {
                let fulfillment_requirement =
                    line_item_fulfillment_requirement(&item.fulfillment_requirement)?;
                let shipping_profile_slug = match fulfillment_requirement {
                    CartLineFulfillmentRequirement::Digital => None,
                    CartLineFulfillmentRequirement::Physical => Some(
                        normalize_optional_shipping_profile_slug(Some(
                            item.shipping_profile_slug.as_str(),
                        ))
                        .ok_or_else(|| {
                            CartError::Validation(format!(
                                "physical cart line {} has no shipping profile",
                                item.id
                            ))
                        })?,
                    ),
                };
                let seller_id = seller_id_from_metadata(&item.metadata);
                projected.push(CartLineItemResponse {
                    id: item.id,
                    cart_id: item.cart_id,
                    product_id: item.product_id,
                    variant_id: item.variant_id,
                    fulfillment_requirement,
                    shipping_profile_slug,
                    seller_id,
                    seller_scope: None,
                    sku: item.sku.clone(),
                    title: title_map.get(&item.id).cloned().unwrap_or_default(),
                    quantity: item.quantity,
                    unit_price: item.unit_price,
                    total_price: item.total_price,
                    currency_code: item.currency_code.clone(),
                    metadata: item.metadata.clone(),
                    created_at: item.created_at.with_timezone(&Utc),
                    updated_at: item.updated_at.with_timezone(&Utc),
                });
            }
            projected
        },
        adjustments: adjustments
            .into_iter()
            .map(|adjustment| CartAdjustmentResponse {
                id: adjustment.id,
                cart_id: adjustment.cart_id,
                line_item_id: adjustment.cart_line_item_id,
                source_type: adjustment.source_type,
                source_id: adjustment.source_id,
                amount: adjustment.amount,
                currency_code: adjustment.currency_code,
                metadata: adjustment.metadata,
                created_at: adjustment.created_at.with_timezone(&Utc),
                updated_at: adjustment.updated_at.with_timezone(&Utc),
            })
            .collect(),
        tax_lines: tax_lines
            .into_iter()
            .map(|line| CartTaxLineResponse {
                id: line.id,
                cart_id: line.cart_id,
                line_item_id: line.cart_line_item_id,
                shipping_option_id: line.shipping_option_id,
                description: line.description,
                provider_id: line.provider_id,
                rate: line.rate,
                amount: line.amount,
                currency_code: line.currency_code,
                metadata: line.metadata,
                created_at: line.created_at.with_timezone(&Utc),
                updated_at: line.updated_at.with_timezone(&Utc),
            })
            .collect(),
        delivery_groups,
    })
}

pub async fn load_shipping_options(
    shipping_option_read_port: &dyn ShippingOptionReadPort,
    cart: &entities::cart::Model,
    shipping_option_ids: impl IntoIterator<Item = Uuid>,
) -> CartResult<Vec<ShippingOptionResponse>> {
    let mut ids = shipping_option_ids.into_iter().collect::<Vec<_>>();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let locale = cart
        .locale_code
        .as_deref()
        .and_then(normalize_locale_tag)
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());
    let mut context = PortContext::new(
        cart.tenant_id.to_string(),
        PortActor::service("rustok-cart.shipping"),
        locale,
        format!("cart-shipping:read-options:{}", cart.id),
    )
    .with_deadline(Duration::from_secs(2));
    if let Some(channel) = cart.channel_slug.as_deref() {
        context = context.with_channel(channel);
    }

    let mut options = Vec::with_capacity(ids.len());
    // A stalled provider must not hold the Cart writer transaction indefinitely.
    // The entire selected-option read adopts one budget, not a new one per group.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    for shipping_option_id in ids {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let mut option = tokio::time::timeout_at(
            deadline,
            shipping_option_read_port.read_shipping_option_projection(
                context.clone().with_deadline(remaining),
                ReadShippingOptionProjectionRequest {
                    shipping_option_id,
                    requested_locale: cart.locale_code.clone(),
                    tenant_default_locale: None,
                },
            ),
        )
        .await
        .unwrap_or_else(|_| {
            Err(rustok_api::PortError::timeout(
                "cart.shipping_option_timeout",
                "Fulfillment shipping option read timed out",
            ))
        })
        .map_err(|error| CartError::ShippingBoundary {
            kind: error.kind,
            code: error.code,
            message: error.message,
            retryable: error.retryable,
        })?;
        if option.tenant_id != cart.tenant_id
            || option.id != shipping_option_id
            || option.amount < Decimal::ZERO
        {
            return Err(CartError::ShippingBoundary {
                kind: rustok_api::PortErrorKind::InvariantViolation,
                code: "cart.shipping_projection_mismatch".into(),
                message: "Fulfillment returned an invalid shipping option projection".into(),
                retryable: false,
            });
        }
        if !option.active
            || !option
                .currency_code
                .eq_ignore_ascii_case(&cart.currency_code)
        {
            return Err(CartError::ShippingBoundary {
                kind: rustok_api::PortErrorKind::Validation,
                code: "cart.shipping_option_unavailable".into(),
                message: "Selected shipping option is inactive or uses another currency".into(),
                retryable: false,
            });
        }
        option.currency_code = cart.currency_code.clone();
        options.push(option);
    }
    Ok(options)
}

pub async fn load_shipping_total(
    cart: &entities::cart::Model,
    line_items: &[entities::cart_line_item::Model],
    shipping_selections: &[entities::cart_shipping_selection::Model],
    shipping_options: &[ShippingOptionResponse],
) -> CartResult<Decimal> {
    if collect_delivery_group_snapshots(line_items)?.is_empty() {
        return Ok(Decimal::ZERO);
    }
    if shipping_selections.is_empty() && cart.selected_shipping_option_id.is_none() {
        return Ok(Decimal::ZERO);
    }
    Ok(shipping_options
        .iter()
        .fold(Decimal::ZERO, |acc, option| acc + option.amount))
}

async fn recalculate_tax_lines(
    conn: &DatabaseTransaction,
    tax_calculation_port: &dyn TaxCalculationPort,
    region_tax_policy: &crate::CartRegionTaxPolicyRuntime,
    cart: &entities::cart::Model,
    line_items: &[entities::cart_line_item::Model],
    adjustments: &[entities::cart_adjustment::Model],
    shipping_options: &[ShippingOptionResponse],
) -> CartResult<(Decimal, bool)> {
    entities::cart_tax_line::Entity::delete_many()
        .filter(entities::cart_tax_line::Column::CartId.eq(cart.id))
        .exec(conn)
        .await?;

    let Some(region_id) = cart.region_id else {
        return Ok((Decimal::ZERO, false));
    };

    let projection = tokio::time::timeout(
        Duration::from_secs(2),
        region_tax_policy.read_in(
            conn,
            cart_tax_port_context(cart),
            RegionTaxPolicyReadRequest {
                region_id,
                channel_id: cart.channel_id,
            },
        ),
    )
    .await
    .unwrap_or_else(|_| {
        Err(PortError::timeout(
            "cart.region_policy_timeout",
            "Region tax policy read timed out",
        ))
    })
    .map_err(cart_tax_port_error)?
    .ok_or_else(|| CartError::Validation("Region not found for cart".to_string()))?;
    if projection.tenant_id != cart.tenant_id
        || projection.region_id != region_id
        || projection.channel_id != cart.channel_id
    {
        return Err(cart_tax_port_error(PortError::invariant_violation(
            "cart.region_policy_mismatch",
            "Region returned a mismatched tax policy projection",
        )));
    }
    let policy = projection.policy;
    let now = Utc::now();
    let mut taxable_amounts = Vec::new();

    // Cart-level discounts reduce the goods tax base together with the order total, and shipping
    // discounts reduce the shipping tax base; each discount is spread once over its own base
    // instead of being repeated for every line or shipping option.
    let mut cart_level_discount = Decimal::ZERO;
    let mut shipping_discount = Decimal::ZERO;
    for adjustment in adjustments
        .iter()
        .filter(|adjustment| adjustment.cart_line_item_id.is_none())
    {
        if is_shipping_adjustment(adjustment) {
            shipping_discount += adjustment.amount;
        } else {
            cart_level_discount += adjustment.amount;
        }
    }

    let mut priced_lines = Vec::new();
    for item in line_items {
        let line_adjustments = adjustments
            .iter()
            .filter(|adjustment| adjustment.cart_line_item_id == Some(item.id))
            .fold(Decimal::ZERO, |acc, adjustment| acc + adjustment.amount);
        let net_item_price = (item.total_price - line_adjustments).max(Decimal::ZERO);
        if net_item_price <= Decimal::ZERO {
            continue;
        }
        priced_lines.push((item, net_item_price));
    }
    priced_lines.sort_by_key(|(item, _)| item.id);
    let line_nets = priced_lines.iter().map(|(_, net)| *net).collect::<Vec<_>>();
    let line_discount_shares =
        allocate_discount_over_nets(&line_nets, cart_level_discount, &cart.currency_code)?;
    for ((item, net_item_price), discount_share) in priced_lines.iter().zip(line_discount_shares) {
        let taxable_amount = *net_item_price - discount_share;
        if taxable_amount <= Decimal::ZERO {
            continue;
        }
        taxable_amounts.push(TaxableAmount {
            line_item_id: Some(item.id),
            shipping_option_id: None,
            item_tax_class: line_item_tax_class(&item.metadata),
            shipping_tax_class: None,
            description: Some("line_item".to_string()),
            amount: taxable_amount,
        });
    }

    let taxable_options = shipping_options
        .iter()
        .filter(|option| option.currency_code == cart.currency_code)
        .collect::<Vec<_>>();
    let option_amounts = taxable_options
        .iter()
        .map(|option| option.amount)
        .collect::<Vec<_>>();
    let shipping_discount_shares =
        allocate_discount_over_nets(&option_amounts, shipping_discount, &cart.currency_code)?;
    for (option, discount_share) in taxable_options.iter().zip(shipping_discount_shares) {
        let net_shipping_amount = (option.amount - discount_share).max(Decimal::ZERO);
        if net_shipping_amount <= Decimal::ZERO {
            continue;
        }
        taxable_amounts.push(TaxableAmount {
            line_item_id: None,
            shipping_option_id: Some(option.id),
            item_tax_class: None,
            shipping_tax_class: shipping_tax_class(&option.metadata),
            description: Some("shipping".to_string()),
            amount: net_shipping_amount,
        });
    }

    let request = TaxCalculationInput {
        currency_code: cart.currency_code.clone(),
        channel_id: cart.channel_id,
        customer_tax_exempt: customer_tax_exempt(&cart.metadata),
        policy: TaxPolicySnapshot {
            provider_id: policy.provider_id,
            channel_provider_id: policy.channel_provider_id,
            country_code: cart.country_code.clone(),
            tax_rate: policy.tax_rate,
            tax_included: policy.tax_included,
            country_rules: policy
                .country_rules
                .into_iter()
                .map(|policy| TaxPolicyCountryRule {
                    country_code: policy.country_code,
                    tax_rate: policy.tax_rate,
                    tax_included: policy.tax_included,
                })
                .collect(),
        },
        taxable_amounts,
    };
    let expected_currency = rustok_tax_ports::validate_calculation_request(&request)
        .map_err(|violation| cart_tax_port_error(violation.into_port_error()))?;
    let exempt = request.customer_tax_exempt;
    let targets = request
        .taxable_amounts
        .iter()
        .map(|amount| (amount.line_item_id, amount.shipping_option_id))
        .collect::<HashSet<_>>();
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        tax_calculation_port.calculate_tax(cart_tax_port_context(cart), request),
    )
    .await
    .unwrap_or_else(|_| {
        Err(PortError::timeout(
            "cart.tax_timeout",
            "Tax calculation timed out",
        ))
    })
    .map_err(cart_tax_port_error)?;
    // A host-selected provider is not necessarily the native owner adapter.
    // Apply the same public invariants before retaining any provider snapshot.
    rustok_tax_ports::validate_calculation_result(&expected_currency, exempt, &targets, &result)
        .map_err(|violation| cart_tax_port_error(violation.into_port_error()))?;
    if result.lines.iter().any(|line| {
        !money::round_to_currency(line.amount, &cart.currency_code)
            .is_ok_and(|rounded| rounded == line.amount)
    }) {
        return Err(cart_tax_port_error(PortError::invariant_violation(
            "cart.tax_precision_invalid",
            "Tax provider returned a non-canonical currency amount",
        )));
    }

    let tax_lines = result
        .lines
        .into_iter()
        .map(|line| entities::cart_tax_line::ActiveModel {
            id: Set(generate_id()),
            cart_id: Set(cart.id),
            cart_line_item_id: Set(line.line_item_id),
            shipping_option_id: Set(line.shipping_option_id),
            description: Set(line.description),
            provider_id: Set(line.provider_id),
            rate: Set(line.rate),
            amount: Set(line.amount),
            currency_code: Set(line.currency_code.trim().to_ascii_uppercase()),
            metadata: Set(line.metadata),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        })
        .collect::<Vec<_>>();

    if !tax_lines.is_empty() {
        entities::cart_tax_line::Entity::insert_many(tax_lines)
            .exec(conn)
            .await?;
    }

    Ok((result.tax_total, result.tax_included))
}

pub(crate) async fn recalculate_totals(
    conn: &DatabaseTransaction,
    tax_calculation_port: &dyn TaxCalculationPort,
    shipping_option_read_port: &dyn ShippingOptionReadPort,
    region_tax_policy: &crate::CartRegionTaxPolicyRuntime,
    cart: entities::cart::Model,
) -> CartResult<()> {
    let cart = entities::cart::Entity::find_by_id(cart.id)
        .one(conn)
        .await?
        .ok_or(CartError::CartNotFound(cart.id))?;
    let line_items = entities::cart_line_item::Entity::find()
        .filter(entities::cart_line_item::Column::CartId.eq(cart.id))
        .all(conn)
        .await?;
    let adjustments = entities::cart_adjustment::Entity::find()
        .filter(entities::cart_adjustment::Column::CartId.eq(cart.id))
        .all(conn)
        .await?;
    let shipping_selections = entities::cart_shipping_selection::Entity::find()
        .filter(entities::cart_shipping_selection::Column::CartId.eq(cart.id))
        .all(conn)
        .await?;
    let physical_groups = collect_delivery_group_snapshots(&line_items)?;
    let selected_shipping_option_ids = if physical_groups.is_empty() {
        Vec::new()
    } else if shipping_selections.is_empty() {
        cart.selected_shipping_option_id.into_iter().collect()
    } else {
        shipping_selections
            .iter()
            .filter_map(|selection| selection.selected_shipping_option_id)
            .collect()
    };
    let shipping_options = load_shipping_options(
        shipping_option_read_port,
        &cart,
        selected_shipping_option_ids,
    )
    .await?;
    let shipping_total =
        load_shipping_total(&cart, &line_items, &shipping_selections, &shipping_options).await?;
    let (tax_total, tax_included) = recalculate_tax_lines(
        conn,
        tax_calculation_port,
        region_tax_policy,
        &cart,
        &line_items,
        &adjustments,
        &shipping_options,
    )
    .await?;
    let subtotal = subtotal_amount(&line_items);
    let (goods_adjustments, shipping_adjustments) = split_adjustment_totals(&adjustments);
    let payable = payable_before_tax(
        subtotal,
        goods_adjustments,
        shipping_total,
        shipping_adjustments,
    );
    let total_amount = if tax_included {
        if tax_total > payable {
            return Err(cart_tax_port_error(PortError::invariant_violation(
                "cart.tax_included_exceeds_payable",
                "Included tax exceeds the payable amount",
            )));
        }
        payable
    } else {
        payable.checked_add(tax_total).ok_or_else(|| {
            cart_tax_port_error(PortError::invariant_violation(
                "cart.tax_total_overflow",
                "Tax causes the payable amount to exceed the decimal range",
            ))
        })?
    };

    let mut active: entities::cart::ActiveModel = cart.into();
    active.shipping_total = Set(shipping_total);
    active.total_amount = Set(total_amount);
    active.tax_total = Set(tax_total);
    active.updated_at = Set(Utc::now().into());
    active.update(conn).await?;
    Ok(())
}

pub async fn apply_shipping_selection_patch<C>(
    conn: &C,
    cart: &entities::cart::Model,
    input: &UpdateCartContextInput,
) -> CartResult<()>
where
    C: ConnectionTrait,
{
    let line_items = entities::cart_line_item::Entity::find()
        .filter(entities::cart_line_item::Column::CartId.eq(cart.id))
        .all(conn)
        .await?;
    let available_group_snapshots = collect_delivery_group_snapshots(&line_items)?;
    let existing = entities::cart_shipping_selection::Entity::find()
        .filter(entities::cart_shipping_selection::Column::CartId.eq(cart.id))
        .all(conn)
        .await?;
    let desired = resolve_shipping_selection_patch(
        &available_group_snapshots,
        selection_map_from_records(&available_group_snapshots, existing),
        cart.selected_shipping_option_id,
        input,
    )?;

    store_shipping_selections(conn, cart.id, desired).await?;
    reconcile_cart_shipping_state(conn, cart.id).await
}

/// Canonical full-replacement shipping interpretation, shared by persisted and hypothetical
/// context application. A wildcard seller selection must not overlap another resolved group.
pub(super) fn resolve_shipping_selection_patch(
    available_group_snapshots: &BTreeSet<DeliveryGroupSnapshot>,
    mut desired: BTreeMap<DeliveryGroupKey, Option<Uuid>>,
    current_selected_shipping_option_id: Option<Uuid>,
    input: &UpdateCartContextInput,
) -> CartResult<BTreeMap<DeliveryGroupKey, Option<Uuid>>> {
    if let Some(shipping_selections) = &input.shipping_selections {
        desired.clear();
        let mut selected_keys = BTreeSet::new();
        for selection in shipping_selections {
            let normalized =
                normalize_shipping_profile_slug(Some(selection.shipping_profile_slug.as_str()));
            let normalized_seller_id = normalize_seller_id(selection.seller_id.as_deref());
            let matching_keys = matching_delivery_group_keys(
                available_group_snapshots,
                normalized.as_str(),
                normalized_seller_id.as_deref(),
                None,
            );
            if matching_keys.is_empty() {
                return Err(CartError::Validation(format!(
                    "shipping selection references unavailable delivery group {}",
                    selection.shipping_profile_slug
                )));
            }
            for key in matching_keys {
                if !selected_keys.insert(key.clone()) {
                    return Err(CartError::Validation(
                        "Shipping context selects an overlapping delivery group twice".into(),
                    ));
                }
                desired.insert(key, selection.selected_shipping_option_id);
            }
        }
    } else if available_group_snapshots.len() <= 1 {
        if let Some(group) = available_group_snapshots.iter().next() {
            let option_id = input.selected_shipping_option_id;
            desired.insert(group.key.clone(), option_id);
        } else {
            desired.clear();
        }
    } else if input.selected_shipping_option_id != current_selected_shipping_option_id
        && input.selected_shipping_option_id.is_some()
    {
        return Err(CartError::Validation(
            "selected_shipping_option_id can only be used for carts with a single delivery group"
                .to_string(),
        ));
    }

    Ok(desired)
}

pub async fn store_shipping_selections<C>(
    conn: &C,
    cart_id: Uuid,
    desired: BTreeMap<DeliveryGroupKey, Option<Uuid>>,
) -> CartResult<()>
where
    C: ConnectionTrait,
{
    let existing = entities::cart_shipping_selection::Entity::find()
        .filter(entities::cart_shipping_selection::Column::CartId.eq(cart_id))
        .all(conn)
        .await?;
    let existing_map = existing
        .into_iter()
        .map(|selection| {
            (
                DeliveryGroupKey {
                    shipping_profile_slug: selection.shipping_profile_slug.clone(),
                    seller_id: normalize_seller_id(selection.seller_id.as_deref()),
                    seller_scope: None,
                },
                selection,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let now = Utc::now();

    for (group_key, selected_shipping_option_id) in &desired {
        if let Some(current) = existing_map.get(group_key) {
            let mut active: entities::cart_shipping_selection::ActiveModel = current.clone().into();
            active.selected_shipping_option_id = Set(*selected_shipping_option_id);
            active.updated_at = Set(now.into());
            active.update(conn).await?;
        } else {
            entities::cart_shipping_selection::ActiveModel {
                id: Set(generate_id()),
                cart_id: Set(cart_id),
                shipping_profile_slug: Set(group_key.shipping_profile_slug.clone()),
                seller_id: Set(group_key.seller_id.clone()),
                seller_scope: Set(group_key.seller_scope.clone()),
                selected_shipping_option_id: Set(*selected_shipping_option_id),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(conn)
            .await?;
        }
    }

    for (group_key, current) in existing_map {
        if !desired.contains_key(&group_key) {
            let active: entities::cart_shipping_selection::ActiveModel = current.into();
            active.delete(conn).await?;
        }
    }

    Ok(())
}

#[tracing::instrument(skip(conn))]
pub async fn reconcile_cart_shipping_state<C>(conn: &C, cart_id: Uuid) -> CartResult<()>
where
    C: ConnectionTrait,
{
    let cart = entities::cart::Entity::find_by_id(cart_id)
        .one(conn)
        .await?
        .ok_or(CartError::CartNotFound(cart_id))?;
    let line_items = entities::cart_line_item::Entity::find()
        .filter(entities::cart_line_item::Column::CartId.eq(cart_id))
        .order_by_asc(entities::cart_line_item::Column::CreatedAt)
        .all(conn)
        .await?;
    let delivery_group_snapshots = collect_delivery_group_snapshots(&line_items)?;
    let mut desired = entities::cart_shipping_selection::Entity::find()
        .filter(entities::cart_shipping_selection::Column::CartId.eq(cart_id))
        .all(conn)
        .await
        .map(|records| selection_map_from_records(&delivery_group_snapshots, records))?;

    if delivery_group_snapshots.len() == 1
        && !line_items.is_empty()
        && let Some(group) = delivery_group_snapshots.iter().next()
        && !desired.contains_key(&group.key)
        && cart.selected_shipping_option_id.is_some()
    {
        desired.insert(group.key.clone(), cart.selected_shipping_option_id);
    }

    store_shipping_selections(conn, cart_id, desired.clone()).await?;

    let legacy_selected_shipping_option_id = match delivery_group_snapshots.len() {
        0 => {
            if line_items.is_empty() {
                cart.selected_shipping_option_id
            } else {
                None
            }
        }
        1 => delivery_group_snapshots
            .iter()
            .next()
            .and_then(|group| desired.get(&group.key).copied().flatten()),
        _ => None,
    };
    if cart.selected_shipping_option_id != legacy_selected_shipping_option_id {
        let mut active: entities::cart::ActiveModel = cart.into();
        active.selected_shipping_option_id = Set(legacy_selected_shipping_option_id);
        active.updated_at = Set(Utc::now().into());
        active.update(conn).await?;
    }
    Ok(())
}

pub async fn replace_pricing_adjustments<C>(
    conn: &C,
    cart_id: Uuid,
    currency_code: &str,
    updates: Vec<(Uuid, Option<CartPricingAdjustmentUpdate>)>,
) -> CartResult<()>
where
    C: ConnectionTrait,
{
    if updates.is_empty() {
        return Ok(());
    }

    let line_item_ids = updates
        .iter()
        .map(|(line_item_id, _)| *line_item_id)
        .collect::<Vec<_>>();
    entities::cart_adjustment::Entity::delete_many()
        .filter(entities::cart_adjustment::Column::CartId.eq(cart_id))
        .filter(entities::cart_adjustment::Column::SourceType.eq(PRICING_ADJUSTMENT_SOURCE_TYPE))
        .filter(entities::cart_adjustment::Column::CartLineItemId.is_in(line_item_ids))
        .exec(conn)
        .await?;

    let now = Utc::now();
    for (line_item_id, adjustment) in updates {
        let Some(adjustment) = adjustment else {
            continue;
        };
        if adjustment.amount <= Decimal::ZERO {
            continue;
        }

        entities::cart_adjustment::ActiveModel {
            id: Set(generate_id()),
            cart_id: Set(cart_id),
            cart_line_item_id: Set(Some(line_item_id)),
            source_type: Set(PRICING_ADJUSTMENT_SOURCE_TYPE.to_string()),
            source_id: Set(normalize_adjustment_source_id(
                adjustment.source_id.as_deref(),
            )),
            amount: Set(adjustment.amount),
            currency_code: Set(currency_code.to_ascii_uppercase()),
            metadata: Set(sanitize_adjustment_metadata(adjustment.metadata)),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(conn)
        .await?;
    }

    Ok(())
}

/// Rounds a major-unit amount to the minor-unit precision of the given currency.
///
/// Money arithmetic inside a cart must use the tenant's currency precision, not a hard-coded two
/// decimals: 0-decimal currencies (JPY/ISK/…) would otherwise gain a phantom fractional part and
/// 3-decimal currencies (BHD/KWD/…) would lose the third decimal before the amount is converted to
/// minor units for the provider. The currency table and the rounding rule live in the canonical
/// owner (`rustok_core::money`, see ECOM-MONEY-02 in
/// `docs/audits/ecommerce-deep-review-2026-10-07.md`); this function only maps its typed error into
/// [`CartError`].
pub fn round_to_currency(amount: Decimal, currency_code: &str) -> CartResult<Decimal> {
    money::round_to_currency(amount, currency_code)
        .map_err(|error| CartError::Validation(error.to_string()))
}

#[tracing::instrument(skip(conn))]
pub async fn update_line_item_marketplace_snapshot_in_tx<C>(
    conn: &C,
    line_item_id: Uuid,
    quantity: i32,
    unit_price: Decimal,
    discount_amount_decimal: Option<Decimal>,
) -> CartResult<()>
where
    C: ConnectionTrait,
{
    if let Some(snapshot) =
        entities::cart_line_item_marketplace_snapshot::Entity::find_by_id(line_item_id)
            .one(conn)
            .await?
    {
        let exponent = u8::try_from(snapshot.currency_exponent).map_err(|_| {
            CartError::Validation(format!(
                "stored currency exponent {} is not a supported minor-unit exponent",
                snapshot.currency_exponent
            ))
        })?;
        let unit_amount = money::to_fixed_point_units(unit_price, exponent).map_err(|error| {
            CartError::Validation(format!(
                "marketplace unit price {unit_price} cannot be converted to minor units: {error}"
            ))
        })?;
        let subtotal_amount = unit_amount
            .checked_mul(i64::from(quantity))
            .ok_or_else(|| CartError::Validation("marketplace subtotal overflow".to_string()))?;
        let discount_amount = match discount_amount_decimal {
            Some(discount) => money::to_fixed_point_units(discount, exponent)
                .map_err(|error| {
                    CartError::Validation(format!(
                        "marketplace discount {discount} is not convertible to minor units: {error}"
                    ))
                })?
                .min(subtotal_amount),
            None => 0,
        };
        let total_amount = subtotal_amount
            .checked_sub(discount_amount)
            .and_then(|val| val.checked_add(snapshot.tax_amount))
            .ok_or_else(|| CartError::Validation("marketplace total overflow".to_string()))?;

        let mut active: entities::cart_line_item_marketplace_snapshot::ActiveModel =
            snapshot.into();
        active.unit_amount = Set(unit_amount);
        active.subtotal_amount = Set(subtotal_amount);
        active.discount_amount = Set(discount_amount);
        active.total_amount = Set(total_amount);
        active.updated_at = Set(Utc::now().fixed_offset());
        active.update(conn).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tax_class_helpers_read_trimmed_tax_classes() {
        let metadata = json!({"tax_class": " standard "});
        assert_eq!(line_item_tax_class(&metadata).as_deref(), Some("standard"));
        assert_eq!(shipping_tax_class(&metadata).as_deref(), Some("standard"));
    }

    #[test]
    fn customer_tax_exempt_helper_defaults_to_false() {
        assert!(!customer_tax_exempt(&json!({})));
        assert!(!customer_tax_exempt(&json!({"customer_tax_exempt": "yes"})));
        assert!(customer_tax_exempt(&json!({"customer_tax_exempt": true})));
    }

    #[test]
    fn digital_line_never_receives_shipping_profile() {
        assert_eq!(
            normalize_line_item_shipping_profile(CartLineFulfillmentRequirement::Digital, None,)
                .expect("digital line without profile is valid"),
            None
        );
        assert!(
            normalize_line_item_shipping_profile(
                CartLineFulfillmentRequirement::Digital,
                Some("default"),
            )
            .is_err()
        );
    }

    #[test]
    fn physical_line_requires_and_normalizes_shipping_profile() {
        assert_eq!(
            normalize_line_item_shipping_profile(
                CartLineFulfillmentRequirement::Physical,
                Some("  Express "),
            )
            .expect("physical line should normalize its profile")
            .as_deref(),
            Some("express")
        );
        assert_eq!(
            normalize_line_item_shipping_profile(CartLineFulfillmentRequirement::Physical, None,)
                .expect("physical line defaults to default profile")
                .as_deref(),
            Some(DEFAULT_SHIPPING_PROFILE_SLUG)
        );
        assert!(
            normalize_line_item_shipping_profile(
                CartLineFulfillmentRequirement::Physical,
                Some("   "),
            )
            .is_err()
        );
    }

    #[test]
    fn digital_lines_do_not_create_delivery_groups() {
        let groups = collect_delivery_group_snapshots(&[]).expect("empty cart has no groups");
        assert!(groups.is_empty());
    }

    #[test]
    fn payable_before_tax_clamps_goods_and_shipping_independently() {
        // Goods fully discounted and shipping fully discounted: nothing is payable.
        assert_eq!(
            payable_before_tax(
                Decimal::from(10),
                Decimal::from(10),
                Decimal::from(5),
                Decimal::from(5),
            ),
            Decimal::ZERO
        );
        // A goods discount larger than the subtotal must not eat the shipping charge.
        assert_eq!(
            payable_before_tax(
                Decimal::from(10),
                Decimal::from(15),
                Decimal::from(5),
                Decimal::ZERO,
            ),
            Decimal::from(5)
        );
        // A shipping discount larger than shipping must not reduce the goods.
        assert_eq!(
            payable_before_tax(
                Decimal::from(10),
                Decimal::ZERO,
                Decimal::from(5),
                Decimal::from(8),
            ),
            Decimal::from(10)
        );
    }

    #[test]
    fn allocate_discount_over_nets_spreads_discount_and_absorbs_rounding() {
        let nets = [Decimal::from(10), Decimal::from(10), Decimal::from(10)];
        let shares = allocate_discount_over_nets(&nets, Decimal::ONE, "USD")
            .expect("allocation must succeed");
        assert_eq!(shares.len(), 3);
        assert_eq!(
            shares.iter().fold(Decimal::ZERO, |acc, share| acc + *share),
            Decimal::ONE
        );
        assert!(shares.iter().all(|share| *share <= Decimal::from(10)));
    }

    #[test]
    fn allocate_discount_over_nets_never_exceeds_base_or_discount() {
        let nets = [Decimal::from(4), Decimal::from(6)];
        let shares = allocate_discount_over_nets(&nets, Decimal::from(100), "USD")
            .expect("allocation must succeed");
        assert_eq!(shares, vec![Decimal::from(4), Decimal::from(6)]);

        let none = allocate_discount_over_nets(&nets, Decimal::ZERO, "USD")
            .expect("allocation must succeed");
        assert_eq!(none, vec![Decimal::ZERO, Decimal::ZERO]);

        let empty =
            allocate_discount_over_nets(&[], Decimal::ONE, "USD").expect("allocation must succeed");
        assert!(empty.is_empty());
    }
}
