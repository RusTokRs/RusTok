use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_commerce_foundation::CommerceError;
use rustok_pricing_ports::{
    MAX_STOREFRONT_CARD_PRICE_PRODUCTS, STOREFRONT_CARD_PRICE_READ_CLAIM, StorefrontCardPrice,
    StorefrontCardPriceItem, StorefrontCardPriceReadPort, StorefrontCardPriceRequest,
};
use rustok_product_ports::{
    ProductVariantIdentityListRequest, StorefrontProductListPrice,
    validate_product_variant_identity_list_response,
};
use sea_orm::{
    AccessMode, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction, DbErr,
    EntityTrait, IsolationLevel, QueryFilter, QuerySelect, RuntimeErr, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::PricingService;
use super::base_price_refresh::DeletedBasePriceProof;
use super::projections::pricing_identity_port_error;
use super::types::{MAX_PUBLIC_PRICE_CATALOG_ROWS, validate_price_precision};
use crate::entities::price;
use crate::integrations::product_pricing_port::{
    project_storefront_base_prices, project_storefront_list_prices,
};
use crate::ports::{
    canonical_channel_scope, parse_port_tenant_id, pricing_error_to_port_error, read_with_deadline,
};

const OPERATION: &str = "read_storefront_card_prices";

/// Pricing-owned base card price for a verified ProductVariant in one channel
/// and currency. An absent row is distinct from a zero amount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontVariantBasePriceItem {
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub price: Option<StorefrontCardPrice>,
}

/// Pricing base-price snapshot for one verified Variant. The version is independent
/// of Product, Channel, currency selection and the presence of a display price.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionedStorefrontVariantBasePriceItem {
    pub item: StorefrontVariantBasePriceItem,
    pub base_price_revision: i64,
}

/// A bounded, owner-admitted base-price batch for one exact tenant, Channel
/// identity and currency. Callers cannot substitute a different scope or rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorefrontVariantBasePriceSnapshot {
    tenant_id: Uuid,
    channel_id: Uuid,
    channel_slug: String,
    currency_code: String,
    items: Vec<VersionedStorefrontVariantBasePriceItem>,
    deleted_revisions: BTreeMap<Uuid, i64>,
}

impl StorefrontVariantBasePriceSnapshot {
    pub fn tenant_id(&self) -> Uuid {
        self.tenant_id
    }

    pub fn channel_id(&self) -> Uuid {
        self.channel_id
    }

    pub fn channel_slug(&self) -> &str {
        &self.channel_slug
    }

    pub fn currency_code(&self) -> &str {
        &self.currency_code
    }

    pub fn items(&self) -> &[VersionedStorefrontVariantBasePriceItem] {
        &self.items
    }

    pub fn deleted_revisions(&self) -> &BTreeMap<Uuid, i64> {
        &self.deleted_revisions
    }

    pub(super) fn revisions(&self) -> impl Iterator<Item = (Uuid, i64)> + '_ {
        self.items
            .iter()
            .map(|row| (row.item.variant_id, row.base_price_revision))
            .chain(
                self.deleted_revisions
                    .iter()
                    .map(|(&id, &revision)| (id, revision)),
            )
    }
}

struct StorefrontVariantBasePriceBatch {
    tenant_id: Uuid,
    channel_id: Uuid,
    channel_slug: String,
    currency_code: String,
    items: Vec<StorefrontVariantBasePriceItem>,
    revisions: HashMap<Uuid, i64>,
}

#[derive(Default)]
struct StorefrontBasePriceRows {
    prices: Vec<price::Model>,
    revisions: HashMap<Uuid, i64>,
}

struct StorefrontBasePriceInput {
    tenant_id: Uuid,
    channel_id: Uuid,
    product_ids: Vec<Uuid>,
    product_by_variant: HashMap<Uuid, Uuid>,
    currency: Option<String>,
    channel: String,
    rows: StorefrontBasePriceRows,
}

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
        let input = self
            .load_storefront_base_price_input(context, request, started, false)
            .await?;
        let mut prices = project_storefront_list_prices(
            &input.rows.prices,
            &input.product_by_variant,
            input.currency.as_deref(),
            Some((input.channel_id, input.channel.as_str())),
        );
        let result = input
            .product_ids
            .into_iter()
            .map(|product_id| {
                Ok(StorefrontCardPriceItem {
                    product_id,
                    price: prices
                        .remove(&product_id)
                        .map(validate_card_price)
                        .transpose()?,
                })
            })
            .collect::<Result<Vec<_>, PortError>>()?;
        remaining_context(context, started)?;
        Ok(result)
    }

    /// Read a bounded Product batch as one base price per current Variant.
    /// Uses the trusted catalog read claim and the existing card channel policy.
    /// This is an embedded read seam, not a quote or a price-list projection.
    pub async fn read_storefront_variant_base_prices(
        &self,
        context: PortContext,
        product_ids: Vec<Uuid>,
        currency_code: String,
    ) -> Result<Vec<StorefrontVariantBasePriceItem>, PortError> {
        self.read_variant_base_prices(context, product_ids, currency_code, false)
            .await
            .map(|batch| batch.items)
    }

    /// Read the optional base price and its Pricing revision in one PostgreSQL
    /// snapshot. Requires the revision migration; keeps Product and Channel
    /// authority checks separate. No event publication or storefront cutover.
    pub async fn read_versioned_storefront_variant_base_prices(
        &self,
        context: PortContext,
        product_ids: Vec<Uuid>,
        currency_code: String,
    ) -> Result<Vec<VersionedStorefrontVariantBasePriceItem>, PortError> {
        self.read_storefront_variant_base_price_snapshot(context, product_ids, currency_code)
            .await
            .map(|snapshot| snapshot.items)
    }

    /// Like the versioned item read, retaining the canonical owner scope even
    /// when a SKU has no amount in that scope.
    pub async fn read_storefront_variant_base_price_snapshot(
        &self,
        context: PortContext,
        product_ids: Vec<Uuid>,
        currency_code: String,
    ) -> Result<StorefrontVariantBasePriceSnapshot, PortError> {
        let batch = self
            .read_variant_base_prices(context, product_ids, currency_code, true)
            .await?;
        Ok(StorefrontVariantBasePriceSnapshot {
            tenant_id: batch.tenant_id,
            channel_id: batch.channel_id,
            channel_slug: batch.channel_slug,
            currency_code: batch.currency_code,
            deleted_revisions: BTreeMap::new(),
            items: batch
                .items
                .into_iter()
                .map(|item| VersionedStorefrontVariantBasePriceItem {
                    // A SKU with no counter starts at 1, including no-price SKUs.
                    base_price_revision: batch
                        .revisions
                        .get(&item.variant_id)
                        .copied()
                        .unwrap_or(1),
                    item,
                })
                .collect(),
        })
    }

    /// Bind retained deletions to the same canonical price scope as live rows.
    /// Only Pricing can issue the evidence; it cannot be used for another tenant.
    pub async fn read_storefront_variant_base_price_refresh_snapshot(
        &self,
        context: PortContext,
        product_ids: Vec<Uuid>,
        currency_code: String,
        deletions: &DeletedBasePriceProof,
    ) -> Result<StorefrontVariantBasePriceSnapshot, PortError> {
        let (tenant_id, channel_slug) = authorize_storefront_scope(&context)?;
        if tenant_id != deletions.tenant_id {
            return Err(PortError::forbidden(
                "pricing.base_price_deletion_tenant_mismatch",
                "the Pricing scope and deleted Variant proof must belong to the same tenant",
            ));
        }
        let mut snapshot = if product_ids.is_empty() {
            let currency_code = normalize_storefront_currency(&currency_code)?;
            let started = Instant::now();
            let (channel_id, channel_slug) = read_with_deadline(
                &context,
                self.resolve_storefront_channel(&context, started, channel_slug),
            )
            .await?;
            StorefrontVariantBasePriceSnapshot {
                tenant_id,
                channel_id,
                channel_slug,
                currency_code,
                items: Vec::new(),
                deleted_revisions: BTreeMap::new(),
            }
        } else {
            self.read_storefront_variant_base_price_snapshot(context, product_ids, currency_code)
                .await?
        };
        if snapshot
            .items
            .iter()
            .any(|row| deletions.revisions.contains_key(&row.item.variant_id))
        {
            return Err(PortError::conflict(
                "pricing.base_price_deletion_identity_changed",
                "the Product owner returned a live Variant after its deletion was verified",
            ));
        }
        snapshot.deleted_revisions.clone_from(&deletions.revisions);
        Ok(snapshot)
    }

    async fn resolve_storefront_channel(
        &self,
        context: &PortContext,
        started: Instant,
        channel_slug: &str,
    ) -> Result<(Uuid, String), PortError> {
        let (channel_id, channel) = canonical_channel_scope(
            self,
            &remaining_context(context, started)?,
            None,
            Some(channel_slug.to_owned()),
        )
        .await?;
        channel_id
            .filter(|id| !id.is_nil())
            .zip(channel)
            .ok_or_else(|| {
                PortError::invariant_violation(
                    "pricing.storefront_card_channel_missing",
                    "the selected Channel owner omitted the storefront channel",
                )
            })
    }

    async fn read_variant_base_prices(
        &self,
        context: PortContext,
        product_ids: Vec<Uuid>,
        currency_code: String,
        versioned: bool,
    ) -> Result<StorefrontVariantBasePriceBatch, PortError> {
        let started = Instant::now();
        read_with_deadline(&context, async {
            let input = self
                .load_storefront_base_price_input(
                    &context,
                    StorefrontCardPriceRequest {
                        product_ids,
                        currency_code: Some(currency_code),
                    },
                    started,
                    versioned,
                )
                .await?;
            let mut prices = project_storefront_base_prices(
                &input.rows.prices,
                input.currency.as_deref(),
                Some((input.channel_id, input.channel.as_str())),
                |variant_id| {
                    input
                        .product_by_variant
                        .contains_key(&variant_id)
                        .then_some(variant_id)
                },
            );
            let mut result = input
                .product_by_variant
                .into_iter()
                .map(|(variant_id, product_id)| {
                    Ok(StorefrontVariantBasePriceItem {
                        product_id,
                        variant_id,
                        price: prices
                            .remove(&variant_id)
                            .map(validate_card_price)
                            .transpose()?,
                    })
                })
                .collect::<Result<Vec<_>, PortError>>()?;
            result.sort_unstable_by_key(|item| (item.product_id, item.variant_id));
            remaining_context(&context, started)?;
            Ok(StorefrontVariantBasePriceBatch {
                tenant_id: input.tenant_id,
                channel_id: input.channel_id,
                channel_slug: input.channel,
                currency_code: input.currency.ok_or_else(|| {
                    PortError::invariant_violation(
                        "pricing.storefront_card_currency_missing",
                        "the Variant batch requires an explicit currency",
                    )
                })?,
                items: result,
                revisions: input.rows.revisions,
            })
        })
        .await
    }

    async fn load_storefront_base_price_input(
        &self,
        context: &PortContext,
        request: StorefrontCardPriceRequest,
        started: Instant,
        versioned: bool,
    ) -> Result<StorefrontBasePriceInput, PortError> {
        let (tenant_id, channel) = authorize_storefront_scope(context)?;
        let currency = request
            .currency_code
            .as_deref()
            .map(normalize_storefront_currency)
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
        let (channel_id, channel) = self
            .resolve_storefront_channel(context, started, channel)
            .await?;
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
        let rows = self
            .load_card_price_rows(context, started, &product_by_variant, versioned)
            .await?;
        if rows.prices.len() > MAX_PUBLIC_PRICE_CATALOG_ROWS {
            return Err(price_row_limit());
        }
        Ok(StorefrontBasePriceInput {
            tenant_id,
            channel_id,
            product_ids: query.product_ids,
            product_by_variant,
            currency,
            channel,
            rows,
        })
    }

    async fn load_card_price_rows(
        &self,
        context: &PortContext,
        started: Instant,
        product_by_variant: &HashMap<Uuid, Uuid>,
        versioned: bool,
    ) -> Result<StorefrontBasePriceRows, PortError> {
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
            if versioned {
                return Err(PortError::new(
                    PortErrorKind::Unavailable,
                    "pricing.base_price_revision_backend_unsupported",
                    "versioned storefront base prices require PostgreSQL",
                    false,
                ));
            }
            return Ok(StorefrontBasePriceRows {
                prices: query.all(&self.db).await.map_err(map_error)?,
                ..Default::default()
            });
        }
        let tx = self
            .db
            .begin_with_config(
                versioned.then_some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
            .map_err(map_error)?;
        let result = async {
            set_card_sql_budget(&tx, context, started, map_error).await?;
            let prices = query.all(&tx).await.map_err(map_error)?;
            let mut revisions = HashMap::new();
            if versioned {
                if prices.len() > MAX_PUBLIC_PRICE_CATALOG_ROWS {
                    return Err(price_row_limit());
                }
                set_card_sql_budget(&tx, context, started, map_error).await?;
                let variant_ids: Vec<_> = product_by_variant.keys().copied().collect();
                let rows = tx.query_all_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT variant_id, revision FROM pricing_base_price_revisions WHERE variant_id = ANY($1::uuid[])",
                    [variant_ids.into()],
                )).await.map_err(map_error)?;
                for row in rows {
                    let variant_id = row.try_get("", "variant_id").map_err(map_error)?;
                    let revision = row.try_get("", "revision").map_err(map_error)?;
                    if revision <= 0 {
                        return Err(PortError::invariant_violation(
                            "pricing.base_price_revision_invalid",
                            "stored base-price revision must be positive",
                        ));
                    }
                    revisions.insert(variant_id, revision);
                }
            }
            Ok(StorefrontBasePriceRows { prices, revisions })
        }.await;
        match result {
            Ok(rows) => {
                tx.commit().await.map_err(map_error)?;
                Ok(rows)
            }
            Err(error) => {
                tx.rollback().await.map_err(map_error)?;
                Err(error)
            }
        }
    }
}

fn authorize_storefront_scope(context: &PortContext) -> Result<(Uuid, &str), PortError> {
    context.require_policy(PortCallPolicy::read())?;
    let tenant_id = parse_port_tenant_id(context, OPERATION)?;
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
    Ok((tenant_id, channel))
}

fn normalize_storefront_currency(code: &str) -> Result<String, PortError> {
    let code = code.trim().to_ascii_uppercase();
    if code.len() != 3 || !code.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(PortError::validation(
            "pricing.storefront_card_currency_invalid",
            "storefront card prices require a three-letter currency code",
        ));
    }
    Ok(code)
}

async fn set_card_sql_budget(
    tx: &DatabaseTransaction,
    context: &PortContext,
    started: Instant,
    map_error: impl Fn(DbErr) -> PortError,
) -> Result<(), PortError> {
    let remaining = remaining_context(context, started)?
        .deadline_ms
        .unwrap_or_default();
    let sql_budget = remaining.saturating_sub((remaining / 4).clamp(1, 25));
    if sql_budget == 0 {
        return Err(PortError::timeout(
            "pricing.storefront_card_sql_deadline",
            "Pricing card SQL deadline elapsed",
        ));
    }
    tx.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT set_config('statement_timeout', LEAST(COALESCE(NULLIF(setting::bigint, 0), $1::bigint), $1::bigint)::text, true) FROM pg_settings WHERE name = 'statement_timeout'",
        [(sql_budget as i64).into()],
    ))
    .await
    .map_err(map_error)?;
    Ok(())
}

fn price_row_limit() -> PortError {
    PortError::new(
        PortErrorKind::Conflict,
        "pricing.storefront_card_price_row_limit",
        "storefront card prices exceed the bounded row budget",
        false,
    )
}

fn validate_card_price(
    price: StorefrontProductListPrice,
) -> Result<StorefrontCardPrice, PortError> {
    validate_price_precision(price.amount, price.compare_at_amount, &price.currency_code).map_err(
        |_| {
            PortError::invariant_violation(
                "pricing.storefront_card_amount_invalid",
                "a stored storefront price cannot be represented",
            )
        },
    )?;
    Ok(StorefrontCardPrice {
        currency_code: price.currency_code,
        amount: price.amount,
        compare_at_amount: price.compare_at_amount,
        on_sale: price.on_sale,
    })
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
