use rust_decimal::Decimal;
use sea_orm::sea_query::Expr;
use sea_orm::{
    AccessMode, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseTransaction,
    EntityTrait, ExprTrait, IsolationLevel, QueryFilter, QueryOrder, QuerySelect, Statement,
    TransactionTrait,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{PortCallPolicy, PortContext, PortError, normalize_locale_tag};
use rustok_commerce_foundation::error::{CommerceError, CommerceResult};
use rustok_core::money;

use super::PricingService;
use super::resolution::{self, ResolutionError};
use super::types::*;
use crate::entities::{price, price_list, price_list_translation};

impl PricingService {
    #[instrument(skip(self))]
    pub async fn preview_percentage_discount(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
        currency_code: &str,
        discount_percent: Decimal,
    ) -> CommerceResult<PriceAdjustmentPreview> {
        self.preview_percentage_discount_with_channel(
            tenant_id,
            variant_id,
            currency_code,
            discount_percent,
            None,
            None,
        )
        .await
    }

    #[instrument(skip(self))]
    pub async fn preview_percentage_discount_with_channel(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
        currency_code: &str,
        discount_percent: Decimal,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
    ) -> CommerceResult<PriceAdjustmentPreview> {
        self.preview_scoped_percentage_discount(
            tenant_id,
            variant_id,
            currency_code,
            discount_percent,
            None,
            channel_id,
            channel_slug,
        )
        .await
    }

    #[instrument(skip(self))]
    pub async fn preview_price_list_percentage_discount(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
        price_list_id: Uuid,
        currency_code: &str,
        discount_percent: Decimal,
    ) -> CommerceResult<PriceAdjustmentPreview> {
        self.preview_price_list_percentage_discount_with_channel(
            tenant_id,
            variant_id,
            price_list_id,
            currency_code,
            discount_percent,
            None,
            None,
        )
        .await
    }

    #[instrument(skip(self))]
    #[allow(clippy::too_many_arguments)]
    pub async fn preview_price_list_percentage_discount_with_channel(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
        price_list_id: Uuid,
        currency_code: &str,
        discount_percent: Decimal,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
    ) -> CommerceResult<PriceAdjustmentPreview> {
        let channel_slug = normalize_channel_slug(channel_slug.as_deref());
        self.preview_scoped_percentage_discount(
            tenant_id,
            variant_id,
            currency_code,
            discount_percent,
            Some(price_list_id),
            channel_id,
            channel_slug,
        )
        .await
    }

    #[instrument(skip(self))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn preview_scoped_percentage_discount(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
        currency_code: &str,
        discount_percent: Decimal,
        price_list_id: Option<Uuid>,
        channel_id: Option<Uuid>,
        channel_slug: Option<String>,
    ) -> CommerceResult<PriceAdjustmentPreview> {
        self.require_embedded_variant_service_state()?;
        let currency_code = normalize_resolution_currency(currency_code)?;
        validate_discount_percent(discount_percent)?;
        let txn = self
            .begin_price_reference_snapshot(tenant_id, variant_id)
            .await?;
        self.ensure_variant_tenant(&txn, tenant_id, variant_id)
            .await?;
        let price_list_id = resolve_requested_price_list_id(
            &txn,
            tenant_id,
            price_list_id,
            channel_id,
            channel_slug.as_deref(),
        )
        .await?;
        let price = self
            .find_canonical_price_row(
                &txn,
                tenant_id,
                variant_id,
                &currency_code,
                price_list_id,
                channel_id,
                channel_slug.as_deref(),
            )
            .await?;
        txn.rollback().await?;
        percentage_discount_preview(&price, &currency_code, discount_percent)
    }

    #[instrument(skip(self))]
    pub async fn get_price(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
        currency_code: &str,
    ) -> CommerceResult<Option<Decimal>> {
        let txn = self
            .begin_price_reference_snapshot(tenant_id, variant_id)
            .await?;
        self.ensure_variant_tenant(&txn, tenant_id, variant_id)
            .await?;
        let mut prices = price::Entity::find()
            .filter(price::Column::VariantId.eq(variant_id))
            .filter(price::Column::CurrencyCode.eq(currency_code))
            .filter(crate::services::bootstrap::catalog_base_scope())
            .limit(2)
            .all(&txn)
            .await?;
        txn.rollback().await?;
        if prices.len() > 1 {
            return Err(ResolutionError::Ambiguous.into_commerce());
        }
        Ok(prices.pop().map(|price| price.amount))
    }

    #[instrument(skip(self))]
    pub async fn get_variant_prices(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> CommerceResult<Vec<price::Model>> {
        let txn = self
            .begin_price_reference_snapshot(tenant_id, variant_id)
            .await?;
        self.ensure_variant_tenant(&txn, tenant_id, variant_id)
            .await?;
        let prices = price::Entity::find()
            .filter(price::Column::VariantId.eq(variant_id))
            .all(&txn)
            .await?;
        txn.rollback().await?;

        Ok(prices)
    }

    async fn begin_price_reference_snapshot(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> CommerceResult<DatabaseTransaction> {
        self.require_embedded_variant_service_state()?;
        if tenant_id.is_nil() || variant_id.is_nil() {
            return Err(CommerceError::Validation(
                "tenant_id and variant_id must not be nil UUIDs".into(),
            ));
        }
        if self
            .product_catalog_read_runtime
            .variant_pricing_reference_port()
            .is_none()
        {
            return Err(super::scope::product_reference_unavailable());
        }
        match self.db.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => Ok(self
                .db
                .begin_with_config(
                    Some(IsolationLevel::RepeatableRead),
                    Some(AccessMode::ReadOnly),
                )
                .await?),
            _ => Ok(self.db.begin().await?),
        }
    }

    #[instrument(skip(self, context, pricing, variant_id))]
    pub async fn resolve_variant_price(
        &self,
        context: PortContext,
        variant_id: Uuid,
        pricing: PriceResolutionContext,
    ) -> Result<Option<ResolvedPrice>, PortError> {
        let mut batch = crate::PricingReadPort::resolve_product_prices(
            self,
            context,
            crate::ResolveProductPricesRequest {
                product_id: None,
                variant_ids: vec![variant_id],
                pricing,
            },
        )
        .await?;
        let line = batch.items.pop().ok_or_else(|| {
            PortError::invariant_violation(
                "pricing.resolution_incomplete",
                "SKU quote could not be completed safely",
            )
        })?;
        Ok(line.price)
    }

    pub(crate) async fn resolve_price_snapshot(
        &self,
        tenant_id: Uuid,
        variant_ids: Vec<Uuid>,
        context: PriceResolutionContext,
    ) -> Result<PriceResolutionBatch, ResolutionError> {
        if tenant_id.is_nil() {
            return Err(
                CommerceError::Validation("tenant_id must not be a nil UUID".to_string()).into(),
            );
        }
        let context = normalize_resolution_context(context)?;
        let txn = match self.db.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => {
                self.db
                    .begin_with_config(
                        Some(IsolationLevel::RepeatableRead),
                        Some(AccessMode::ReadOnly),
                    )
                    .await?
            }
            DatabaseBackend::Sqlite => self.db.begin().await?,
            _ => {
                return Err(CommerceError::Validation(
                    "Pricing snapshot backend is unsupported".into(),
                )
                .into());
            }
        };
        let snapshot = Self::resolve_price_snapshot_in(
            &txn,
            tenant_id,
            variant_ids,
            context,
            chrono::Utc::now(),
        )
        .await?;
        txn.commit().await?;
        Ok(snapshot)
    }

    /// Quote a bounded cohort already admitted by Product and Channel in this
    /// caller-owned repeatable-read snapshot. The host must also authorize any
    /// selected price list for the audience; Pricing checks its tenant, channel
    /// and active window. No independent snapshot or history-derived price.
    /// An explicit Region must belong to the tenant and match the quote currency.
    pub async fn resolve_admitted_catalog_prices_in(
        txn: &DatabaseTransaction,
        caller: &PortContext,
        variant_ids: Vec<Uuid>,
        context: PriceResolutionContext,
        product_reference: Option<&crate::NativeProductVariantPricingReferencePort>,
        region_currency_read: Option<crate::PricingRegionCurrencyTransactionRead>,
    ) -> Result<BTreeMap<Uuid, Option<ResolvedPrice>>, PortError> {
        use crate::ports::diagnostics::{
            parse_port_tenant_id, pricing_error_to_port_error, read_with_deadline,
            resolution_error_to_port_error,
        };
        const OPERATION: &str = "resolve_admitted_catalog_prices_in";
        caller.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_port_tenant_id(caller, OPERATION)?;
        let context = normalize_resolution_context(context)
            .map_err(|err| pricing_error_to_port_error(caller, OPERATION, err))?;
        if txn.get_database_backend() != DatabaseBackend::Postgres
            || context.channel_id.is_none()
            || context.channel_slug.is_none()
            || context.channel_slug != caller.channel
            || variant_ids.len() > crate::MAX_PRICE_RESOLUTION_VARIANTS
            || variant_ids.iter().any(Uuid::is_nil)
            || variant_ids.iter().copied().collect::<BTreeSet<_>>().len() != variant_ids.len()
        {
            return Err(PortError::validation(
                "pricing.catalog_quote_scope_invalid",
                "Invalid embedded catalog price quote scope",
            ));
        }
        read_with_deadline(caller, async {
            if let Some(region_id) = context.region_id {
                let read = region_currency_read
                    .ok_or_else(crate::ports::read::region_provider_unavailable)?;
                let projection = read(txn, caller.clone(), region_id).await.map_err(|err| {
                    crate::ports::diagnostics::resolution_scope_error(
                        err,
                        "pricing.region_invalid",
                        "requested region is not available",
                    )
                })?;
                if projection.as_ref().is_some_and(|value| {
                    value.tenant_id != tenant_id || value.region_id != region_id
                }) {
                    return Err(crate::ports::read::invalid_region_projection());
                }
                crate::ports::read::validate_quote_region_currency(
                    projection
                        .as_ref()
                        .map(|value| value.currency_code.as_str()),
                    &context.currency_code,
                )?;
            }
            let product_reference = product_reference.ok_or_else(|| {
                PortError::new(
                    rustok_api::PortErrorKind::Unavailable,
                    "pricing.product_reference_capability_unavailable",
                    "Catalog quote requires the selected native Product reference participant",
                    false,
                )
            })?;
            let identities = product_reference
                .read_variant_parents_in_tx(txn, tenant_id, &variant_ids)
                .await
                .map_err(|error| {
                    pricing_error_to_port_error(caller, OPERATION, CommerceError::Database(error))
                })?;
            validate_admitted_variant_references(tenant_id, &variant_ids, &identities)?;

            let priced = async {
                let row = txn
                    .query_one_raw(Statement::from_string(
                        DatabaseBackend::Postgres,
                        "SELECT transaction_timestamp() AS quote_at",
                    ))
                    .await?
                    .ok_or_else(|| {
                        resolution::invalid_data("Pricing transaction time is unavailable")
                    })?;
                let resolved_at = row.try_get("", "quote_at")?;
                Self::resolve_price_snapshot_in(txn, tenant_id, variant_ids, context, resolved_at)
                    .await
            }
            .await
            .map_err(|err| resolution_error_to_port_error(caller, OPERATION, err))?;
            Ok(priced.prices.into_iter().collect())
        })
        .await
    }

    async fn resolve_price_snapshot_in(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_ids: Vec<Uuid>,
        context: PriceResolutionContext,
        resolved_at: chrono::DateTime<chrono::Utc>,
    ) -> Result<PriceResolutionBatch, ResolutionError> {
        let selected_list = if let Some(id) = context.price_list_id {
            let list = price_list::Entity::find_by_id(id)
                .filter(price_list::Column::TenantId.eq(tenant_id))
                .one(txn)
                .await?
                .ok_or_else(|| CommerceError::Validation("price_list_id was not found".into()))?;
            super::scope::validate_active_price_list_at(&list, resolved_at)?;
            if !channel_scope_matches(
                list.channel_id,
                list.channel_slug.as_deref(),
                context.channel_id,
                context.channel_slug.as_deref(),
            ) {
                return Err(CommerceError::Validation(
                    "price_list_id is not available for the requested channel".into(),
                )
                .into());
            }
            Some(list)
        } else {
            None
        };
        let rule = selected_list
            .as_ref()
            .map(resolution::stored_rule)
            .transpose()?
            .flatten();
        let mut query = price::Entity::find()
            .filter(price::Column::VariantId.is_in(variant_ids.clone()))
            .filter(price::Column::CurrencyCode.eq(&context.currency_code));
        query = match context.price_list_id {
            Some(id) => query.filter(
                Condition::any()
                    .add(price::Column::PriceListId.is_null())
                    .add(price::Column::PriceListId.eq(id)),
            ),
            None => query.filter(price::Column::PriceListId.is_null()),
        };
        query = match context.region_id {
            Some(id) => query.filter(
                Condition::any()
                    .add(price::Column::RegionId.is_null())
                    .add(price::Column::RegionId.eq(id)),
            ),
            None => query.filter(price::Column::RegionId.is_null()),
        };
        query = match context.channel_id {
            Some(id) => query.filter(
                Condition::any()
                    .add(price::Column::ChannelId.is_null())
                    .add(price::Column::ChannelId.eq(id)),
            ),
            None => query.filter(price::Column::ChannelId.is_null()),
        };
        let quantity = context.quantity.unwrap_or(1);
        let active_window = Condition::all()
            .add(
                Condition::any()
                    .add(price::Column::MinQuantity.is_null())
                    .add(price::Column::MinQuantity.lte(quantity)),
            )
            .add(
                Condition::any()
                    .add(price::Column::MaxQuantity.is_null())
                    .add(price::Column::MaxQuantity.gte(quantity)),
            );
        let invalid_window = Condition::any()
            .add(price::Column::MinQuantity.lte(0))
            .add(price::Column::MaxQuantity.lte(0))
            .add(Expr::col(price::Column::MinQuantity).gt(Expr::col(price::Column::MaxQuantity)));
        query = query.filter(Condition::any().add(active_window).add(invalid_window));
        let rows = if variant_ids.is_empty() {
            Vec::new()
        } else {
            query
                .limit((MAX_PRICE_RESOLUTION_ROWS + 1) as u64)
                .all(txn)
                .await?
        };
        if rows.len() > MAX_PRICE_RESOLUTION_ROWS {
            return Err(ResolutionError::RowBudget);
        }
        let mut by_variant = HashMap::<Uuid, Vec<price::Model>>::new();
        for row in rows {
            by_variant.entry(row.variant_id).or_default().push(row);
        }
        let mut prices = Vec::with_capacity(variant_ids.len());
        for variant_id in variant_ids {
            let resolved = resolution::resolve(
                by_variant.remove(&variant_id).unwrap_or_default(),
                &context,
                selected_list.as_ref(),
                rule.as_ref(),
            )?;
            prices.push((variant_id, resolved));
        }
        let valid_before = selected_list
            .as_ref()
            .and_then(|list| list.ends_at)
            .map(|end| end.with_timezone(&chrono::Utc));
        Ok(PriceResolutionBatch {
            context,
            resolved_at,
            valid_before,
            prices,
        })
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id))]
    pub async fn list_active_price_lists(
        &self,
        tenant_id: Uuid,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> CommerceResult<Vec<ActivePriceListOption>> {
        self.list_active_price_lists_for_channel(
            tenant_id,
            None,
            None,
            requested_locale,
            tenant_default_locale,
        )
        .await
    }

    #[instrument(skip(self), fields(tenant_id = %tenant_id, channel_id = ?channel_id, channel_slug = ?channel_slug))]
    pub async fn list_active_price_lists_for_channel(
        &self,
        tenant_id: Uuid,
        channel_id: Option<Uuid>,
        channel_slug: Option<&str>,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> CommerceResult<Vec<ActivePriceListOption>> {
        if tenant_id.is_nil() {
            return Err(CommerceError::Validation(
                "tenant_id must not be a nil UUID".to_string(),
            ));
        }
        if let Some(channel_id) = channel_id
            && channel_id.is_nil()
        {
            return Err(CommerceError::Validation(
                "channel_id must not be a nil UUID".to_string(),
            ));
        }
        let now = chrono::Utc::now();
        let channel_slug = normalize_channel_slug(channel_slug);
        let price_lists = price_list::Entity::find()
            .filter(price_list::Column::TenantId.eq(tenant_id))
            .order_by_desc(price_list::Column::UpdatedAt)
            .all(&self.db)
            .await?;
        let translations = if price_lists.is_empty() {
            Vec::new()
        } else {
            let ids = price_lists
                .iter()
                .map(|price_list| price_list.id)
                .collect::<Vec<_>>();
            price_list_translation::Entity::find()
                .filter(price_list_translation::Column::PriceListId.is_in(ids))
                .all(&self.db)
                .await?
        };
        let mut translations_by_list: HashMap<Uuid, Vec<price_list_translation::Model>> =
            HashMap::new();
        for translation in translations {
            translations_by_list
                .entry(translation.price_list_id)
                .or_default()
                .push(translation);
        }

        price_lists
            .into_iter()
            .filter(|price_list| price_list.status.eq_ignore_ascii_case("active"))
            .filter(|price_list| {
                price_list
                    .starts_at
                    .as_ref()
                    .is_none_or(|starts_at| *starts_at <= now)
            })
            .filter(|price_list| {
                price_list
                    .ends_at
                    .as_ref()
                    .is_none_or(|ends_at| *ends_at > now)
            })
            .filter(|price_list| {
                channel_scope_matches(
                    price_list.channel_id,
                    price_list.channel_slug.as_deref(),
                    channel_id,
                    channel_slug.as_deref(),
                )
            })
            .map(|price_list| {
                // A malformed stored scope (for example an empty slug) can
                // look unscoped after normalization. Never advertise a list
                // that the canonical quote path would reject.
                super::scope::validate_active_price_list_at(&price_list, now)
                    .map_err(ResolutionError::into_commerce)?;
                resolution::stored_rule(&price_list).map_err(ResolutionError::into_commerce)?;
                let translations = translations_by_list
                    .remove(&price_list.id)
                    .unwrap_or_default();
                Ok(ActivePriceListOption {
                    id: price_list.id,
                    name: Self::resolve_price_list_name(
                        &translations,
                        requested_locale,
                        tenant_default_locale,
                    ),
                    list_type: price_list.r#type,
                    channel_id: price_list.channel_id,
                    channel_slug: price_list.channel_slug,
                    rule_kind: price_list.rule_kind,
                    adjustment_percent: price_list.adjustment_percent,
                })
            })
            .collect()
    }

    pub(crate) fn resolve_price_list_name(
        translations: &[price_list_translation::Model],
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> String {
        if translations.is_empty() {
            return String::new();
        }

        let mut lookup = HashMap::new();
        for translation in translations {
            if let Some(normalized) = normalize_locale_tag(&translation.locale) {
                lookup.insert(normalized, translation);
            }
        }

        if let Some(locale) = requested_locale.and_then(normalize_locale_tag)
            && let Some(found) = lookup.get(&locale)
        {
            return found.name.clone();
        }
        if let Some(locale) = tenant_default_locale.and_then(normalize_locale_tag)
            && let Some(found) = lookup.get(&locale)
        {
            return found.name.clone();
        }
        translations
            .first()
            .map(|translation| translation.name.clone())
            .unwrap_or_default()
    }

    #[allow(clippy::too_many_arguments)]
    async fn find_canonical_price_row(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        variant_id: Uuid,
        currency_code: &str,
        price_list_id: Option<Uuid>,
        channel_id: Option<Uuid>,
        channel_slug: Option<&str>,
    ) -> CommerceResult<price::Model> {
        if variant_id.is_nil() {
            return Err(CommerceError::Validation(
                "variant_id must not be a nil UUID".to_string(),
            ));
        }
        if let Some(price_list_id) = price_list_id
            && price_list_id.is_nil()
        {
            return Err(CommerceError::Validation(
                "price_list_id must not be a nil UUID".to_string(),
            ));
        }
        if let Some(channel_id) = channel_id
            && channel_id.is_nil()
        {
            return Err(CommerceError::Validation(
                "channel_id must not be a nil UUID".to_string(),
            ));
        }
        let currency_code = normalize_resolution_currency(currency_code)?;
        let scope = if price_list_id.is_none() {
            let channel = super::scope::resolve_channel_identity(
                self.channel_reference_read.as_deref(),
                rustok_channel_ports::ChannelReferenceConnection::Transaction(txn),
                tenant_id,
                channel_id,
                channel_slug,
            )
            .await?;
            base_price_channel_filter(channel.as_ref())
        } else {
            exact_price_channel_filter(channel_id, normalize_channel_slug(channel_slug))
        };
        let mut prices = price::Entity::find()
            .filter(price::Column::VariantId.eq(variant_id))
            .filter(price::Column::CurrencyCode.eq(&currency_code))
            .filter(price::Column::RegionId.is_null())
            .filter(optional_uuid_filter(
                price::Column::PriceListId,
                price_list_id,
            ))
            .filter(scope)
            .filter(price::Column::MinQuantity.is_null())
            .filter(price::Column::MaxQuantity.is_null())
            .limit(2)
            .all(txn)
            .await?;
        if prices.len() > 1 {
            return Err(ResolutionError::Ambiguous.into_commerce());
        }
        prices.pop().ok_or_else(|| {
            CommerceError::InvalidPrice(format!(
                "No canonical price found for currency {}{}{}",
                currency_code,
                price_list_id
                    .map(|id| format!(" and price_list_id {id}"))
                    .unwrap_or_default(),
                channel_slug
                    .map(|slug| format!(" and channel_slug {slug}"))
                    .unwrap_or_default(),
            ))
        })
    }
}

pub(super) fn percentage_discount_preview(
    price: &price::Model,
    currency_code: &str,
    discount_percent: Decimal,
) -> CommerceResult<PriceAdjustmentPreview> {
    validate_discount_percent(discount_percent)?;
    if price.amount < Decimal::ZERO
        || price
            .compare_at_amount
            .is_some_and(|reference| reference < price.amount)
    {
        return Err(
            resolution::invalid_data("Stored discount reference is invalid").into_commerce(),
        );
    }
    validate_price_precision(price.amount, price.compare_at_amount, currency_code).map_err(
        |_| {
            resolution::invalid_data("Stored discount reference is not exactly representable")
                .into_commerce()
        },
    )?;
    let base_amount = price.compare_at_amount.unwrap_or(price.amount);
    let adjusted = base_amount
        .checked_mul((Decimal::from(100) - discount_percent) / Decimal::from(100))
        .ok_or_else(|| {
            resolution::invalid_data("Discount calculation exceeds the money range").into_commerce()
        })?;
    let adjusted_amount = money::round_to_currency(adjusted, currency_code).map_err(|_| {
        resolution::invalid_data("Discount cannot be represented in its currency").into_commerce()
    })?;
    validate_price_precision(adjusted_amount, Some(base_amount), currency_code)?;
    Ok(PriceAdjustmentPreview {
        kind: PriceAdjustmentKind::PercentageDiscount,
        currency_code: currency_code.to_owned(),
        current_amount: price.amount,
        base_amount,
        adjustment_percent: discount_percent,
        adjusted_amount,
        compare_at_amount: Some(base_amount),
        price_list_id: price.price_list_id,
        channel_id: price.channel_id,
        channel_slug: price.channel_slug.clone(),
    })
}

async fn resolve_requested_price_list_id(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    price_list_id: Option<Uuid>,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> CommerceResult<Option<Uuid>> {
    let Some(price_list_id) = price_list_id else {
        return Ok(None);
    };

    let price_list = super::scope::resolve_active_price_list(db, tenant_id, price_list_id).await?;

    if !channel_scope_matches(
        price_list.channel_id,
        price_list.channel_slug.as_deref(),
        channel_id,
        channel_slug,
    ) {
        return Err(CommerceError::Validation(
            "price_list_id is not available for the requested channel".to_string(),
        ));
    }

    Ok(Some(price_list_id))
}

/// Selected structural proof in the existing ranked snapshot. Distinguish a
/// legitimate missing SKU from a malformed or foreign owner response.
fn validate_admitted_variant_references(
    tenant_id: Uuid,
    variant_ids: &[Uuid],
    identities: &[rustok_product_ports::ProductVariantParentReference],
) -> Result<(), PortError> {
    let requested = variant_ids.iter().copied().collect::<BTreeSet<_>>();
    let mut observed = BTreeSet::new();
    if identities.iter().any(|identity| {
        identity.tenant_id != tenant_id
            || identity.product_id.is_nil()
            || !requested.contains(&identity.variant_id)
            || !observed.insert(identity.variant_id)
    }) {
        return Err(PortError::invariant_violation(
            "pricing.catalog_quote_product_reference_invalid",
            "Selected Product returned an inconsistent catalog SKU reference",
        ));
    }
    if observed != requested {
        return Err(PortError::validation(
            "pricing.catalog_quote_variant_unavailable",
            "Embedded catalog price quote contains an unavailable SKU",
        ));
    }
    Ok(())
}

/// Base price identity is the tenant-resolved Channel, not its wire spelling.
pub(super) fn base_price_channel_filter(
    channel: Option<&rustok_channel_ports::ChannelIdentity>,
) -> Condition {
    match channel {
        Some(channel) => Condition::any()
            .add(price::Column::ChannelId.eq(channel.id))
            .add(
                Condition::all()
                    .add(price::Column::ChannelId.is_null())
                    .add(price::Column::ChannelSlug.eq(&channel.slug)),
            ),
        None => exact_price_channel_filter(None, None),
    }
}

/// List overrides retain the exact inherited scope required by storage.
pub(super) fn exact_price_channel_filter(
    channel_id: Option<Uuid>,
    channel_slug: Option<String>,
) -> Condition {
    Condition::all()
        .add(optional_uuid_filter(price::Column::ChannelId, channel_id))
        .add(optional_string_filter(
            price::Column::ChannelSlug,
            channel_slug,
        ))
}

pub(crate) fn optional_int_filter(column: price::Column, value: Option<i32>) -> sea_orm::Condition {
    match value {
        Some(value) => sea_orm::Condition::all().add(column.eq(value)),
        None => sea_orm::Condition::all().add(column.is_null()),
    }
}

pub(crate) fn optional_uuid_filter(
    column: price::Column,
    value: Option<Uuid>,
) -> sea_orm::Condition {
    match value {
        Some(value) => sea_orm::Condition::all().add(column.eq(value)),
        None => sea_orm::Condition::all().add(column.is_null()),
    }
}

pub(crate) fn optional_string_filter(
    column: price::Column,
    value: Option<String>,
) -> sea_orm::Condition {
    match value {
        Some(value) => sea_orm::Condition::all().add(column.eq(value)),
        None => sea_orm::Condition::all().add(column.is_null()),
    }
}

pub(crate) fn price_specificity_cmp(
    left: &price::Model,
    right: &price::Model,
) -> std::cmp::Ordering {
    (
        left.currency_code.as_str(),
        left.price_list_id.is_some(),
        left.min_quantity.unwrap_or(0),
        left.max_quantity.unwrap_or(i32::MAX),
    )
        .cmp(&(
            right.currency_code.as_str(),
            right.price_list_id.is_some(),
            right.min_quantity.unwrap_or(0),
            right.max_quantity.unwrap_or(i32::MAX),
        ))
}

#[cfg(test)]
mod selected_catalog_reference_tests {
    use super::*;
    use rustok_product_ports::ProductVariantParentReference;

    #[test]
    fn admitted_catalog_reference_requires_exact_scope_parent_and_complete_unique_skus() {
        let tenant = Uuid::from_u128(1);
        let product = Uuid::from_u128(2);
        let sku = Uuid::from_u128(3);
        let another = Uuid::from_u128(4);
        let reference = ProductVariantParentReference {
            tenant_id: tenant,
            product_id: product,
            variant_id: sku,
        };
        let other = ProductVariantParentReference {
            variant_id: another,
            ..reference.clone()
        };
        validate_admitted_variant_references(
            tenant,
            &[sku, another],
            &[other.clone(), reference.clone()],
        )
        .unwrap();
        let missing = validate_admitted_variant_references(
            tenant,
            &[sku, another],
            std::slice::from_ref(&reference),
        )
        .unwrap_err();
        assert_eq!(missing.kind, rustok_api::PortErrorKind::Validation);
        for malformed in [
            vec![reference.clone(), reference.clone()],
            vec![
                ProductVariantParentReference {
                    tenant_id: Uuid::from_u128(9),
                    ..reference.clone()
                },
                other.clone(),
            ],
            vec![
                ProductVariantParentReference {
                    product_id: Uuid::nil(),
                    ..reference.clone()
                },
                other.clone(),
            ],
            vec![
                ProductVariantParentReference {
                    variant_id: Uuid::from_u128(9),
                    ..reference.clone()
                },
                other.clone(),
            ],
        ] {
            let error = validate_admitted_variant_references(tenant, &[sku, another], &malformed)
                .unwrap_err();
            assert_eq!(error.kind, rustok_api::PortErrorKind::InvariantViolation);
        }
    }
}
