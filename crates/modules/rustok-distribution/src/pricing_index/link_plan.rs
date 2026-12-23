use rustok_channel_ports::postgres_projection::POSTGRES_ACTIVE_CHANNEL_SELECTORS;
use rustok_index::{
    IndexStorageIdentityError, LinkedEntityKey, MutationDelivery, MutationStorageError,
    PostgresMutationStore, SchemaRegistry, lock_index_storage_identity,
};
use rustok_pricing::StorefrontVariantBasePriceSnapshot;
use rustok_pricing::index_projection::{
    BasePriceBaselineError, POSTGRES_BASE_PRICE_REVISIONS, POSTGRES_RETIRED_BASE_PRICE_REVISIONS,
    provision_base_price_baselines,
};
use rustok_product::index_projection::{
    POSTGRES_LIVE_VARIANT_IDENTITIES, POSTGRES_RETAINED_VARIANT_DELETIONS,
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, Statement,
    TransactionTrait,
};
use thiserror::Error;
use uuid::Uuid;

use super::{
    BasePriceIndexApplyError, apply_price_deliveries_in_transaction, base_price_index_schema,
    price_source_version, snapshot_price_deliveries, snapshot_price_key,
};

/// Observed membership for exactly one owner-verified tenant, Channel and currency.
/// This is a snapshot plan, not evidence that those links are current in Index.
#[derive(Debug, PartialEq, Eq)]
pub struct BasePriceIndexLinkPlan {
    tenant_id: Uuid,
    channel_id: Uuid,
    channel_slug: String,
    currency_code: String,
    variants: Vec<BasePriceIndexLinkObservation>,
}

impl BasePriceIndexLinkPlan {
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
    pub fn variants(&self) -> &[BasePriceIndexLinkObservation] {
        &self.variants
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct BasePriceIndexLinkObservation {
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub price_revision: u64,
    /// None means Pricing observed no price for this live SKU in this scope.
    /// A zero amount still has a target. A SKU missing from the plan is unknown.
    pub target: Option<LinkedEntityKey>,
}

/// Derive Variant-to-Price edges from the same owner snapshot as Price mutations.
/// Never derive empty edges from missing Index rows. Retained Product deletion
/// evidence is Price cleanup work, not membership for a live Variant.
/// A future graph publisher must fence these observations against current owner
/// state and Price delivery before applying them. This function writes nothing.
pub fn plan_base_price_index_links(
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<BasePriceIndexLinkPlan, BasePriceIndexApplyError> {
    let schema = base_price_index_schema()?.reference;
    let variants = snapshot
        .items()
        .iter()
        .map(|row| {
            let target = row.item.price.as_ref().map(|_| {
                let key = snapshot_price_key(snapshot, &schema, row.item.variant_id);
                LinkedEntityKey {
                    schema: key.schema,
                    entity_id: key.entity_id,
                    locale: key.locale,
                }
            });
            Ok(BasePriceIndexLinkObservation {
                product_id: row.item.product_id,
                variant_id: row.item.variant_id,
                price_revision: price_source_version(row.base_price_revision)?,
                target,
            })
        })
        .collect::<Result<Vec<_>, BasePriceIndexApplyError>>()?;
    Ok(BasePriceIndexLinkPlan {
        tenant_id: snapshot.tenant_id(),
        channel_id: snapshot.channel_id(),
        channel_slug: snapshot.channel_slug().to_owned(),
        currency_code: snapshot.currency_code().to_owned(),
        variants,
    })
}

#[derive(Debug, Error)]
pub enum BasePriceIndexLinkFenceError {
    #[error("base-price link fencing requires native owners in PostgreSQL")]
    UnsupportedBackend,
    #[error("separate-store base-price publication requires a budget of 1 ms to 30 seconds")]
    InvalidPublicationBudget,
    #[error("separate-store base-price publication deadline elapsed; retry the original scope")]
    PublicationDeadline,
    #[error("base-price link fencing requires at least one observed SKU")]
    Empty,
    #[error("a Channel, Product/Variant identity or tracked Pricing revision is no longer current")]
    NotCurrent,
    #[error("Index does not hold all exact Price deliveries as current rows")]
    NotDelivered,
    #[error("Index does not hold all exact Price link publications as current rows")]
    LinksNotCurrent,
    #[error(transparent)]
    Destination(#[from] IndexStorageIdentityError),
    #[error(transparent)]
    Preparation(#[from] BasePriceIndexApplyError),
    #[error(transparent)]
    Delivery(#[from] MutationStorageError),
    #[error(transparent)]
    Baseline(#[from] BasePriceBaselineError),
    #[error("base-price link owner fence failed")]
    Database(#[from] DbErr),
}

/// Verify and share-lock the owner rows for this complete plan in the caller's
/// transaction. Only valid for the selected native owners in one PostgreSQL
/// schema. Revisions without a counter row (including baseline absence) cannot
/// be locked and are refused, not treated as current. Contested row locks fail
/// immediately. Keep the transaction short, with a caller-owned statement
/// deadline; roll it back on any error. No Index delivery or write is implied.
pub async fn lock_base_price_index_link_plan(
    transaction: &DatabaseTransaction,
    plan: &BasePriceIndexLinkPlan,
) -> Result<(), BasePriceIndexLinkFenceError> {
    if transaction.get_database_backend() != DbBackend::Postgres {
        return Err(BasePriceIndexLinkFenceError::UnsupportedBackend);
    }
    if plan.variants.is_empty() {
        return Err(BasePriceIndexLinkFenceError::Empty);
    }
    let expected = serde_json::Value::Array(
        plan.variants
            .iter()
            .map(|row| {
                serde_json::json!({
                    "product_id": row.product_id,
                    "variant_id": row.variant_id,
                    "price_revision": row.price_revision,
                })
            })
            .collect(),
    );
    let matched = transaction
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                r#"
SELECT sku.variant_id
FROM jsonb_to_recordset($4::jsonb)
    AS request(product_id uuid, variant_id uuid, price_revision bigint)
JOIN ({POSTGRES_LIVE_VARIANT_IDENTITIES}) AS sku
    ON sku.tenant_id = $1 AND sku.variant_id = request.variant_id
        AND sku.product_id = request.product_id
JOIN ({POSTGRES_BASE_PRICE_REVISIONS}) AS price
    ON price.variant_id = request.variant_id AND price.revision = request.price_revision
JOIN ({POSTGRES_ACTIVE_CHANNEL_SELECTORS}) AS channel
    ON channel.tenant_id = $1 AND channel.channel_id = $2 AND channel.slug = $3
ORDER BY sku.variant_id
FOR SHARE OF channel, sku, price NOWAIT
"#
            ),
            [
                plan.tenant_id.into(),
                plan.channel_id.into(),
                plan.channel_slug.clone().into(),
                expected.into(),
            ],
        ))
        .await?;
    if matched.len() != plan.variants.len() {
        return Err(BasePriceIndexLinkFenceError::NotCurrent);
    }
    Ok(())
}

/// A retained Product row and a tracked Pricing counter without base prices
/// must both be current. The native Product tombstone is held against reuse
/// of the Variant ID throughout the destination transaction.
pub(super) async fn lock_retired_base_prices(
    transaction: &DatabaseTransaction,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<(), BasePriceIndexLinkFenceError> {
    if snapshot.deleted_revisions().is_empty() {
        return Ok(());
    }
    let expected = snapshot.deleted_revisions().iter()
        .map(|(variant, revision)| serde_json::json!({ "variant_id": variant, "revision": revision }))
        .collect::<Vec<_>>();
    let rows = transaction
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                r#"
SELECT retired.variant_id
FROM jsonb_to_recordset($4::jsonb) AS request(variant_id uuid, revision bigint)
JOIN ({POSTGRES_RETAINED_VARIANT_DELETIONS}) AS retired
    ON retired.tenant_id = $1 AND retired.variant_id = request.variant_id
JOIN ({POSTGRES_RETIRED_BASE_PRICE_REVISIONS}) AS price
    ON price.variant_id = retired.variant_id AND price.revision = request.revision
JOIN ({POSTGRES_ACTIVE_CHANNEL_SELECTORS}) AS channel
    ON channel.tenant_id = $1 AND channel.channel_id = $2 AND channel.slug = $3
ORDER BY retired.variant_id
FOR SHARE OF channel, retired, price NOWAIT
"#
            ),
            [
                snapshot.tenant_id().into(),
                snapshot.channel_id().into(),
                snapshot.channel_slug().into(),
                serde_json::Value::Array(expected).into(),
            ],
        ))
        .await?;
    if rows.len() != snapshot.deleted_revisions().len() {
        return Err(BasePriceIndexLinkFenceError::NotCurrent);
    }
    Ok(())
}

/// Lock current owner evidence and exact stored Price deliveries before using
/// the plan in this same transaction. A missing price needs a current tombstone
/// and its receipt, not a missing entity. Maintains the selected Index storage
/// identity. Does not publish links, acknowledge refresh work, or authorize a
/// serving query. Roll the transaction back on any error.
pub async fn lock_delivered_base_price_index_link_plan(
    transaction: &DatabaseTransaction,
    expected_storage: Uuid,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<BasePriceIndexLinkPlan, BasePriceIndexLinkFenceError> {
    let plan = plan_base_price_index_links(snapshot)?;
    let schema = base_price_index_schema().map_err(BasePriceIndexApplyError::from)?;
    let deliveries = snapshot_price_deliveries(snapshot, &schema.reference, None, false)?;
    let mut registry = SchemaRegistry::new();
    registry
        .register_batch([schema])
        .map_err(BasePriceIndexApplyError::from)?;
    lock_index_storage_identity(transaction, expected_storage).await?;
    lock_base_price_index_link_plan(transaction, &plan).await?;
    lock_plan_deliveries(transaction, &registry, &deliveries).await?;
    Ok(plan)
}

/// Prepare one explicit, bounded Price scope for a later graph writer. Baseline
/// counters, schema, current Price rows and their receipts commit together.
/// The returned observations are not a lease; fence owner state and deliveries
/// again in the transaction that actually writes links. No host switch,
/// graph write or Pricing checkpoint acknowledgement is performed.
pub async fn prepare_base_price_index_link_plan(
    db: &DatabaseConnection,
    expected_storage: Uuid,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<BasePriceIndexLinkPlan, BasePriceIndexLinkFenceError> {
    let plan = plan_base_price_index_links(snapshot)?;
    if plan.variants().is_empty() {
        return Err(BasePriceIndexLinkFenceError::Empty);
    }
    let schema = base_price_index_schema().map_err(BasePriceIndexApplyError::from)?;
    let deliveries = snapshot_price_deliveries(snapshot, &schema.reference, None, false)?;
    let mut registry = SchemaRegistry::new();
    registry
        .register_batch([schema.clone()])
        .map_err(BasePriceIndexApplyError::from)?;

    let tx = db.begin().await?;
    let result = async {
        lock_index_storage_identity(&tx, expected_storage).await?;
        provision_base_price_baselines(&tx, snapshot, POSTGRES_LIVE_VARIANT_IDENTITIES).await?;
        lock_base_price_index_link_plan(&tx, &plan).await?;
        apply_price_deliveries_in_transaction(
            db,
            &tx,
            snapshot.tenant_id(),
            &schema,
            &registry,
            &deliveries,
        )
        .await?;
        lock_plan_deliveries(&tx, &registry, &deliveries).await
    }
    .await;
    match result {
        Ok(()) => {
            tx.commit().await?;
            Ok(plan)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}

async fn lock_plan_deliveries(
    transaction: &DatabaseTransaction,
    registry: &SchemaRegistry,
    deliveries: &[MutationDelivery],
) -> Result<(), BasePriceIndexLinkFenceError> {
    if !PostgresMutationStore::lock_current_deliveries_in_transaction(
        transaction,
        registry,
        deliveries,
    )
    .await?
    {
        return Err(BasePriceIndexLinkFenceError::NotDelivered);
    }
    Ok(())
}
