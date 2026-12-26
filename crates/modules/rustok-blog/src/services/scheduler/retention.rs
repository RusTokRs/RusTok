//! The Blog comment projection ledger retention worker.
//!
//! Discovers expired deliveries, compacts the tenant ledger and registers the
//! retention worker.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use rustok_api::{
    ModuleWorkError, ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome, ModuleWorkSource,
};
use rustok_runtime::{HostRuntimeContext, ModuleWorkRegistration, ModuleWorkScheduler};
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Select,
    sea_query::{Alias, Expr, ExprTrait, Query},
};
use uuid::Uuid;

use crate::entities::blog_comment_projection_delivery;

/// Stable scheduler identity for Blog comment projection ledger retention.
pub const BLOG_COMMENT_PROJECTION_RETENTION_WORKER: &str = "blog_comment_projection_retention";
/// Deliveries processed before this window carry no replay information the
/// projection still consults (see the retention worker's safety argument).
const COMMENT_PROJECTION_DELIVERY_RETENTION_DAYS: i64 = 30;
/// Upper bound of ledger rows one retention iteration removes for one tenant.
const COMMENT_PROJECTION_RETENTION_BATCH: u64 = 200;

/// A delivery is eligible only when it is old and a strictly newer post
/// projection revision exists in the same tenant/post scope. Event IDs are
/// opaque identities and never participate in ordering. Apply this predicate
/// before limiting either discovery or the cleanup batch.
fn compactable_deliveries(
    cutoff: chrono::DateTime<chrono::FixedOffset>,
) -> Select<blog_comment_projection_delivery::Entity> {
    use blog_comment_projection_delivery::{Column, Entity};

    let newer = Alias::new("newer_delivery");
    let newer_posts = Query::select()
        .column((newer.clone(), Column::PostId))
        .from_as(Entity, newer.clone())
        .and_where(
            Expr::col((
                newer.clone(),
                Alias::new(rustok_api::bound_table::PARTITION),
            ))
            .eq(rustok_api::bound_table::partition_key::<Entity>()),
        )
        .and_where(
            Expr::col((newer.clone(), Column::PostId)).eq(Expr::col((Entity, Column::PostId))),
        )
        .and_where(
            Expr::col((newer, Column::ProjectionRevision))
                .gt(Expr::col((Entity, Column::ProjectionRevision))),
        )
        .to_owned();

    Entity::find()
        .filter(Column::ProcessedAt.lt(cutoff))
        .filter(Expr::col((Entity, Column::PostId)).in_subquery(newer_posts))
}

/// Tenant-rotating cleanup of the Comments projection delivery ledger.
///
/// The delivery ledger contains exact-event receipts with their committed
/// generation. The current generation lives on the Blog post. The handler
/// re-reads the authoritative public count from Comments, so replay after
/// the retention window converges to the same absolute count. Keep the highest
/// actual receipt per tenant/post under the existing retention policy; event
/// IDs do not define a causal frontier.
pub struct BlogCommentProjectionRetentionWorkAdapter {
    database: DatabaseConnection,
    // Fairness hint only, like the scheduled-publish cursor: the stale-delivery
    // predicate remains the durable source of truth.
    last_claimed_partition: Arc<tokio::sync::Mutex<Option<Uuid>>>,
}

impl BlogCommentProjectionRetentionWorkAdapter {
    pub fn new(database: DatabaseConnection) -> Self {
        Self {
            database,
            last_claimed_partition: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    pub async fn register_with(
        self,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        let adapter = Arc::new(self);
        scheduler.register(adapter.clone(), adapter).await
    }

    /// Rotate only over tenants that hold compactable delivery rows.
    async fn next_due_partition(&self) -> Result<Option<Uuid>, ModuleWorkError> {
        let cutoff = (Utc::now() - Duration::days(COMMENT_PROJECTION_DELIVERY_RETENTION_DAYS))
            .fixed_offset();
        // An async mutex is held over discovery to prevent concurrent local
        // claims from advancing the fairness cursor based on the same state.
        let mut last = self.last_claimed_partition.lock().await;
        let next = rustok_api::bound_table::next_work_partition(
            &self.database,
            compactable_deliveries(cutoff),
            *last,
            &[],
        )
        .await
        .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
        if let Some(key) = next {
            *last = Some(key);
        }
        Ok(next)
    }

    /// Compact up to [`COMMENT_PROJECTION_RETENTION_BATCH`] stale ledger rows of one
    /// tenant, always keeping the highest projection revision for each post.
    async fn compact_partition(
        &self,
        storage: rustok_api::StorageScope,
    ) -> Result<u64, ModuleWorkError> {
        let cutoff = (Utc::now() - Duration::days(COMMENT_PROJECTION_DELIVERY_RETENTION_DAYS))
            .fixed_offset();

        let deletable: Vec<Uuid> = compactable_deliveries(cutoff)
            .filter(storage.predicate::<blog_comment_projection_delivery::Entity>())
            .select_only()
            .column(blog_comment_projection_delivery::Column::EventId)
            .order_by_asc(blog_comment_projection_delivery::Column::ProcessedAt)
            .order_by_asc(blog_comment_projection_delivery::Column::EventId)
            .limit(COMMENT_PROJECTION_RETENTION_BATCH)
            .into_tuple::<Uuid>()
            .all(&self.database)
            .await
            .map_err(|error| ModuleWorkError::Handler(error.to_string()))?;
        if deletable.is_empty() {
            return Ok(0);
        }

        // Every selected row is strictly below a same-scope frontier, which
        // compaction itself cannot remove. Concurrent compaction is idempotent;
        // post deletion cascades the entire scope. No whole-history UUID
        // aggregation or materialization is needed.
        let deleted = blog_comment_projection_delivery::Entity::delete_many()
            .filter(storage.predicate::<blog_comment_projection_delivery::Entity>())
            .filter(blog_comment_projection_delivery::Column::EventId.is_in(deletable))
            .exec(&self.database)
            .await
            .map_err(|error| ModuleWorkError::Handler(error.to_string()))?;
        Ok(deleted.rows_affected)
    }
}

pub struct BlogCommentProjectionRetentionWorkRegistration;

#[async_trait]
impl ModuleWorkRegistration for BlogCommentProjectionRetentionWorkRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        BlogCommentProjectionRetentionWorkAdapter::new(host.db_clone())
            .register_with(scheduler)
            .await
    }
}

#[async_trait]
impl ModuleWorkSource for BlogCommentProjectionRetentionWorkAdapter {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError> {
        if worker_slug != BLOG_COMMENT_PROJECTION_RETENTION_WORKER {
            return Ok(None);
        }
        self.next_due_partition()
            .await?
            .map(|key| ModuleWorkItem::for_partition(BLOG_COMMENT_PROJECTION_RETENTION_WORKER, key))
            .transpose()
    }

    async fn complete(
        &self,
        _item: &ModuleWorkItem,
        _outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError> {
        // The delivery ledger is the durable state: a purged row is no longer stale.
        Ok(())
    }
}

#[async_trait]
impl ModuleWorkHandler for BlogCommentProjectionRetentionWorkAdapter {
    fn worker_slug(&self) -> &'static str {
        BLOG_COMMENT_PROJECTION_RETENTION_WORKER
    }

    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        let storage = item.partition_scope(BLOG_COMMENT_PROJECTION_RETENTION_WORKER)?;
        let purged = self.compact_partition(storage).await?;
        if purged > 0 {
            tracing::info!(
                storage = ?storage,
                purged,
                "Blog comment projection retention compacted stale deliveries"
            );
        }
        Ok(ModuleWorkOutcome::Completed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::hardening::{create_draft_post, setup_hardening_schema};

    #[tokio::test]
    async fn retention_drains_eligible_rows_past_old_frontiers_and_stops_claiming() {
        let (db, events) = setup_hardening_schema().await;
        let tenant_id = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let post_id = create_draft_post(&db, &events, tenant_id, "retention").await;
        let other_post = create_draft_post(&db, &events, other_tenant, "other-retention").await;
        let comment_id = Uuid::new_v4();
        let now = Utc::now();
        let mut rows = Vec::new();

        // These old single-delivery rows are superseded by later revisions
        // for the same post and must not become permanent per-comment frontiers.
        for index in 1..=COMMENT_PROJECTION_RETENTION_BATCH {
            rows.push(blog_comment_projection_delivery::Model {
                event_id: Uuid::from_u128(u128::from(index)),
                post_id,
                comment_id: Uuid::new_v4(),
                delta: 0,
                projection_revision: index as i64,
                processed_at: (now - Duration::days(90)).fixed_offset(),
            });
        }

        let history_count = COMMENT_PROJECTION_RETENTION_BATCH + 1;
        for index in 1..=history_count {
            rows.push(blog_comment_projection_delivery::Model {
                event_id: Uuid::from_u128(1000 + u128::from(index)),
                post_id,
                comment_id,
                delta: 0,
                projection_revision: (COMMENT_PROJECTION_RETENTION_BATCH + index) as i64,
                processed_at: (now - Duration::days(60)).fixed_offset(),
            });
        }

        let frontier_id = Uuid::from_u128(2000);
        let frontier_revision = (COMMENT_PROJECTION_RETENTION_BATCH + history_count + 1) as i64;
        rows.push(blog_comment_projection_delivery::Model {
            event_id: frontier_id,
            post_id,
            comment_id,
            delta: 1,
            projection_revision: frontier_revision,
            processed_at: now.fixed_offset(),
        });

        let foreign_frontier = Uuid::from_u128(3000);
        rows.push(blog_comment_projection_delivery::Model {
            event_id: foreign_frontier,
            post_id: other_post,
            comment_id: Uuid::new_v4(),
            delta: 0,
            projection_revision: 1,
            processed_at: (now - Duration::days(90)).fixed_offset(),
        });

        let foreign = rows.pop().unwrap();
        let tx = sea_orm::TransactionTrait::begin(&db).await.unwrap();
        rustok_api::StorageScope::try_from(tenant_id)
            .unwrap()
            .insert_on::<blog_comment_projection_delivery::Entity>(&tx, rows)
            .await
            .unwrap();
        rustok_api::StorageScope::try_from(other_tenant)
            .unwrap()
            .insert_on::<blog_comment_projection_delivery::Entity>(&tx, [foreign])
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let adapter = BlogCommentProjectionRetentionWorkAdapter::new(db.clone());
        assert_eq!(
            adapter.next_due_partition().await.expect("claim"),
            Some(tenant_id)
        );
        assert_eq!(
            adapter
                .compact_partition(rustok_api::StorageScope::try_from(tenant_id).unwrap())
                .await
                .expect("first batch"),
            COMMENT_PROJECTION_RETENTION_BATCH
        );
        assert_eq!(
            adapter.next_due_partition().await.expect("claim"),
            Some(tenant_id)
        );
        assert_eq!(
            adapter
                .compact_partition(rustok_api::StorageScope::try_from(tenant_id).unwrap())
                .await
                .expect("second batch"),
            COMMENT_PROJECTION_RETENTION_BATCH
        );
        assert_eq!(
            adapter.next_due_partition().await.expect("claim"),
            Some(tenant_id)
        );
        assert_eq!(
            adapter
                .compact_partition(rustok_api::StorageScope::try_from(tenant_id).unwrap())
                .await
                .expect("last row"),
            1
        );
        assert_eq!(
            adapter.next_due_partition().await.expect("idle claim"),
            None
        );
        assert_eq!(
            adapter
                .compact_partition(rustok_api::StorageScope::try_from(tenant_id).unwrap())
                .await
                .expect("repeat"),
            0
        );

        let remaining = blog_comment_projection_delivery::Entity::find()
            .all(&db)
            .await
            .expect("remaining deliveries");
        assert_eq!(remaining.len(), 2);
        assert!(remaining.iter().any(|row| row.event_id == foreign_frontier));
        assert!(
            remaining
                .iter()
                .all(|row| { row.event_id == frontier_id || row.event_id == foreign_frontier })
        );
        let frontier = remaining
            .iter()
            .find(|row| row.event_id == frontier_id)
            .expect("latest delivery must survive");
        assert_eq!(frontier.projection_revision, frontier_revision);
        assert_eq!(frontier.delta, 1);
    }
}
