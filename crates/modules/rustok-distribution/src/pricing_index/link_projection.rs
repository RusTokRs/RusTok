use std::{collections::BTreeMap, time::Duration};

use rustok_index::{
    DomainError, EntityKey, EntityName, FieldName, IndexLink, IndexLinkValue, IndexMutation,
    IndexRecord, IndexSchema, IndexValue, LinkCardinality, LinkName, MutationApplyOutcome,
    MutationDelivery, PostgresMutationStore, SchemaRegistry, derive_index_schema_source_event_id,
    lock_index_storage_identity, verify_index_storage_identity_in_snapshot,
};
use rustok_pricing::{
    StorefrontVariantBasePriceSnapshot, index_projection::provision_base_price_baselines,
};
use rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait,
};
use uuid::Uuid;

use super::{
    BasePriceIndexApplyError, BasePriceIndexLinkFenceError, BasePriceIndexLinkPlan,
    apply_price_deliveries_in_transaction, base_price_index_entity_id, base_price_index_schema,
    lock_base_price_index_link_plan, lock_delivered_base_price_index_link_plan,
    plan_base_price_index_links, snapshot_price_deliveries,
};

use super::link_plan::lock_retired_base_prices;

const SOURCE: &str = "pricing-variant-base-price-link-postgres";
const EVENT_DOMAIN: &str = "rustok-pricing.variant-base-price-link-v1";

/// A non-serving membership projection. Identity is one Variant and one exact
/// price scope, never a Product record. An admitted empty edge represents
/// confirmed absence; an absent projection is not an unpriced Variant.
pub fn base_price_link_index_schema() -> Result<IndexSchema, DomainError> {
    let mut schema = base_price_index_schema()?;
    let target_schema = schema.reference.clone();
    schema.reference.entity = EntityName::new("variant-base-price-link")?;
    schema.fields.retain(|field| {
        matches!(
            field.name.as_str(),
            "variant_id" | "channel_id" | "channel_slug" | "currency_code"
        )
    });
    let variant_id = FieldName::new("variant_id")?;
    schema.links = vec![IndexLink {
        name: LinkName::new("price")?,
        source_fields: vec![variant_id.clone()],
        target_schema,
        target_fields: vec![variant_id],
        cardinality: LinkCardinality::One,
    }];
    Ok(schema)
}

/// Publish one bounded scope to the explicit non-serving Index destination.
/// Price rows or tombstones must already be current. Owners, deliveries and
/// the new links are fenced in one transaction. Does not change Product's
/// schema, acknowledge Pricing work or register a host query or worker.
pub async fn publish_base_price_index_links(
    db: &DatabaseConnection,
    expected_storage: Uuid,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<Vec<MutationApplyOutcome>, BasePriceIndexLinkFenceError> {
    let price = base_price_index_schema().map_err(BasePriceIndexApplyError::from)?;
    let scope = base_price_link_index_schema().map_err(BasePriceIndexApplyError::from)?;
    let mut registry = SchemaRegistry::new();
    registry
        .register_batch([price, scope.clone()])
        .map_err(BasePriceIndexApplyError::from)?;

    let tx = db.begin().await?;
    let result = async {
        let plan =
            lock_delivered_base_price_index_link_plan(&tx, expected_storage, snapshot).await?;
        let deliveries = link_deliveries(&scope, &plan)?;
        let outcomes = apply_price_deliveries_in_transaction(
            db,
            &tx,
            plan.tenant_id(),
            &scope,
            &registry,
            &deliveries,
        )
        .await?;
        if !PostgresMutationStore::lock_current_deliveries_in_transaction(
            &tx,
            &registry,
            &deliveries,
        )
        .await?
        {
            return Err(BasePriceIndexLinkFenceError::LinksNotCurrent);
        }
        Ok(outcomes)
    }
    .await;
    match result {
        Ok(outcomes) => {
            tx.commit().await?;
            Ok(outcomes)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}

/// Publish a bounded live or retired Variant scope to a separate Index database.
/// The current Product, Pricing and Channel rows are share-locked on the owner
/// connection until the single Index transaction finishes. Price rows/tombstones
/// and links either commit together at the destination or roll back together.
/// A never-priced live SKU may first need a durable Pricing baseline. That
/// preparation does not acknowledge delivery and survives destination failure.
/// The subsequent owner fence is read-only. This is not a distributed transaction:
/// delivery may need to be retried after an ambiguous commit, and owners can
/// change immediately afterward. It is not query admission or a Pricing queue ACK.
/// Retired SKUs remove both the price and its membership, not an empty live edge.
pub async fn publish_base_price_index_scope_to_separate_store(
    owner: &DatabaseConnection,
    index: &DatabaseConnection,
    expected_storage: Uuid,
    snapshot: &StorefrontVariantBasePriceSnapshot,
    budget: Duration,
) -> Result<Vec<MutationApplyOutcome>, BasePriceIndexLinkFenceError> {
    if owner.get_database_backend() != DbBackend::Postgres
        || index.get_database_backend() != DbBackend::Postgres
    {
        return Err(BasePriceIndexLinkFenceError::UnsupportedBackend);
    }
    if budget < Duration::from_millis(1) || budget > Duration::from_secs(30) {
        return Err(BasePriceIndexLinkFenceError::InvalidPublicationBudget);
    }
    let SeparatePriceScope {
        plan,
        price,
        scope,
        registry,
        prices,
        links,
    } = separate_price_scope(snapshot)?;

    tokio::time::timeout(budget, async {
        if snapshot
            .items()
            .iter()
            .any(|row| row.base_price_revision == 1 && row.item.price.is_none())
        {
            let tx = owner.begin().await?;
            cap_publication_statement_timeout(&tx, budget).await?;
            if provision_base_price_baselines(&tx, snapshot, POSTGRES_LIVE_VARIANT_IDENTITIES)
                .await?
                != 0
            {
                lock_base_price_index_link_plan(&tx, &plan).await?;
                lock_retired_base_prices(&tx, snapshot).await?;
                tx.commit().await?;
            } else {
                tx.rollback().await?;
            }
        }

        // Start a fresh snapshot after committing any baseline. A concurrent
        // first price advances the revision, so the old absence cannot pass.
        let owner_tx = owner.begin().await?;
        let result = async {
            owner_tx
                .execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await?;
            cap_publication_statement_timeout(&owner_tx, budget).await?;
            if !plan.variants().is_empty() {
                lock_base_price_index_link_plan(&owner_tx, &plan).await?;
            }
            lock_retired_base_prices(&owner_tx, snapshot).await?;
            let index_tx = index.begin().await?;
            let publication = async {
                cap_publication_statement_timeout(&index_tx, budget).await?;
                lock_index_storage_identity(&index_tx, expected_storage).await?;
                apply_price_deliveries_in_transaction(
                    index,
                    &index_tx,
                    plan.tenant_id(),
                    &price,
                    &registry,
                    &prices,
                )
                .await?;
                if !PostgresMutationStore::lock_current_deliveries_in_transaction(
                    &index_tx, &registry, &prices,
                )
                .await?
                {
                    return Err(BasePriceIndexLinkFenceError::NotDelivered);
                }
                let outcomes = apply_price_deliveries_in_transaction(
                    index,
                    &index_tx,
                    plan.tenant_id(),
                    &scope,
                    &registry,
                    &links,
                )
                .await?;
                if !PostgresMutationStore::lock_current_deliveries_in_transaction(
                    &index_tx, &registry, &links,
                )
                .await?
                {
                    return Err(BasePriceIndexLinkFenceError::LinksNotCurrent);
                }
                // The owner may have timed out while Index was busy. Refuse
                // before the destination commit if the lock session is gone.
                owner_tx.execute_unprepared("SELECT 1").await?;
                Ok(outcomes)
            }
            .await;
            match publication {
                Ok(outcomes) => {
                    index_tx.commit().await?;
                    Ok(outcomes)
                }
                Err(error) => {
                    index_tx.rollback().await?;
                    Err(error)
                }
            }
        }
        .await;
        owner_tx.rollback().await?;
        result
    })
    .await
    .map_err(|_| BasePriceIndexLinkFenceError::PublicationDeadline)?
}

/// Verify the complete owner-issued Price/link witness in the Index snapshot
/// used for page and count. Missing receipt, mismatched graph, missing amount
/// provenance, or the wrong destination rejects the batch. This is not proof
/// that the owner's snapshot is still current; the caller owns that fence,
/// the read deadline and the admitted Product/Variant selection.
pub async fn verify_base_price_scope_in_index_snapshot(
    tx: &DatabaseTransaction,
    expected_storage: Uuid,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<(), BasePriceIndexLinkFenceError> {
    let SeparatePriceScope {
        registry,
        mut prices,
        links,
        ..
    } = separate_price_scope(snapshot)?;
    verify_index_storage_identity_in_snapshot(tx, expected_storage).await?;
    prices.extend(links);
    if !PostgresMutationStore::verify_current_deliveries_in_snapshot(tx, &registry, &prices).await?
    {
        return Err(BasePriceIndexLinkFenceError::NotDelivered);
    }
    Ok(())
}

struct SeparatePriceScope {
    plan: BasePriceIndexLinkPlan,
    price: IndexSchema,
    scope: IndexSchema,
    registry: SchemaRegistry,
    prices: Vec<MutationDelivery>,
    links: Vec<MutationDelivery>,
}

fn separate_price_scope(
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<SeparatePriceScope, BasePriceIndexLinkFenceError> {
    if snapshot.items().is_empty() && snapshot.deleted_revisions().is_empty() {
        return Err(BasePriceIndexLinkFenceError::Empty);
    }

    let plan = plan_base_price_index_links(snapshot)?;
    let price = base_price_index_schema().map_err(BasePriceIndexApplyError::from)?;
    let scope = base_price_link_index_schema().map_err(BasePriceIndexApplyError::from)?;
    let mut registry = SchemaRegistry::new();
    registry
        .register_batch([price.clone(), scope.clone()])
        .map_err(BasePriceIndexApplyError::from)?;
    let mut prices = snapshot_price_deliveries(snapshot, &price.reference, None, true)?;
    prices.sort_unstable_by_key(|delivery| delivery.mutation().key().entity_id);
    let mut links = link_deliveries(&scope, &plan)?;
    for (&variant, &revision) in snapshot.deleted_revisions() {
        let key = super::snapshot_price_key(snapshot, &scope.reference, variant);
        let source_version = super::price_source_version(revision)?;
        links.push(link_delivery(IndexMutation::Delete {
            event_id: link_event_id(&key, source_version)?,
            key,
            source_version,
        })?);
    }
    links.sort_unstable_by_key(|delivery| delivery.mutation().key().entity_id);

    Ok(SeparatePriceScope {
        plan,
        price,
        scope,
        registry,
        prices,
        links,
    })
}

async fn cap_publication_statement_timeout(
    transaction: &DatabaseTransaction,
    budget: Duration,
) -> Result<(), sea_orm::DbErr> {
    transaction
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config(
                'statement_timeout',
                LEAST(COALESCE(NULLIF(setting::bigint, 0), $1::bigint), $1::bigint)::text,
                true
             ) FROM pg_settings WHERE name = 'statement_timeout'",
            [(budget.as_millis() as i64).into()],
        ))
        .await?;
    Ok(())
}

fn link_deliveries(
    schema: &IndexSchema,
    plan: &BasePriceIndexLinkPlan,
) -> Result<Vec<MutationDelivery>, BasePriceIndexApplyError> {
    let price = LinkName::new("price")?;
    let mut deliveries = Vec::with_capacity(plan.variants().len());
    for row in plan.variants() {
        let key = EntityKey {
            tenant_id: plan.tenant_id(),
            schema: schema.reference.clone(),
            entity_id: base_price_index_entity_id(
                row.variant_id,
                plan.channel_id(),
                plan.channel_slug(),
                plan.currency_code(),
            ),
            locale: None,
        };
        deliveries.push(link_delivery(IndexMutation::Upsert {
            event_id: link_event_id(&key, row.price_revision)?,
            record: IndexRecord {
                key,
                source_version: row.price_revision,
                fields: BTreeMap::from([
                    (
                        FieldName::new("variant_id")?,
                        IndexValue::Uuid(row.variant_id),
                    ),
                    (
                        FieldName::new("channel_id")?,
                        IndexValue::Uuid(plan.channel_id()),
                    ),
                    (
                        FieldName::new("channel_slug")?,
                        IndexValue::String(plan.channel_slug().to_owned()),
                    ),
                    (
                        FieldName::new("currency_code")?,
                        IndexValue::String(plan.currency_code().to_owned()),
                    ),
                ]),
                links: vec![IndexLinkValue {
                    name: price.clone(),
                    targets: row.target.iter().cloned().collect(),
                }],
            },
        })?);
    }
    deliveries.sort_unstable_by_key(|delivery| delivery.mutation().key().entity_id);
    Ok(deliveries)
}

fn link_event_id(key: &EntityKey, source_version: u64) -> Result<Uuid, BasePriceIndexApplyError> {
    Ok(derive_index_schema_source_event_id(
        EVENT_DOMAIN,
        key.tenant_id,
        &key.schema,
        key.entity_id,
        None,
        source_version,
    )?)
}

fn link_delivery(mutation: IndexMutation) -> Result<MutationDelivery, BasePriceIndexApplyError> {
    Ok(MutationDelivery::from_event(SOURCE, mutation)?)
}
