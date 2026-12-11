//! Explicit, non-serving Pricing snapshot application and bounded queue refresh.
//! This does not register a worker or grant authority.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use rustok_api::{PortContext, PortError};
use rustok_index::{
    DomainError, EntityKey, EntityName, FieldCardinality, FieldName, IndexField, IndexMutation,
    IndexRecord, IndexSchema, IndexSourceEventIdError, IndexValue, IndexValueType, LocaleMode,
    ModuleName, MutationApplyOutcome, MutationDelivery, MutationStorageError,
    PostgresMutationStore, PostgresSchemaRegistrationStore, SchemaRef, SchemaRegistry,
    SchemaVersion, derive_index_schema_source_event_id,
};
use rustok_pricing::{PricingService, StorefrontVariantBasePriceSnapshot};
use sea_orm::{DatabaseConnection, DbBackend, DbErr, TransactionTrait};
use thiserror::Error;
use uuid::Uuid;

const MAX_REFRESH_SCOPES: usize = 8;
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

#[derive(Debug, Error)]
pub enum BasePriceIndexRefreshError {
    #[error(
        "provide one to eight distinct verified price scopes and a positive deadline up to 30 seconds"
    )]
    InvalidScope,
    #[error("Pricing scopes disagree on tenant, Variant membership or revision")]
    InconsistentScopes,
    #[error("an Index scope already has a newer price revision; Pricing was not acknowledged")]
    NewerIndexRevision,
    #[error("base-price Index refresh deadline elapsed")]
    Deadline,
    #[error(transparent)]
    Pricing(#[from] PortError),
    #[error(transparent)]
    Apply(#[from] BasePriceIndexApplyError),
    #[error("Pricing refresh requires the installed, complete set of price scopes")]
    Configuration(#[source] DbErr),
    #[error("Pricing refresh checkpoint failed")]
    Checkpoint(#[from] DbErr),
}

#[derive(Debug, PartialEq, Eq)]
pub struct BasePriceIndexRefreshReport {
    pub candidates: usize,
    pub completed: usize,
}

/// Process one bounded Product page for the complete, fixed set of price scopes
/// installed for the tenant. Each scope carries its own existing delegated
/// context; the adapter creates no authority. All scopes must agree on SKU
/// ownership and revision. Apply every scope before completing the exact
/// Pricing checkpoint. This is an explicit non-serving pass, not a scheduler
/// or global queue consumer. Scope changes require an independent rebuild.
pub async fn refresh_pending_base_price_index_batch(
    db: &DatabaseConnection,
    pricing: &PricingService,
    product_ids: Vec<Uuid>,
    scopes: Vec<(PortContext, String)>,
) -> Result<BasePriceIndexRefreshReport, BasePriceIndexRefreshError> {
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(BasePriceIndexApplyError::UnsupportedBackend.into());
    }
    if scopes.is_empty() || scopes.len() > MAX_REFRESH_SCOPES {
        return Err(BasePriceIndexRefreshError::InvalidScope);
    }
    let budget = scopes.iter().try_fold(30_000, |budget, (context, _)| {
        let scope_budget = context
            .deadline_ms
            .filter(|ms| (1..=30_000).contains(ms))
            .ok_or(BasePriceIndexRefreshError::InvalidScope)?;
        Ok::<_, BasePriceIndexRefreshError>(budget.min(scope_budget))
    })?;
    tokio::time::timeout(Duration::from_millis(budget), async move {
        let mut snapshots = Vec::<StorefrontVariantBasePriceSnapshot>::with_capacity(scopes.len());
        let mut scope_keys = BTreeSet::new();
        for (context, currency) in scopes {
            let snapshot = pricing
                .read_storefront_variant_base_price_snapshot(context, product_ids.clone(), currency)
                .await?;
            if !scope_keys.insert((
                snapshot.channel_id(),
                snapshot.channel_slug().to_owned(),
                snapshot.currency_code().to_owned(),
            )) {
                return Err(BasePriceIndexRefreshError::InvalidScope);
            }
            if let Some(first) = snapshots.first()
                && (first.tenant_id() != snapshot.tenant_id()
                    || !first
                        .items()
                        .iter()
                        .map(revision_key)
                        .eq(snapshot.items().iter().map(revision_key)))
            {
                return Err(BasePriceIndexRefreshError::InconsistentScopes);
            }
            snapshots.push(snapshot);
        }

        let configuration_id = pricing
            .require_base_price_refresh_configuration(&snapshots)
            .await
            .map_err(BasePriceIndexRefreshError::Configuration)?;
        let first = &snapshots[0];
        let pending = pricing
            .pending_storefront_base_price_refreshes(first)
            .await?;
        if !pending.is_empty() {
            for snapshot in &snapshots {
                let outcomes = apply_base_price_index_rows(db, snapshot, Some(&pending)).await?;
                if outcomes
                    .iter()
                    .any(|outcome| matches!(outcome, MutationApplyOutcome::StaleIgnored { .. }))
                {
                    return Err(BasePriceIndexRefreshError::NewerIndexRevision);
                }
            }
        }
        let completed = pricing
            .complete_storefront_base_price_refreshes(&snapshots, configuration_id, &pending)
            .await?;
        Ok(BasePriceIndexRefreshReport {
            candidates: pending.len(),
            completed,
        })
    })
    .await
    .map_err(|_| BasePriceIndexRefreshError::Deadline)?
}

fn revision_key(
    row: &rustok_pricing::VersionedStorefrontVariantBasePriceItem,
) -> (Uuid, Uuid, i64) {
    (
        row.item.product_id,
        row.item.variant_id,
        row.base_price_revision,
    )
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
    apply_base_price_index_rows(db, snapshot, None).await
}

async fn apply_base_price_index_rows(
    db: &DatabaseConnection,
    snapshot: &StorefrontVariantBasePriceSnapshot,
    pending: Option<&BTreeSet<Uuid>>,
) -> Result<Vec<MutationApplyOutcome>, BasePriceIndexApplyError> {
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(BasePriceIndexApplyError::UnsupportedBackend);
    }
    let schema = base_price_index_schema()?;
    let mut registry = SchemaRegistry::new();
    registry.register_batch([schema.clone()])?;

    let mut deliveries = Vec::with_capacity(snapshot.items().len());
    for row in snapshot.items() {
        if pending.is_some_and(|ids| !ids.contains(&row.item.variant_id)) {
            continue;
        }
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
