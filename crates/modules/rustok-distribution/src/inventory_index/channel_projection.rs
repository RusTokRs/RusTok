//! Explicit Inventory → Index materialization for one Channel scope.
use std::{collections::BTreeMap, time::Duration};

use rustok_api::PortContext;
use rustok_channel_ports::postgres_projection::{
    POSTGRES_ACTIVE_CHANNEL_SELECTORS, POSTGRES_CHANNEL_SELECTORS,
};
use rustok_index::{
    DomainError, EntityKey, EntityName, FieldCardinality, FieldName, IndexField, IndexMutation,
    IndexRecord, IndexSchema, IndexValue, IndexValueType, LocaleMode, ModuleName,
    MutationApplyOutcome, MutationDelivery, PostgresIndexQueryAdmissionCatalog,
    PostgresMutationStore, PostgresQueryEntityAdmission, SchemaRef, SchemaRegistry, SchemaVersion,
    lock_index_storage_identity,
};
use rustok_inventory::source_history::{
    InventoryChannelBackfill, InventoryChannelBackfillKey, InventoryChannelBackfillState,
    InventoryChannelStockObservation, InventorySourceError, MAX_SOURCE_PAGE,
    index_projection::POSTGRES_CURRENT_STOCK, load_channel_stock_in_transaction,
    lock_channel_stock_in_transaction, scan_channel_stock_keys_in_transaction,
};
use rustok_product::index_projection::POSTGRES_LIVE_VARIANT_IDENTITIES;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, Statement,
    TransactionTrait,
};
use thiserror::Error;
use uuid::Uuid;

const STOCK_NAMESPACE: Uuid = Uuid::from_u128(0xa389dffc19e04d439fffd7ea25c25937);
const DELIVERY_NAMESPACE: Uuid = Uuid::from_u128(0x1145fb5ca0224fcaa028b65bf653a0ed);

#[derive(Debug, Clone)]
pub struct ChannelStockRefresh {
    pub context: PortContext,
    pub channel_id: Uuid,
    pub baseline_id: Uuid,
    pub variants: Vec<Uuid>,
    pub index_storage_id: Uuid,
}

#[derive(Debug, Error)]
pub enum ChannelStockRefreshError {
    #[error("scoped stock refresh requires a valid, bounded PostgreSQL request")]
    Invalid,
    #[error("the selected Channel is not active in the current owner schema")]
    ChannelNotCurrent,
    #[error("another worker is filling this channel")]
    Busy,
    #[error("scoped stock refresh reached its deadline; retry the same scope")]
    Deadline,
    #[error(transparent)]
    Inventory(#[from] InventorySourceError),
    #[error("scoped stock refresh storage is unavailable")]
    Database(#[from] DbErr),
    #[error("scoped stock Index storage or operation could not be verified")]
    Index,
    #[error("the full channel stock batch is not current in the selected Index")]
    IndexNotCurrent,
}

pub fn channel_stock_index_schema() -> Result<IndexSchema, DomainError> {
    let field = |name, value_type| -> Result<IndexField, DomainError> {
        Ok(IndexField {
            name: FieldName::new(name)?,
            value_type,
            cardinality: FieldCardinality::One,
            nullable: false,
            selectable: true,
            filterable: true,
            sortable: value_type == IndexValueType::Integer,
        })
    };
    Ok(IndexSchema {
        reference: SchemaRef {
            module: ModuleName::new("rustok-inventory")?,
            entity: EntityName::new("variant-channel-stock")?,
            version: SchemaVersion::INITIAL,
        },
        locale_mode: LocaleMode::None,
        fields: vec![
            field("variant_id", IndexValueType::Uuid)?,
            field("product_id", IndexValueType::Uuid)?,
            field("baseline_id", IndexValueType::Uuid)?,
            field("change_id", IndexValueType::Uuid)?,
            field("channel_id", IndexValueType::Uuid)?,
            field("channel_slug", IndexValueType::String)?,
            field("available", IndexValueType::Integer)?,
        ],
        links: vec![],
    })
}

pub fn channel_stock_entity_id(variant_id: Uuid, channel_id: Uuid, slug: &str) -> Uuid {
    let mut bytes = Vec::with_capacity(32 + slug.len());
    bytes.extend_from_slice(variant_id.as_bytes());
    bytes.extend_from_slice(channel_id.as_bytes());
    bytes.extend_from_slice(slug.as_bytes());
    Uuid::new_v5(&STOCK_NAMESPACE, &bytes)
}

/// Persist one bounded caller-selected batch on the configured Index
/// destination. This does not register a worker, source or serving route.
pub async fn refresh_channel_stock_index(
    db: &DatabaseConnection,
    request: ChannelStockRefresh,
) -> Result<Vec<MutationApplyOutcome>, ChannelStockRefreshError> {
    let channel = request
        .context
        .channel
        .as_deref()
        .ok_or(ChannelStockRefreshError::Invalid)?;
    refresh_channels(
        db,
        &request.context,
        request.baseline_id,
        &request.variants,
        request.index_storage_id,
        &[(request.channel_id, channel)],
        false,
    )
    .await
}

pub(super) async fn refresh_channels(
    db: &DatabaseConnection,
    context: &PortContext,
    baseline_id: Uuid,
    variants: &[Uuid],
    index_storage_id: Uuid,
    channels: &[(Uuid, &str)],
    skip_inactive: bool,
) -> Result<Vec<MutationApplyOutcome>, ChannelStockRefreshError> {
    if !(1..=MAX_SOURCE_PAGE).contains(&variants.len()) {
        return Err(ChannelStockRefreshError::Invalid);
    }
    let result = refresh_batch(
        db,
        context,
        baseline_id,
        StockBatch::Keys(variants),
        index_storage_id,
        channels,
        skip_inactive,
    )
    .await?;
    Ok(result.outcomes)
}

pub(super) enum StockBatch<'a> {
    Keys(&'a [Uuid]),
    Page {
        after: Option<Uuid>,
        limit: usize,
    },
    Scheduled {
        key: &'a InventoryChannelBackfillKey,
        limit: usize,
    },
}

pub(super) struct StockBatchResult {
    pub outcomes: Vec<MutationApplyOutcome>,
    pub scanned: usize,
    pub next: Option<Uuid>,
}

pub(super) async fn refresh_batch(
    db: &DatabaseConnection,
    context: &PortContext,
    baseline_id: Uuid,
    batch: StockBatch<'_>,
    index_storage_id: Uuid,
    channels: &[(Uuid, &str)],
    skip_inactive: bool,
) -> Result<StockBatchResult, ChannelStockRefreshError> {
    use ChannelStockRefreshError as E;
    if db.get_database_backend() != DbBackend::Postgres
        || baseline_id.is_nil()
        || index_storage_id.is_nil()
        || channels.is_empty()
        || channels
            .iter()
            .any(|(id, slug)| id.is_nil() || slug.is_empty() || slug.len() > 100)
    {
        return Err(E::Invalid);
    }
    let tenant = context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or(E::Invalid)?;
    let budget = context
        .deadline_ms
        .filter(|ms| (1..=30_000).contains(ms))
        .ok_or(E::Invalid)?;
    tokio::time::timeout(Duration::from_millis(budget), async {
        let tx = db.begin().await?;
        let result = async {
            // No owner read may occur before the repeatable snapshot is set.
            tx.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await?;
            let mut checkpoint = None;
            let batch = match batch {
                StockBatch::Scheduled { key, limit } => {
                    if channels != &[(key.channel_id, key.channel_slug.as_str())]
                        || skip_inactive
                        || index_storage_id != key.index_storage_id
                    {
                        return Err(E::Invalid);
                    }
                    match InventoryChannelBackfill::begin(&tx, context, baseline_id, key).await? {
                        InventoryChannelBackfillState::Busy => return Err(E::Busy),
                        InventoryChannelBackfillState::Complete => {
                            return Ok(StockBatchResult {
                                outcomes: Vec::new(),
                                scanned: 0,
                                next: None,
                            });
                        }
                        InventoryChannelBackfillState::Ready(work) => {
                            let after = work.after;
                            checkpoint = Some(work);
                            StockBatch::Page { after, limit }
                        }
                    }
                }
                other => other,
            };
            let scanned_keys;
            let (variants, next) = match batch {
                StockBatch::Keys(keys) => (keys, None),
                StockBatch::Scheduled { .. } => return Err(E::Invalid),
                StockBatch::Page { after, limit } => {
                    let (keys, more) = scan_channel_stock_keys_in_transaction(
                        &tx,
                        context,
                        baseline_id,
                        after,
                        limit,
                    )
                    .await?;
                    let next = if more {
                        Some(*keys.last().ok_or(E::Index)?)
                    } else {
                        None
                    };
                    scanned_keys = keys;
                    (scanned_keys.as_slice(), next)
                }
            };
            let scanned = variants.len();
            let mut batches = Vec::with_capacity(channels.len());
            for &(channel_id, channel) in channels {
                let scoped_context = context.clone().with_channel(channel);
                let observations = if variants.is_empty() {
                    // The native page scan already verified its owner and baseline.
                    Vec::new()
                } else {
                    load_channel_stock_in_transaction(&tx, &scoped_context, baseline_id, variants, &rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(rustok_product::in_process_product_variant_inventory_transaction_port()))
                        .await?
                };
                let current = tx
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        format!(
                            "SELECT is_active FROM ({POSTGRES_CHANNEL_SELECTORS}) channel
                             WHERE tenant_id = $1 AND channel_id = $2 AND slug = $3"
                        ),
                        [tenant.into(), channel_id.into(), channel.into()],
                    ))
                    .await?
                    .map(|row| row.try_get::<bool>("", "is_active"))
                    .transpose()?;
                match current {
                    Some(true) => {}
                    Some(false) if skip_inactive => continue,
                    _ => return Err(E::ChannelNotCurrent),
                }
                batches.push((channel_id, channel, observations));
            }
            if batches.is_empty() {
                // All exactly configured channels are dormant in this snapshot.
                return Ok(StockBatchResult {
                    outcomes: Vec::new(),
                    scanned,
                    next,
                });
            }
            lock_index_storage_identity(&tx, index_storage_id)
                .await
                .map_err(|_| E::Index)?;
            if scanned == 0 {
                if let Some(checkpoint) = checkpoint {
                    checkpoint.advance(next).await?;
                }
                return Ok(StockBatchResult {
                    outcomes: Vec::new(),
                    scanned,
                    next,
                });
            }
            let schema = channel_stock_index_schema().map_err(|_| E::Index)?;
            let mut registry = SchemaRegistry::new();
            registry
                .register_batch([schema.clone()])
                .map_err(|_| E::Index)?;
            let mut deliveries = Vec::new();
            for (channel_id, channel, observations) in batches {
                for observation in observations {
                    deliveries.push(stock_delivery(
                        tenant,
                        &schema,
                        channel_id,
                        channel,
                        &observation,
                    )?);
                }
            }
            let outcomes = PostgresMutationStore::new(db.clone())
                .apply_projection_batch_in_transaction(
                    &tx,
                    &registry,
                    tenant,
                    &schema.reference,
                    &deliveries,
                )
                .await
                .map_err(|_| E::Index)?;
            if let Some(checkpoint) = checkpoint {
                checkpoint.advance(next).await?;
            }
            Ok(StockBatchResult {
                outcomes,
                scanned,
                next,
            })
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
    })
    .await
    .map_err(|_| E::Deadline)?
}

fn stock_delivery(
    tenant: Uuid,
    schema: &IndexSchema,
    channel_id: Uuid,
    channel: &str,
    observation: &InventoryChannelStockObservation,
) -> Result<MutationDelivery, ChannelStockRefreshError> {
    use ChannelStockRefreshError as E;
    let stock = &observation.stock;
    let entity_id = channel_stock_entity_id(stock.variant_id, channel_id, channel);
    let key = EntityKey {
        tenant_id: tenant,
        schema: schema.reference.clone(),
        entity_id,
        locale: None,
    };
    let mut bytes = [0; 32];
    bytes[..16].copy_from_slice(entity_id.as_bytes());
    bytes[16..].copy_from_slice(stock.change_id.as_bytes());
    let event_id = Uuid::new_v5(&DELIVERY_NAMESPACE, &bytes);
    let mutation = if let Some(available) = observation.available {
        let fields = [
            ("variant_id", IndexValue::Uuid(stock.variant_id)),
            ("product_id", IndexValue::Uuid(stock.product_id)),
            ("baseline_id", IndexValue::Uuid(stock.baseline_id)),
            ("change_id", IndexValue::Uuid(stock.change_id)),
            ("channel_id", IndexValue::Uuid(channel_id)),
            ("channel_slug", IndexValue::String(channel.to_owned())),
            ("available", IndexValue::Integer(i64::from(available))),
        ]
        .into_iter()
        .map(|(name, value)| FieldName::new(name).map(|name| (name, value)))
        .collect::<Result<BTreeMap<_, _>, _>>()
        .map_err(|_| E::Index)?;
        IndexMutation::Upsert {
            event_id,
            record: IndexRecord {
                key,
                source_version: stock.source_version,
                fields,
                links: vec![],
            },
        }
    } else {
        IndexMutation::Delete {
            event_id,
            key,
            source_version: stock.source_version,
        }
    };
    MutationDelivery::from_event("inventory-channel-stock", mutation).map_err(|_| E::Index)
}

/// Publish one complete Channel page to an explicitly identified separate Index.
/// Hold native owner row locks until the single destination transaction finishes.
/// No owner write, replay checkpoint, automatic delivery or serving route is
/// enabled. A lost acknowledgement is retried with the original request.
pub async fn publish_channel_stock_to_separate_store(
    owner: &DatabaseConnection,
    index: &DatabaseConnection,
    request: ChannelStockRefresh,
) -> Result<Vec<MutationApplyOutcome>, ChannelStockRefreshError> {
    use ChannelStockRefreshError as E;
    let scope = SeparateStockScope::new(
        owner.get_database_backend(),
        index.get_database_backend(),
        &request,
    )?;
    tokio::time::timeout(Duration::from_millis(scope.budget), async {
        let owner_tx = owner.begin().await?;
        let result = async {
            let observations = scope.lock_owner(&owner_tx).await?;
            let (schema, registry, deliveries) = scope.deliveries(&observations)?;
            let index_tx = index.begin().await?;
            let write = async {
                scope.lock_target(&index_tx).await?;
                let outcomes = PostgresMutationStore::new(index.clone())
                    .apply_projection_batch_in_transaction(
                        &index_tx,
                        &registry,
                        scope.tenant,
                        &schema.reference,
                        &deliveries,
                    )
                    .await
                    .map_err(|_| E::Index)?;
                if !PostgresMutationStore::lock_current_deliveries_in_transaction(
                    &index_tx,
                    &registry,
                    &deliveries,
                )
                .await
                .map_err(|_| E::Index)?
                {
                    return Err(E::Index);
                }
                // Refuse before committing if the owner lock session was lost.
                owner_tx.execute_unprepared("SELECT 1").await?;
                Ok(outcomes)
            }
            .await;
            match write {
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
    .map_err(|_| E::Deadline)?
}

/// Verified availability for one SKU in the requested channel and snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedChannelStock {
    pub variant_id: Uuid,
    pub product_id: Uuid,
    /// None only for a confirmed retained deletion; Some(0) is live zero.
    pub available: Option<i32>,
}

/// Verify the whole bounded, Product-admitted candidate batch before applying
/// stock predicates, ordering or pagination. This explicit shadow read takes
/// one owner snapshot, holds its original revisions and requires the exact
/// current payload or tombstone and receipt in the selected Index. It does not
/// repair either database, fall back, or certify buyer visibility.
pub async fn read_verified_channel_stock_from_separate_store(
    owner: &DatabaseConnection,
    index: &DatabaseConnection,
    request: ChannelStockRefresh,
) -> Result<Vec<VerifiedChannelStock>, ChannelStockRefreshError> {
    use ChannelStockRefreshError as E;
    let scope = SeparateStockScope::new(
        owner.get_database_backend(),
        index.get_database_backend(),
        &request,
    )?;
    let deadline = tokio::time::Instant::now() + Duration::from_millis(scope.budget);
    let result = tokio::time::timeout_at(deadline, async {
        let source = owner.begin().await?;
        let observations = scope.lock_owner(&source).await?;
        let (_, registry, deliveries) = scope.deliveries(&observations)?;
        let target = index.begin().await?;
        scope.lock_target(&target).await?;
        if !PostgresMutationStore::lock_current_deliveries_in_transaction(
            &target,
            &registry,
            &deliveries,
        )
        .await
        .map_err(|_| E::Index)?
        {
            return Err(E::IndexNotCurrent);
        }
        source.execute_unprepared("SELECT 1").await?;
        target.rollback().await?;
        source.rollback().await?;
        Ok(verified_stock(observations))
    })
    .await
    .map_err(|_| E::Deadline)?;
    if tokio::time::Instant::now() >= deadline {
        return Err(E::Deadline);
    }
    result
}

/// Verify the bounded Inventory batch on a caller-owned Index query snapshot.
#[cfg(all(feature = "mod-pricing", feature = "mod-marketplace_listing"))]
pub(crate) async fn verify_channel_stock_in_index_snapshot(
    owner: &DatabaseTransaction,
    index: &DatabaseTransaction,
    request: &ChannelStockRefresh,
) -> Result<Vec<VerifiedChannelStock>, ChannelStockRefreshError> {
    use ChannelStockRefreshError as E;
    let scope = SeparateStockScope::new(
        owner.get_database_backend(),
        index.get_database_backend(),
        request,
    )?;
    let observations = scope.lock_current_owner(owner).await?;
    let (_, registry, deliveries) = scope.deliveries(&observations)?;
    rustok_index::verify_index_storage_identity_in_snapshot(index, request.index_storage_id)
        .await
        .map_err(|_| E::Index)?;
    if !PostgresMutationStore::verify_current_deliveries_in_snapshot(index, &registry, &deliveries)
        .await
        .map_err(|_| E::Index)?
    {
        return Err(E::IndexNotCurrent);
    }
    Ok(verified_stock(observations))
}

fn verified_stock(
    observations: Vec<InventoryChannelStockObservation>,
) -> Vec<VerifiedChannelStock> {
    observations
        .into_iter()
        .map(|row| VerifiedChannelStock {
            variant_id: row.stock.variant_id,
            product_id: row.stock.product_id,
            available: row.available,
        })
        .collect()
}

struct SeparateStockScope<'a> {
    request: &'a ChannelStockRefresh,
    tenant: Uuid,
    channel: &'a str,
    budget: u64,
}

impl<'a> SeparateStockScope<'a> {
    fn new(
        owner: DbBackend,
        index: DbBackend,
        request: &'a ChannelStockRefresh,
    ) -> Result<Self, ChannelStockRefreshError> {
        use ChannelStockRefreshError as E;
        let channel = request
            .context
            .channel
            .as_deref()
            .filter(|slug| !slug.is_empty() && slug.len() <= 100)
            .ok_or(E::Invalid)?;
        let tenant = request
            .context
            .tenant_id
            .parse::<Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or(E::Invalid)?;
        let budget = request
            .context
            .deadline_ms
            .filter(|ms| (1..=30_000).contains(ms))
            .ok_or(E::Invalid)?;
        if owner != DbBackend::Postgres
            || index != DbBackend::Postgres
            || request.index_storage_id.is_nil()
            || request.channel_id.is_nil()
            || request.baseline_id.is_nil()
            || !(1..=MAX_SOURCE_PAGE).contains(&request.variants.len())
        {
            return Err(E::Invalid);
        }
        Ok(Self {
            request,
            tenant,
            channel,
            budget,
        })
    }

    async fn lock_owner(
        &self,
        transaction: &DatabaseTransaction,
    ) -> Result<Vec<InventoryChannelStockObservation>, ChannelStockRefreshError> {
        transaction
            .execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .await?;
        cap_statement_timeout(transaction, self.budget).await?;
        self.lock_current_owner(transaction).await
    }

    async fn lock_current_owner(
        &self,
        transaction: &DatabaseTransaction,
    ) -> Result<Vec<InventoryChannelStockObservation>, ChannelStockRefreshError> {
        let observations = lock_channel_stock_in_transaction(
            transaction,
            &self.request.context,
            self.request.baseline_id,
            &self.request.variants,
            &rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
                rustok_product::in_process_product_variant_inventory_transaction_port(),
            ),
        )
        .await?;
        let selected = transaction
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!(
                    "SELECT channel_id FROM ({POSTGRES_ACTIVE_CHANNEL_SELECTORS}) channel
                 WHERE tenant_id = $1 AND channel_id = $2 AND slug = $3
                 FOR SHARE OF channel NOWAIT"
                ),
                [
                    self.tenant.into(),
                    self.request.channel_id.into(),
                    self.channel.into(),
                ],
            ))
            .await?;
        if selected.is_none() {
            return Err(ChannelStockRefreshError::ChannelNotCurrent);
        }
        lock_live_stock_identities(transaction, self.tenant, &observations).await?;
        Ok(observations)
    }

    async fn lock_target(
        &self,
        transaction: &DatabaseTransaction,
    ) -> Result<(), ChannelStockRefreshError> {
        cap_statement_timeout(transaction, self.budget).await?;
        lock_index_storage_identity(transaction, self.request.index_storage_id)
            .await
            .map_err(|_| ChannelStockRefreshError::Index)
    }

    fn deliveries(
        &self,
        observations: &[InventoryChannelStockObservation],
    ) -> Result<(IndexSchema, SchemaRegistry, Vec<MutationDelivery>), ChannelStockRefreshError>
    {
        use ChannelStockRefreshError as E;
        let schema = channel_stock_index_schema().map_err(|_| E::Index)?;
        let mut registry = SchemaRegistry::new();
        registry
            .register_batch([schema.clone()])
            .map_err(|_| E::Index)?;
        let mut deliveries = observations
            .iter()
            .map(|row| {
                stock_delivery(
                    self.tenant,
                    &schema,
                    self.request.channel_id,
                    self.channel,
                    row,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        deliveries.sort_unstable_by_key(|delivery| delivery.mutation().key().entity_id);
        Ok((schema, registry, deliveries))
    }
}

async fn lock_live_stock_identities(
    transaction: &DatabaseTransaction,
    tenant: Uuid,
    observations: &[InventoryChannelStockObservation],
) -> Result<(), ChannelStockRefreshError> {
    let live: Vec<_> = observations.iter().filter(|row| !row.stock.deleted)
        .map(|row| serde_json::json!({ "variant_id": row.stock.variant_id, "product_id": row.stock.product_id }))
        .collect();
    if live.is_empty() {
        return Ok(());
    }
    let expected = live.len();
    let rows = transaction
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT sku.variant_id
                 FROM jsonb_to_recordset($2::jsonb) AS requested(variant_id UUID, product_id UUID)
                 JOIN ({POSTGRES_LIVE_VARIANT_IDENTITIES}) sku
                   ON sku.tenant_id = $1 AND sku.variant_id = requested.variant_id
                   AND sku.product_id = requested.product_id
                 ORDER BY sku.variant_id FOR SHARE OF sku NOWAIT"
            ),
            [tenant.into(), serde_json::Value::Array(live).into()],
        ))
        .await?;
    if rows.len() != expected {
        return Err(InventorySourceError::StateUnverified.into());
    }
    Ok(())
}

async fn cap_statement_timeout(
    transaction: &DatabaseTransaction,
    budget: u64,
) -> Result<(), DbErr> {
    transaction
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config('statement_timeout',
            LEAST(COALESCE(NULLIF(setting::bigint, 0), $1::bigint), $1::bigint)::text,
            true) FROM pg_settings WHERE name = 'statement_timeout'",
            [i64::try_from(budget)
                .map_err(|error| DbErr::Custom(error.to_string()))?
                .into()],
        ))
        .await?;
    Ok(())
}

/// An old row is unavailable until its exact Inventory source revision
/// has been refreshed. Callers still bind a single selected Channel.
pub fn register_channel_stock_query_admission(
    catalog: &mut PostgresIndexQueryAdmissionCatalog,
) -> rustok_core::Result<SchemaRef> {
    let error = |_| rustok_core::Error::Validation("channel stock admission is invalid".into());
    let schema = channel_stock_index_schema().map_err(error)?.reference;
    let predicate = PostgresQueryEntityAdmission::new(format!(
        r#"
EXISTS (
    SELECT 1 FROM ({POSTGRES_CURRENT_STOCK}) AS stock
    JOIN ({POSTGRES_LIVE_VARIANT_IDENTITIES}) AS sku
      ON sku.tenant_id = stock.tenant_id AND sku.variant_id = stock.variant_id
      AND sku.product_id = stock.product_id
    JOIN ({POSTGRES_ACTIVE_CHANNEL_SELECTORS}) AS channel ON channel.tenant_id = stock.tenant_id
    WHERE pg_catalog.to_regclass('index_entities')
        = pg_catalog.to_regclass(pg_catalog.format('%I.index_entities', pg_catalog.current_schema()))
      AND stock.tenant_id = {{{{entity}}}}.tenant_id
      AND stock.variant_id::text = {{{{entity}}}}.payload #>> '{{variant_id,value}}'
      AND stock.product_id::text = {{{{entity}}}}.payload #>> '{{product_id,value}}'
      AND stock.baseline_id::text = {{{{entity}}}}.payload #>> '{{baseline_id,value}}'
      AND stock.last_change_id::text = {{{{entity}}}}.payload #>> '{{change_id,value}}'
      AND stock.source_version = {{{{entity}}}}.source_version
      AND channel.channel_id::text = {{{{entity}}}}.payload #>> '{{channel_id,value}}'
      AND channel.slug = {{{{entity}}}}.payload #>> '{{channel_slug,value}}'
)
"#
    ))
    .map_err(|_| {
        rustok_core::Error::Validation("channel stock query predicate is invalid".into())
    })?;
    catalog
        .register("inventory", schema.clone(), predicate)
        .map_err(|_| {
            rustok_core::Error::Validation("channel stock query rule is unavailable".into())
        })?;
    Ok(schema)
}
