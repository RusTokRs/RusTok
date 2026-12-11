//! Explicit, non-serving application of one owner-admitted Pricing snapshot.
//! This does not register a worker, grant authority or acknowledge Pricing work.

use std::collections::BTreeMap;

use rustok_index::{
    DomainError, EntityKey, EntityName, FieldCardinality, FieldName, IndexField, IndexMutation,
    IndexRecord, IndexSchema, IndexSourceEventIdError, IndexValue, IndexValueType, LocaleMode,
    ModuleName, MutationApplyOutcome, MutationDelivery, MutationStorageError,
    PostgresMutationStore, PostgresSchemaRegistrationStore, SchemaRef, SchemaRegistry,
    SchemaVersion, derive_index_schema_source_event_id,
};
use rustok_pricing::StorefrontVariantBasePriceSnapshot;
use sea_orm::{DatabaseConnection, DbBackend, DbErr, TransactionTrait};
use thiserror::Error;
use uuid::Uuid;

const SOURCE: &str = "pricing-variant-base-price-postgres";
const EVENT_DOMAIN: &str = "rustok-pricing.variant-base-price-v1";
const ENTITY_NAMESPACE: Uuid = Uuid::from_u128(0x503ed6a4_3750_5f06_8607_62ed626ba9bc);

#[derive(Debug, Error)]
pub enum BasePriceIndexApplyError {
    #[error("base-price Index application requires PostgreSQL")]
    UnsupportedBackend,
    #[error("Pricing supplied an invalid base-price revision")]
    InvalidRevision,
    #[error(transparent)]
    InvalidSchema(#[from] DomainError),
    #[error(transparent)]
    Registry(#[from] rustok_index::SchemaRegistryError),
    #[error(transparent)]
    InvalidEventIdentity(#[from] IndexSourceEventIdError),
    #[error(transparent)]
    Mutation(#[from] MutationStorageError),
    #[error("base-price Index schema registration failed")]
    Registration(#[source] rustok_index::SchemaRegistrationError),
    #[error("base-price Index transaction failed")]
    Database(#[from] DbErr),
}

pub fn base_price_index_schema() -> Result<IndexSchema, DomainError> {
    let field = |name, value_type, nullable, sortable| -> Result<IndexField, DomainError> {
        Ok(IndexField {
            name: FieldName::new(name)?,
            value_type,
            nullable,
            cardinality: FieldCardinality::One,
            selectable: true,
            filterable: true,
            sortable,
        })
    };
    Ok(IndexSchema {
        reference: SchemaRef {
            module: ModuleName::new("rustok-pricing")?,
            entity: EntityName::new("variant-base-price")?,
            version: SchemaVersion::INITIAL,
        },
        locale_mode: LocaleMode::None,
        fields: vec![
            field("variant_id", IndexValueType::Uuid, false, false)?,
            field("channel_id", IndexValueType::Uuid, false, false)?,
            field("channel_slug", IndexValueType::String, false, false)?,
            field("currency_code", IndexValueType::String, false, false)?,
            field("amount", IndexValueType::Decimal, false, true)?,
            field("compare_at_amount", IndexValueType::Decimal, true, false)?,
            field("on_sale", IndexValueType::Boolean, false, false)?,
        ],
        links: vec![],
    })
}

/// Key the price separately from the ProductVariant and every other price
/// context. The slug is part of the scope because the current selector uses
/// it, and a Channel rename does not advance a Pricing revision.
pub fn base_price_index_entity_id(
    variant_id: Uuid,
    channel_id: Uuid,
    channel_slug: &str,
    currency_code: &str,
) -> Uuid {
    let mut input = Vec::with_capacity(40 + channel_slug.len() + currency_code.len());
    input.extend_from_slice(variant_id.as_bytes());
    input.extend_from_slice(channel_id.as_bytes());
    input.extend_from_slice(&(channel_slug.len() as u64).to_be_bytes());
    input.extend_from_slice(channel_slug.as_bytes());
    input.extend_from_slice(currency_code.as_bytes());
    Uuid::new_v5(&ENTITY_NAMESPACE, &input)
}

/// Apply a bounded Pricing snapshot in one Index transaction. A missing price
/// creates a tombstone only for an owner-verified SKU and the exact price scope.
/// Older or duplicate deliveries cannot overwrite a newer mutation. The caller
/// still owns scheduling, scope admission at query time and refresh completion
/// across all configured projections; this never alters Product records.
pub async fn apply_base_price_index_snapshot(
    db: &DatabaseConnection,
    snapshot: &StorefrontVariantBasePriceSnapshot,
) -> Result<Vec<MutationApplyOutcome>, BasePriceIndexApplyError> {
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(BasePriceIndexApplyError::UnsupportedBackend);
    }
    let schema = base_price_index_schema()?;
    let mut registry = SchemaRegistry::new();
    registry.register_batch([schema.clone()])?;

    let mut deliveries = Vec::with_capacity(snapshot.items().len());
    for row in snapshot.items() {
        let source_version = u64::try_from(row.base_price_revision)
            .map_err(|_| BasePriceIndexApplyError::InvalidRevision)?;
        let variant_id = row.item.variant_id;
        let entity_id = base_price_index_entity_id(
            variant_id,
            snapshot.channel_id(),
            snapshot.channel_slug(),
            snapshot.currency_code(),
        );
        let key = EntityKey {
            tenant_id: snapshot.tenant_id(),
            schema: schema.reference.clone(),
            entity_id,
            locale: None,
        };
        let event_id = derive_index_schema_source_event_id(
            EVENT_DOMAIN,
            key.tenant_id,
            &key.schema,
            key.entity_id,
            None,
            source_version,
        )?;
        let mutation = if let Some(price) = &row.item.price {
            IndexMutation::Upsert {
                event_id,
                record: IndexRecord {
                    key,
                    source_version,
                    fields: BTreeMap::from([
                        (FieldName::new("variant_id")?, IndexValue::Uuid(variant_id)),
                        (
                            FieldName::new("channel_id")?,
                            IndexValue::Uuid(snapshot.channel_id()),
                        ),
                        (
                            FieldName::new("channel_slug")?,
                            IndexValue::String(snapshot.channel_slug().to_owned()),
                        ),
                        (
                            FieldName::new("currency_code")?,
                            IndexValue::String(snapshot.currency_code().to_owned()),
                        ),
                        (FieldName::new("amount")?, IndexValue::Decimal(price.amount)),
                        (
                            FieldName::new("compare_at_amount")?,
                            price
                                .compare_at_amount
                                .map_or(IndexValue::Null, IndexValue::Decimal),
                        ),
                        (
                            FieldName::new("on_sale")?,
                            IndexValue::Boolean(price.on_sale),
                        ),
                    ]),
                    links: vec![],
                },
            }
        } else {
            IndexMutation::Delete {
                event_id,
                key,
                source_version,
            }
        };
        deliveries.push(MutationDelivery::from_event(SOURCE, mutation)?);
    }
    // Overlapping batches acquire Index entity locks in the same order.
    deliveries.sort_unstable_by_key(|delivery| delivery.mutation().key().entity_id);

    PostgresSchemaRegistrationStore::new(db.clone())
        .register(snapshot.tenant_id(), &schema)
        .await
        .map_err(BasePriceIndexApplyError::Registration)?;
    let store = PostgresMutationStore::new(db.clone());
    let tx = db.begin().await?;
    let mut outcomes = Vec::with_capacity(deliveries.len());
    for delivery in &deliveries {
        match store.apply_in_transaction(&tx, &registry, delivery).await {
            Ok(outcome) => outcomes.push(outcome),
            Err(error) => {
                tx.rollback().await?;
                return Err(error.into());
            }
        }
    }
    tx.commit().await?;
    Ok(outcomes)
}
