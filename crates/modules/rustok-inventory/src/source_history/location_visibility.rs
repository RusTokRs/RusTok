//! Owner write for location routing, with atomic source invalidation.
use chrono::Utc;
use rustok_api::PortContext;
use rustok_core::{events::TransactionalEventBus, resilience::with_timeout};
use sea_orm::{
    ColumnTrait, DatabaseTransaction, DbBackend, EntityTrait, JoinType, QueryFilter, QueryOrder,
    QuerySelect, RelationTrait,
    sea_query::{Expr, LockBehavior, LockType},
};
use serde_json::Value;
use uuid::Uuid;

use crate::entities::{inventory_item, inventory_level, stock_location};

use super::{
    InventorySourceError as E, InventorySourceHistory, MAX_SOURCE_LEVELS, MAX_SOURCE_PAGE,
};

const MAX_LOCATION_CHANNELS: usize = 64;
/// Maximum affected Variants in one atomic warehouse visibility edit.
pub const MAX_LOCATION_VISIBILITY_VARIANTS: usize = 1_024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StockLocationChannelVisibilityChange {
    pub location_id: Uuid,
    pub expected_channels: Vec<String>,
    pub allowed_channels: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockLocationChannelVisibilityOutcome {
    pub changed: bool,
    pub invalidated_variants: usize,
}

impl InventorySourceHistory {
    /// Update one PostgreSQL location's channel allowlist and atomically queue
    /// the original Inventory source refreshes. An empty allowlist means all
    /// channels. A repeated desired state is a no-op. A changed expected state
    /// or fan-out beyond the complete Variant/level bounds is refused. Owner
    /// proof is batched, but the new allowlist and all facts commit together.
    pub async fn set_location_channel_visibility(
        &self,
        context: &PortContext,
        events: &TransactionalEventBus,
        request: StockLocationChannelVisibilityChange,
    ) -> Result<StockLocationChannelVisibilityOutcome, E> {
        let (tenant, _) = super::scope(context, true)?;
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(E::Unsupported);
        }
        if request.location_id.is_nil() {
            return Err(E::InvalidRequest);
        }
        let actor = crate::stock_events::event_actor_id(context).map_err(|_| E::InvalidRequest)?;
        let expected = canonical_channels(request.expected_channels)?;
        let allowed = canonical_channels(request.allowed_channels)?;
        let (tx, started, budget) = super::baseline::begin(&self.db, context).await?;
        let result = with_timeout(budget.saturating_sub(started.elapsed()), || {
            change_visibility(
                &tx,
                events,
                tenant,
                actor,
                request.location_id,
                expected,
                allowed,
                &self.product,
            )
        })
        .await
        .unwrap_or(Err(E::DeadlineExceeded));
        super::baseline::finish(tx, result, started, budget).await
    }
}

async fn change_visibility(
    tx: &DatabaseTransaction,
    events: &TransactionalEventBus,
    tenant: Uuid,
    actor: Option<Uuid>,
    location_id: Uuid,
    expected: Vec<String>,
    allowed: Vec<String>,
    product: &crate::InventoryProductAvailabilityRuntime,
) -> Result<StockLocationChannelVisibilityOutcome, E> {
    // Stock writes already share this tenant fence before recording their
    // revision. Take it exclusively, then refuse contention on the location.
    super::gate(tx, tenant, true).await?;
    let (mut metadata, deleted_at) = stock_location::Entity::find_by_id(location_id)
        .filter(stock_location::Column::TenantId.eq(tenant))
        .select_only()
        .column(stock_location::Column::Metadata)
        .column(stock_location::Column::DeletedAt)
        .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
        .into_tuple::<(Value, Option<chrono::DateTime<chrono::FixedOffset>>)>()
        .one(tx)
        .await?
        .ok_or(E::InvalidRequest)?;
    if deleted_at.is_some() {
        return Err(E::Conflict);
    }
    let object = metadata.as_object_mut().ok_or(E::StateUnverified)?;
    let visibility = object
        .entry("channel_visibility")
        .or_insert_with(|| Value::Object(Default::default()));
    let visibility = visibility.as_object_mut().ok_or(E::StateUnverified)?;
    let current = match visibility.get("allowed_channel_slugs") {
        None => Vec::new(),
        Some(value) => {
            let values = serde_json::from_value(value.clone()).map_err(|_| E::StateUnverified)?;
            canonical_channels(values).map_err(|_| E::StateUnverified)?
        }
    };
    if current == allowed {
        return Ok(StockLocationChannelVisibilityOutcome {
            changed: false,
            invalidated_variants: 0,
        });
    }
    if current != expected {
        return Err(E::Conflict);
    }

    let mut invalidated_variants = 0;
    if let Some(baseline) = super::tracking_baseline(tx, tenant).await? {
        let affected = inventory_level::Entity::find()
            .select_only()
            .column(inventory_item::Column::VariantId)
            .column(inventory_item::Column::Id)
            .join(
                JoinType::InnerJoin,
                inventory_level::Relation::InventoryItem.def(),
            )
            .filter(inventory_level::Column::LocationId.eq(location_id))
            .order_by_asc(inventory_level::Column::InventoryItemId)
            .limit((MAX_LOCATION_VISIBILITY_VARIANTS + 1) as u64)
            .into_tuple::<(Uuid, Uuid)>()
            .all(tx)
            .await?;
        if affected.len() > MAX_LOCATION_VISIBILITY_VARIANTS {
            return Err(E::LimitExceeded);
        }
        let mut seen = std::collections::BTreeSet::new();
        if affected.iter().any(|(variant, _)| !seen.insert(*variant)) {
            return Err(E::StateUnverified);
        }
        let mut remaining = MAX_SOURCE_LEVELS;
        for page in affected.chunks(MAX_SOURCE_PAGE) {
            let snapshots = super::snapshot::capture_location_page(
                tx,
                product,
                tenant,
                location_id,
                page,
                remaining,
            )
            .await?;
            for snapshot in snapshots {
                remaining = remaining
                    .checked_sub(snapshot.level_count)
                    .ok_or(E::LimitExceeded)?;
                super::writer::invalidate_unchanged_stock(
                    tx, events, tenant, baseline, snapshot, actor,
                )
                .await?;
                invalidated_variants += 1;
            }
        }
    }
    visibility.insert(
        "allowed_channel_slugs".to_owned(),
        serde_json::json!(allowed),
    );
    let changed = stock_location::Entity::update_many()
        .col_expr(stock_location::Column::Metadata, Expr::value(metadata))
        .col_expr(stock_location::Column::UpdatedAt, Expr::value(Utc::now()))
        .filter(stock_location::Column::TenantId.eq(tenant))
        .filter(stock_location::Column::Id.eq(location_id))
        .exec(tx)
        .await?;
    if changed.rows_affected != 1 {
        return Err(E::StateUnverified);
    }
    Ok(StockLocationChannelVisibilityOutcome {
        changed: true,
        invalidated_variants,
    })
}

fn canonical_channels(mut channels: Vec<String>) -> Result<Vec<String>, E> {
    if channels.len() > MAX_LOCATION_CHANNELS
        || channels.iter().any(|channel| {
            !(1..=80).contains(&channel.len())
                || !channel.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || byte == b'-'
                        || byte == b'_'
                })
        })
    {
        return Err(E::InvalidRequest);
    }
    channels.sort_unstable();
    if channels.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(E::InvalidRequest);
    }
    Ok(channels)
}
