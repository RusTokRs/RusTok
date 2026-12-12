use std::collections::BTreeMap;

use rustok_index::{
    DomainError, EntityKey, EntityName, FieldName, IndexLink, IndexLinkValue, IndexMutation,
    IndexRecord, IndexSchema, IndexValue, LinkCardinality, LinkName, MutationApplyOutcome,
    MutationDelivery, PostgresMutationStore, SchemaRegistry, derive_index_schema_source_event_id,
};
use rustok_pricing::StorefrontVariantBasePriceSnapshot;
use sea_orm::{DatabaseConnection, TransactionTrait};
use uuid::Uuid;

use super::{
    BasePriceIndexApplyError, BasePriceIndexLinkFenceError, BasePriceIndexLinkPlan,
    apply_price_deliveries_in_transaction, base_price_index_entity_id, base_price_index_schema,
    lock_delivered_base_price_index_link_plan,
};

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
        let event_id = derive_index_schema_source_event_id(
            EVENT_DOMAIN,
            key.tenant_id,
            &key.schema,
            key.entity_id,
            None,
            row.price_revision,
        )?;
        deliveries.push(MutationDelivery::from_event(
            SOURCE,
            IndexMutation::Upsert {
                event_id,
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
            },
        )?);
    }
    deliveries.sort_unstable_by_key(|delivery| delivery.mutation().key().entity_id);
    Ok(deliveries)
}
