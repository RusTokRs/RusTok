//! Explicit, non-serving Pricing snapshot application and bounded queue refresh.
//! Nothing is installed by default, and these adapters grant no authority.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use rustok_api::{PortContext, PortError};
use rustok_index::{
    DomainError, EntityKey, EntityName, FieldCardinality, FieldName, IndexField, IndexMutation,
    IndexRecord, IndexSchema, IndexSourceEventIdError, IndexValue, IndexValueType, LocaleMode,
    ModuleName, MutationApplyOutcome, MutationDelivery, MutationStorageError,
    PostgresMutationStore, ProjectionBatchError, SchemaRef, SchemaRegistry, SchemaVersion,
    derive_index_schema_source_event_id,
};
use rustok_index::{IndexStorageIdentityError, lock_index_storage_identity};
use rustok_pricing::{
    BasePriceSweepLease, DeletedBasePriceProof, PendingBasePriceRefresh, PricingService,
    StorefrontVariantBasePriceSnapshot,
};
use rustok_product::{ProductVariantReplayPort, ProductVariantReplayScan};
use sea_orm::{DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, TransactionTrait};
use thiserror::Error;
use uuid::Uuid;

mod background;
pub use background::{
    BASE_PRICE_SWEEP_WORKER, BasePriceSweepContexts, register_base_price_sweep_worker,
};

mod contextual;
pub use contextual::{
    ContextualPriceComparison, ContextualPriceComparisonError, ContextualPriceSelection,
    prepare_contextual_price_comparison,
};

mod link_plan;
pub use link_plan::{
    BasePriceIndexLinkFenceError, BasePriceIndexLinkObservation, BasePriceIndexLinkPlan,
    lock_base_price_index_link_plan, lock_delivered_base_price_index_link_plan,
    plan_base_price_index_links, prepare_base_price_index_link_plan,
};

mod link_projection;
pub use link_projection::{
    base_price_link_index_schema, publish_base_price_index_links,
    publish_base_price_index_scope_to_separate_store, verify_base_price_scope_in_index_snapshot,
};

mod query_admission;
pub use query_admission::{
    register_base_price_link_query_admission, register_base_price_query_admission,
};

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
    #[error(transparent)]
    Destination(#[from] IndexStorageIdentityError),
    #[error("base-price Index schema registration failed")]
    Registration(#[source] rustok_index::SchemaRegistrationError),
    #[error("base-price Index batch is outside the configured tenant or schema")]
    InvalidProjectionScope,
    #[error("base-price Index projection is no longer current")]
    ProjectionNotCurrent,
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
    #[error(
        "an Index scope does not contain the exact price revision; Pricing was not acknowledged"
    )]
    NewerIndexRevision,
    #[error("base-price Index refresh deadline elapsed")]
    Deadline,
    #[error(transparent)]
    Pricing(#[from] PortError),
    #[error(transparent)]
    Apply(#[from] BasePriceIndexApplyError),
    #[error("Pricing refresh requires the installed, complete set of price scopes")]
    Configuration(#[source] DbErr),
    #[error("the Pricing background sweep lease is no longer current")]
    StaleSweep,
    #[error("Pricing refresh checkpoint failed")]
    Checkpoint(#[from] DbErr),
}

#[derive(Debug, PartialEq, Eq)]
pub struct BasePriceIndexRefreshReport {
    pub candidates: usize,
    pub completed: usize,
}

/// One bounded non-serving pass. Both the scan and per-scope reads use
/// existing delegated contexts for the same tenant.
pub struct BasePriceIndexDiscoveryRequest {
    pub context: PortContext,
    pub scan: ProductVariantReplayScan,
    pub scopes: Vec<(PortContext, String)>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct BasePriceIndexDiscoveryReport {
    pub refresh: BasePriceIndexRefreshReport,
    pub deferred: usize,
    /// Retained deletion hints observed on the page, including completed work.
    pub retained_deletions: Vec<PendingBasePriceRefresh>,
    pub next_after_variant_id: Option<Uuid>,
}

/// Process exact live or retained-deleted SKU revisions on this Product page.
/// A newer revision, a sibling outside the page or an unproven deletion
/// is left pending. All configured scopes must commit before acknowledgement.
pub async fn refresh_discovered_base_price_index_page(
    db: &DatabaseConnection,
    pricing: &PricingService,
    product: &dyn ProductVariantReplayPort,
    request: BasePriceIndexDiscoveryRequest,
) -> Result<BasePriceIndexDiscoveryReport, BasePriceIndexRefreshError> {
    refresh_base_price_index_page(db, pricing, product, request, None).await
}

async fn refresh_base_price_index_page(
    db: &DatabaseConnection,
    pricing: &PricingService,
    product: &dyn ProductVariantReplayPort,
    request: BasePriceIndexDiscoveryRequest,
    lease: Option<&BasePriceSweepLease>,
) -> Result<BasePriceIndexDiscoveryReport, BasePriceIndexRefreshError> {
    let budget = refresh_budget(db, &request.scopes)?.min(context_budget(&request.context)?);
    let tenant = Uuid::parse_str(&request.context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or(BasePriceIndexRefreshError::InconsistentScopes)?;
    if request
        .scopes
        .iter()
        .any(|(context, _)| Uuid::parse_str(&context.tenant_id).ok() != Some(tenant))
    {
        return Err(BasePriceIndexRefreshError::InconsistentScopes);
    }
    tokio::time::timeout(Duration::from_millis(budget), async move {
        if let Some(lease) = lease
            && (lease.tenant_id != tenant
                || lease.after_variant_id != request.scan.after_variant_id
                || !pricing.base_price_sweep_is_current(lease).await?)
        {
            return Err(BasePriceIndexRefreshError::StaleSweep);
        }
        let page = pricing
            .discover_pending_base_price_refreshes(product, request.context.clone(), request.scan)
            .await?;
        let mut selected = BTreeMap::new();
        let mut products = BTreeSet::new();
        let mut retained_deletions = Vec::new();
        for row in page.items {
            if let Some(product_id) = row.product_id {
                products.insert(product_id);
                selected.insert(row.variant_id, (product_id, row.base_price_revision));
            } else {
                retained_deletions.push(row);
            }
        }
        let deletions = if retained_deletions.is_empty() {
            None
        } else {
            let expected = retained_deletions
                .iter()
                .map(|row| (row.variant_id, row.base_price_revision))
                .collect();
            Some(
                pricing
                    .prove_deleted_base_price_refreshes(product, request.context, &expected)
                    .await?,
            )
        };
        let refresh = if products.is_empty() && deletions.is_none() {
            BasePriceIndexRefreshReport {
                candidates: 0,
                completed: 0,
            }
        } else {
            refresh_base_price_index_rows(
                db,
                pricing,
                products.into_iter().collect(),
                request.scopes,
                Some(&selected),
                deletions.as_ref(),
                lease,
            )
            .await?
        };
        Ok(BasePriceIndexDiscoveryReport {
            deferred: selected.len() + retained_deletions.len() - refresh.completed,
            refresh,
            retained_deletions,
            next_after_variant_id: page.next_after_variant_id,
        })
    })
    .await
    .map_err(|_| BasePriceIndexRefreshError::Deadline)?
}

fn context_budget(context: &PortContext) -> Result<u64, BasePriceIndexRefreshError> {
    context
        .deadline_ms
        .filter(|ms| (1..=30_000).contains(ms))
        .ok_or(BasePriceIndexRefreshError::InvalidScope)
}

fn refresh_budget(
    db: &DatabaseConnection,
    scopes: &[(PortContext, String)],
) -> Result<u64, BasePriceIndexRefreshError> {
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(BasePriceIndexApplyError::UnsupportedBackend.into());
    }
    if scopes.is_empty() || scopes.len() > MAX_REFRESH_SCOPES {
        return Err(BasePriceIndexRefreshError::InvalidScope);
    }
    scopes.iter().try_fold(30_000, |budget, (context, _)| {
        Ok(budget.min(context_budget(context)?))
    })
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
    let budget = refresh_budget(db, &scopes)?;
    tokio::time::timeout(
        Duration::from_millis(budget),
        refresh_base_price_index_rows(db, pricing, product_ids, scopes, None, None, None),
    )
    .await
    .map_err(|_| BasePriceIndexRefreshError::Deadline)?
}

async fn refresh_base_price_index_rows(
    db: &DatabaseConnection,
    pricing: &PricingService,
    product_ids: Vec<Uuid>,
    scopes: Vec<(PortContext, String)>,
    selected: Option<&BTreeMap<Uuid, (Uuid, i64)>>,
    deletions: Option<&DeletedBasePriceProof>,
    lease: Option<&BasePriceSweepLease>,
) -> Result<BasePriceIndexRefreshReport, BasePriceIndexRefreshError> {
    let mut snapshots = Vec::<StorefrontVariantBasePriceSnapshot>::with_capacity(scopes.len());
    let mut scope_keys = BTreeSet::new();
    for (context, currency) in scopes {
        let snapshot = if let Some(deletions) = deletions {
            pricing
                .read_storefront_variant_base_price_refresh_snapshot(
                    context,
                    product_ids.clone(),
                    currency,
                    deletions,
                )
                .await?
        } else {
            pricing
                .read_storefront_variant_base_price_snapshot(context, product_ids.clone(), currency)
                .await?
        };
        if !scope_keys.insert((
            snapshot.channel_id(),
            snapshot.channel_slug().to_owned(),
            snapshot.currency_code().to_owned(),
        )) {
            return Err(BasePriceIndexRefreshError::InvalidScope);
        }
        if let Some(first) = snapshots.first()
            && (first.tenant_id() != snapshot.tenant_id()
                || first.deleted_revisions() != snapshot.deleted_revisions()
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

    let configuration = pricing
        .require_base_price_refresh_configuration(&snapshots)
        .await
        .map_err(BasePriceIndexRefreshError::Configuration)?;
    if let Some(lease) = lease
        && (lease.configuration_id != configuration.configuration_id()
            || !pricing.base_price_sweep_is_current(lease).await?)
    {
        return Err(BasePriceIndexRefreshError::StaleSweep);
    }
    let first = &snapshots[0];
    let mut pending = pricing
        .pending_storefront_base_price_refreshes(first)
        .await?;
    if let Some(selected) = selected {
        pending = first
            .items()
            .iter()
            .filter_map(|row| {
                let (product_id, variant_id, revision) = revision_key(row);
                (pending.contains(&variant_id)
                    && selected.get(&variant_id) == Some(&(product_id, revision)))
                .then_some(variant_id)
            })
            .chain(
                first
                    .deleted_revisions()
                    .keys()
                    .copied()
                    .filter(|id| pending.contains(id)),
            )
            .collect();
    }
    if !pending.is_empty() {
        for snapshot in &snapshots {
            match apply_base_price_index_rows(
                db,
                snapshot,
                Some(&pending),
                Some(configuration.index_storage_id()),
            )
            .await
            {
                Ok(_) => {}
                Err(BasePriceIndexApplyError::ProjectionNotCurrent) => {
                    return Err(BasePriceIndexRefreshError::NewerIndexRevision);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    let completed = pricing
        .complete_storefront_base_price_refreshes(&snapshots, &configuration, &pending, lease)
        .await?;
    Ok(BasePriceIndexRefreshReport {
        candidates: pending.len(),
        completed,
    })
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

fn snapshot_price_key(
    snapshot: &StorefrontVariantBasePriceSnapshot,
    schema: &SchemaRef,
    variant_id: Uuid,
) -> EntityKey {
    EntityKey {
        tenant_id: snapshot.tenant_id(),
        schema: schema.clone(),
        entity_id: base_price_index_entity_id(
            variant_id,
            snapshot.channel_id(),
            snapshot.channel_slug(),
            snapshot.currency_code(),
        ),
        locale: None,
    }
}

fn price_source_version(revision: i64) -> Result<u64, BasePriceIndexApplyError> {
    u64::try_from(revision)
        .ok()
        .filter(|version| *version > 0)
        .ok_or(BasePriceIndexApplyError::InvalidRevision)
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
    apply_base_price_index_rows(db, snapshot, None, None).await
}

async fn apply_base_price_index_rows(
    db: &DatabaseConnection,
    snapshot: &StorefrontVariantBasePriceSnapshot,
    pending: Option<&BTreeSet<Uuid>>,
    index_storage_id: Option<Uuid>,
) -> Result<Vec<MutationApplyOutcome>, BasePriceIndexApplyError> {
    if db.get_database_backend() != DbBackend::Postgres {
        return Err(BasePriceIndexApplyError::UnsupportedBackend);
    }
    let schema = base_price_index_schema()?;
    let mut registry = SchemaRegistry::new();
    registry.register_batch([schema.clone()])?;

    let deliveries = snapshot_price_deliveries(snapshot, &schema.reference, pending, true)?;
    let tx = db.begin().await?;
    if let Some(expected) = index_storage_id
        && let Err(error) = lock_index_storage_identity(&tx, expected).await
    {
        tx.rollback().await?;
        return Err(error.into());
    }
    let result = async {
        let outcomes = apply_price_deliveries_in_transaction(
            db,
            &tx,
            snapshot.tenant_id(),
            &schema,
            &registry,
            &deliveries,
        )
        .await?;
        // Completion needs current materialization, not just a receipt for
        // an earlier application. Standalone snapshot apply still returns
        // duplicate and stale outcomes to its caller without acknowledging work.
        if pending.is_some()
            && !PostgresMutationStore::lock_current_deliveries_in_transaction(
                &tx,
                &registry,
                &deliveries,
            )
            .await?
        {
            return Err(BasePriceIndexApplyError::ProjectionNotCurrent);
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

async fn apply_price_deliveries_in_transaction(
    db: &DatabaseConnection,
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    schema: &IndexSchema,
    registry: &SchemaRegistry,
    deliveries: &[MutationDelivery],
) -> Result<Vec<MutationApplyOutcome>, BasePriceIndexApplyError> {
    PostgresMutationStore::new(db.clone())
        .apply_projection_batch_in_transaction(
            transaction,
            registry,
            tenant_id,
            &schema.reference,
            deliveries,
        )
        .await
        .map_err(|error| match error {
            ProjectionBatchError::InvalidScope => BasePriceIndexApplyError::InvalidProjectionScope,
            ProjectionBatchError::Schema(error) => BasePriceIndexApplyError::Registration(error),
            ProjectionBatchError::Mutation(error) => BasePriceIndexApplyError::Mutation(error),
        })
}

fn snapshot_price_deliveries(
    snapshot: &StorefrontVariantBasePriceSnapshot,
    schema: &SchemaRef,
    pending: Option<&BTreeSet<Uuid>>,
    include_retained_deletions: bool,
) -> Result<Vec<MutationDelivery>, BasePriceIndexApplyError> {
    let mut deliveries =
        Vec::with_capacity(snapshot.items().len() + snapshot.deleted_revisions().len());
    let rows = snapshot
        .items()
        .iter()
        .map(|row| {
            (
                row.item.variant_id,
                row.base_price_revision,
                row.item.price.as_ref(),
            )
        })
        .chain(
            snapshot
                .deleted_revisions()
                .iter()
                .filter(|_| include_retained_deletions)
                .map(|(&id, &revision)| (id, revision, None)),
        );
    for (variant_id, revision, price) in rows {
        if pending.is_some_and(|ids| !ids.contains(&variant_id)) {
            continue;
        }
        let source_version = price_source_version(revision)?;
        let key = snapshot_price_key(snapshot, schema, variant_id);
        let event_id = derive_index_schema_source_event_id(
            EVENT_DOMAIN,
            key.tenant_id,
            &key.schema,
            key.entity_id,
            None,
            source_version,
        )?;
        let mutation = if let Some(price) = price {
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

    Ok(deliveries)
}
