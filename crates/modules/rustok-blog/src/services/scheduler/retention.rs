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

use super::{tenant_scoped_work_item, work_item_tenant};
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
            Expr::col((newer.clone(), Column::TenantId)).eq(Expr::col((Entity, Column::TenantId))),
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
/// The delivery ledger is an exact-event receipt plus a per-post projection
/// generation. The handler re-reads the authoritative public count from the
/// Comments owner, so replay after the retention window is still idempotent:
/// it converges to the same absolute count. Keep the highest projection
/// revision per tenant/post; retaining one row per comment would grow with
/// comment history and event IDs do not define a causal frontier.
pub struct BlogCommentProjectionRetentionWorkAdapter {
    database: DatabaseConnection,
    // Fairness hint only, like the scheduled-publish cursor: the stale-delivery
    // predicate remains the durable source of truth.
    last_claimed_tenant: Arc<tokio::sync::Mutex<Option<Uuid>>>,
}

impl BlogCommentProjectionRetentionWorkAdapter {
    pub fn new(database: DatabaseConnection) -> Self {
        Self {
            database,
            last_claimed_tenant: Arc::new(tokio::sync::Mutex::new(None)),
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
    async fn next_due_tenant(&self) -> Result<Option<Uuid>, ModuleWorkError> {
        let cutoff = (Utc::now() - Duration::days(COMMENT_PROJECTION_DELIVERY_RETENTION_DAYS))
            .fixed_offset();
        // An async mutex is held over discovery to prevent concurrent local
        // claims from advancing the fairness cursor based on the same state.
        let mut last = self.last_claimed_tenant.lock().await;
        let stale_tenants_query = || {
            compactable_deliveries(cutoff)
                .select_only()
                .column(blog_comment_projection_delivery::Column::TenantId)
                .group_by(blog_comment_projection_delivery::Column::TenantId)
                .order_by_asc(blog_comment_projection_delivery::Column::TenantId)
        };

        let next = if let Some(last_tenant) = *last {
            let higher = stale_tenants_query()
                .filter(blog_comment_projection_delivery::Column::TenantId.gt(last_tenant))
                .into_tuple::<Uuid>()
                .one(&self.database)
                .await
                .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
            match higher {
                Some(tenant_id) => Some(tenant_id),
                None => stale_tenants_query()
                    .into_tuple::<Uuid>()
                    .one(&self.database)
                    .await
                    .map_err(|error| ModuleWorkError::Source(error.to_string()))?,
            }
        } else {
            stale_tenants_query()
                .into_tuple::<Uuid>()
                .one(&self.database)
                .await
                .map_err(|error| ModuleWorkError::Source(error.to_string()))?
        };

        if let Some(tenant_id) = next {
            *last = Some(tenant_id);
        }
        Ok(next)
    }

    /// Compact up to [`COMMENT_PROJECTION_RETENTION_BATCH`] stale ledger rows of one
    /// tenant, always keeping the highest projection revision for each post.
    async fn compact_tenant(&self, tenant_id: Uuid) -> Result<u64, ModuleWorkError> {
        let cutoff = (Utc::now() - Duration::days(COMMENT_PROJECTION_DELIVERY_RETENTION_DAYS))
            .fixed_offset();

        let deletable: Vec<Uuid> = compactable_deliveries(cutoff)
            .filter(blog_comment_projection_delivery::Column::TenantId.eq(tenant_id))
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
            .filter(blog_comment_projection_delivery::Column::TenantId.eq(tenant_id))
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
        Ok(self.next_due_tenant().await?.map(|tenant_id| {
            tenant_scoped_work_item(BLOG_COMMENT_PROJECTION_RETENTION_WORKER, tenant_id)
        }))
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
        let tenant_id = work_item_tenant(&item, BLOG_COMMENT_PROJECTION_RETENTION_WORKER)?;
        let purged = self.compact_tenant(tenant_id).await?;
        if purged > 0 {
            tracing::info!(
                tenant_id = %tenant_id,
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
    use sea_orm::Set;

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
            rows.push(blog_comment_projection_delivery::ActiveModel {
                event_id: Set(Uuid::from_u128(u128::from(index))),
                tenant_id: Set(tenant_id),
                post_id: Set(post_id),
                comment_id: Set(Uuid::new_v4()),
                delta: Set(0),
                projection_revision: Set(index as i64),
                processed_at: Set((now - Duration::days(90)).fixed_offset()),
            });
        }

        let history_count = COMMENT_PROJECTION_RETENTION_BATCH + 1;
        for index in 1..=history_count {
            rows.push(blog_comment_projection_delivery::ActiveModel {
                event_id: Set(Uuid::from_u128(1000 + u128::from(index))),
                tenant_id: Set(tenant_id),
                post_id: Set(post_id),
                comment_id: Set(comment_id),
                delta: Set(0),
                projection_revision: Set((COMMENT_PROJECTION_RETENTION_BATCH + index) as i64),
                processed_at: Set((now - Duration::days(60)).fixed_offset()),
            });
        }

        let frontier_id = Uuid::from_u128(2000);
        let frontier_revision = (COMMENT_PROJECTION_RETENTION_BATCH + history_count + 1) as i64;
        rows.push(blog_comment_projection_delivery::ActiveModel {
            event_id: Set(frontier_id),
            tenant_id: Set(tenant_id),
            post_id: Set(post_id),
            comment_id: Set(comment_id),
            delta: Set(1),
            projection_revision: Set(frontier_revision),
            processed_at: Set(now.fixed_offset()),
        });

        let foreign_frontier = Uuid::from_u128(3000);
        rows.push(blog_comment_projection_delivery::ActiveModel {
            event_id: Set(foreign_frontier),
            tenant_id: Set(other_tenant),
            post_id: Set(other_post),
            comment_id: Set(Uuid::new_v4()),
            delta: Set(0),
            projection_revision: Set(1),
            processed_at: Set((now - Duration::days(90)).fixed_offset()),
        });

        // Keep fixture inserts below SQLite's portable bind-parameter limit.
        while !rows.is_empty() {
            let count = rows.len().min(100);
            blog_comment_projection_delivery::Entity::insert_many(rows.drain(..count))
                .exec(&db)
                .await
                .expect("delivery fixtures must be stored");
        }

        let adapter = BlogCommentProjectionRetentionWorkAdapter::new(db.clone());
        assert_eq!(
            adapter.next_due_tenant().await.expect("claim"),
            Some(tenant_id)
        );
        assert_eq!(
            adapter
                .compact_tenant(tenant_id)
                .await
                .expect("first batch"),
            COMMENT_PROJECTION_RETENTION_BATCH
        );
        assert_eq!(
            adapter.next_due_tenant().await.expect("claim"),
            Some(tenant_id)
        );
        assert_eq!(
            adapter
                .compact_tenant(tenant_id)
                .await
                .expect("second batch"),
            COMMENT_PROJECTION_RETENTION_BATCH
        );
        assert_eq!(
            adapter.next_due_tenant().await.expect("claim"),
            Some(tenant_id)
        );
        assert_eq!(
            adapter.compact_tenant(tenant_id).await.expect("last row"),
            1
        );
        assert_eq!(adapter.next_due_tenant().await.expect("idle claim"), None);
        assert_eq!(adapter.compact_tenant(tenant_id).await.expect("repeat"), 0);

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
