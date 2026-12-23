//! Product-owned cleanup of a durably deleted Brand association.
use super::{CatalogService, commands::find_product_for_update_in_tx, concurrency::next_revision};
use crate::entities::{product, product_brand};
use crate::error::{CommerceError, CommerceResult};
use crate::services::{
    catalog_schema_service::policy::lock_schema_for_product_write,
    write_transaction::ProductWriteTransaction,
};
use async_trait::async_trait;
use chrono::Utc;
use rustok_core::{
    Error as CoreError,
    events::{EventEnvelope, EventHandler, HandlerResult},
};
use rustok_events::{
    BrandLifecycleEvent, ContractEventEnvelope, ContractEventPayload, DomainEvent,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set,
};
use uuid::Uuid;

/// Selected embedded Product command owner, not a host-side reconstruction of
/// the Product repository. A remote owner must register its own handler.
#[derive(Clone)]
pub(crate) struct ProductBrandLifecycleAuthority {
    catalog: CatalogService,
}

impl ProductBrandLifecycleAuthority {
    pub(crate) fn new(catalog: CatalogService) -> Self {
        Self { catalog }
    }
}

/// Keep each transaction bounded. Brand identity cannot be reused, and the
/// preceding Brand admission fence prevents any new attachment after deletion.
const BATCH_SIZE: u64 = 128;

impl CatalogService {
    async fn remove_deleted_brand(
        &self,
        tenant_id: Uuid,
        brand_id: Uuid,
        actor_id: Option<Uuid>,
    ) -> CommerceResult<()> {
        loop {
            let txn =
                ProductWriteTransaction::begin_read_committed(&self.db, self.event_bus.clone())
                    .await?;
            lock_schema_for_product_write(&txn, tenant_id).await?;
            let candidates = product_brand::Entity::find()
                .select_only()
                .column(product_brand::Column::ProductId)
                .filter(product_brand::Column::TenantId.eq(tenant_id))
                .filter(product_brand::Column::BrandId.eq(brand_id))
                .distinct()
                .order_by_asc(product_brand::Column::ProductId)
                .limit(BATCH_SIZE)
                .into_tuple::<Uuid>()
                .all(&txn)
                .await?;
            if candidates.is_empty() {
                txn.commit().await?;
                return Ok(());
            }

            for product_id in candidates {
                // Same Product lock as editorial mutations. A concurrent edit
                // can already have detached Brand; reload under the lock.
                let parent = match find_product_for_update_in_tx(&txn, tenant_id, product_id).await
                {
                    Ok(parent) => Some(parent),
                    Err(CommerceError::ProductNotFound(_)) => None,
                    Err(error) => return Err(error),
                };
                let deleted = product_brand::Entity::delete_many()
                    .filter(product_brand::Column::TenantId.eq(tenant_id))
                    .filter(product_brand::Column::ProductId.eq(product_id))
                    .filter(product_brand::Column::BrandId.eq(brand_id))
                    .exec(&txn)
                    .await?;
                let Some(parent) = parent else {
                    // The normal Product FK already removes links on deletion.
                    // Clean a legacy tenant-mismatched link without touching the
                    // foreign Product row or claiming its revision.
                    continue;
                };
                if deleted.rows_affected == 0 {
                    continue;
                }

                let remaining = product_brand::Entity::find()
                    .filter(product_brand::Column::TenantId.eq(tenant_id))
                    .filter(product_brand::Column::ProductId.eq(product_id))
                    .order_by_asc(product_brand::Column::Position)
                    .order_by_asc(product_brand::Column::BrandId)
                    .all(&txn)
                    .await?;
                // Retain an existing primary. If the deleted Brand was the
                // primary (or legacy links lacked one), promote deterministically.
                if !remaining.iter().any(|link| link.is_primary)
                    && let Some(first) = remaining.into_iter().next()
                {
                    let mut active: product_brand::ActiveModel = first.into();
                    active.is_primary = Set(true);
                    active.update(&txn).await?;
                }

                let revision = next_revision(parent.revision)?;
                let mut active: product::ActiveModel = parent.into();
                active.revision = Set(revision);
                active.updated_at = Set(Utc::now().into());
                active.update(&txn).await?;
                // Product's existing transaction publishes its normal Index
                // refresh ledger and change journals atomically. A redelivery
                // only sees remaining links, never emits a second revision.
                txn.publish_in_tx(
                    tenant_id,
                    actor_id,
                    DomainEvent::ProductUpdated { product_id },
                )
                .await?;
            }
            txn.commit().await?;
        }
    }
}

#[async_trait]
impl EventHandler for ProductBrandLifecycleAuthority {
    fn name(&self) -> &'static str {
        "product_brand_deleted"
    }
    fn handles(&self, _: &DomainEvent) -> bool {
        false
    }
    async fn handle(&self, _: &EventEnvelope) -> HandlerResult {
        Err(CoreError::Validation(
            "Product Brand handler requires a sealed lifecycle fact".into(),
        ))
    }
    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        matches!(
            payload,
            ContractEventPayload::BrandLifecycle(BrandLifecycleEvent::BrandDeleted { .. })
        )
    }
    async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
        let payload = envelope
            .payload()
            .map_err(|error| CoreError::Validation(error.to_string()))?;
        let ContractEventPayload::BrandLifecycle(BrandLifecycleEvent::BrandDeleted { brand_id }) =
            payload
        else {
            return Err(CoreError::Validation(
                "Product Brand handler requires BrandDeleted".into(),
            ));
        };
        self.catalog
            .remove_deleted_brand(envelope.tenant_id(), *brand_id, envelope.actor_id())
            .await
            .map_err(|error| match error {
                CommerceError::Database(error) => CoreError::Database(error),
                CommerceError::Core(error) => error,
                other => CoreError::Internal(other.to_string()),
            })
    }
}
