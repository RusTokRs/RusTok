//! Blog-owned module work adapters for the host scheduler.
//!
//! Blog publishes four durable queues to the generic platform scheduler instead of
//! running module-local timers. The scheduler owns the poll loop and the deployment
//! stop signal; each adapter here owns discovery (a read-only hint) and hands the
//! authoritative work to an owner command:
//!
//! - `blog_scheduled_publish` drains drafts whose `scheduled_at` has passed through
//!   [`crate::PostService::publish_scheduled_posts`], where the post version CAS
//!   decides which concurrent writer publishes a post;
//! - `blog_preview_token_cleanup` removes expired preview tokens of one tenant;
//! - `blog_route_reconciliation` removes Blog routes whose target post no longer
//!   exists, which is the safety net for a missed `TargetDeleted` delivery;
//! - `blog_comment_projection_retention` compacts exact-event receipts while
//!   preserving the highest per-post projection generation. Event IDs are
//!   identities only and never define the projection's causal frontier.
//!
//! Every queue is tenant-scoped, like every other platform work item: one tenant's
//! backlog cannot starve another tenant. Scheduled publishing persists both
//! tenant rotation and per-tenant continuation; other retention queues rotate locally.

use std::sync::Arc;

use async_trait::async_trait;
use rustok_api::{
    ModuleWorkError, ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome, ModuleWorkSource,
};
use rustok_core::events::TransactionalEventBus;
use rustok_runtime::{HostRuntimeContext, ModuleWorkRegistration, ModuleWorkScheduler};
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    QueryTrait, TransactionTrait,
    sea_query::{Expr, ExprTrait},
};
use uuid::Uuid;

use crate::entities::{blog_post, blog_post_route, blog_preview_token};
use crate::services::post::SharedScheduledPublishAdmission;
use crate::services::preview_token::{MAX_PREVIEW_TOKEN_CLEANUP_BATCH, PreviewTokenService};
use crate::services::{
    BLOG_POST_TARGET_TYPE, BlogPostRouteOwner, MAX_SCHEDULED_PUBLISH_BATCH, PostService,
};

mod publish_cursor;
use publish_cursor::{PublishCursorStore, due_posts};

/// Stable scheduler identity for Blog scheduled publishing.
pub const BLOG_SCHEDULED_PUBLISH_WORKER: &str = "blog_scheduled_publish";
/// Stable scheduler identity for Blog preview-token retention.
pub const BLOG_PREVIEW_TOKEN_CLEANUP_WORKER: &str = "blog_preview_token_cleanup";
/// Stable scheduler identity for stale Blog route reconciliation.
pub const BLOG_ROUTE_RECONCILIATION_WORKER: &str = "blog_route_reconciliation";
/// Deliveries processed before this window carry no replay information the
/// projection still consults (see the retention worker's safety argument).
/// Upper bound of stale route rows one reconciliation iteration scans.
///
/// The scan bound is separate from the removal bound: one scanned row points at
/// a target that can own more routes than the removal budget allows.
const ROUTE_RECONCILIATION_SCAN: u64 = 200;

/// Builds the tenant-scoped envelope the scheduler claims and hands back.
fn tenant_scoped_work_item(worker_slug: &str, tenant_id: Uuid) -> ModuleWorkItem {
    ModuleWorkItem {
        id: tenant_id,
        tenant_id,
        worker_slug: worker_slug.to_string(),
        // This envelope carries no exclusive lease: claim discovers work
        // without reserving it, the token is not persisted anywhere, and two
        // scheduler instances may legitimately receive the same tenant at
        // the same time. Every handler is therefore required to be safe
        // under concurrent duplicate execution — scheduled publishing relies
        // on the post version CAS, token cleanup deletes by an expiry
        // predicate, and route reconciliation re-checks target existence
        // inside its transaction — so a duplicate execution is wasted work,
        // never a duplicate effect.
        lease_token: Uuid::new_v4().to_string(),
        payload: serde_json::json!({ "tenant_id": tenant_id }),
    }
}

/// Reads and validates the tenant carried by an envelope of `expected_slug`.
fn work_item_tenant(item: &ModuleWorkItem, expected_slug: &str) -> Result<Uuid, ModuleWorkError> {
    if item.worker_slug != expected_slug {
        return Err(ModuleWorkError::Handler(format!(
            "blog scheduled work item belongs to worker `{}` but `{expected_slug}` was executed",
            item.worker_slug
        )));
    }
    let value = item
        .payload
        .get("tenant_id")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| ModuleWorkError::Handler("blog work item has no tenant_id".to_string()))?;
    let tenant_id = Uuid::parse_str(value)
        .map_err(|_| ModuleWorkError::Handler("blog work item tenant_id is invalid".to_string()))?;
    if tenant_id.is_nil() || tenant_id != item.id || tenant_id != item.tenant_id {
        return Err(ModuleWorkError::Handler(
            "blog work item identity mismatch".to_string(),
        ));
    }
    Ok(tenant_id)
}

/// Blog-owned bridge between scheduled drafts and the generic scheduler.
///
/// Each claim serves one tenant. The first claim selects the oldest due schedule;
/// subsequent claims rotate over due tenant ids, so a tenant with an
/// unpublishable draft does not monopolize every later worker iteration.
#[derive(Clone)]
pub struct BlogScheduledPublishWorkAdapter {
    database: DatabaseConnection,
    events: TransactionalEventBus,
    admission: SharedScheduledPublishAdmission,
    cursors: PublishCursorStore,
}

impl BlogScheduledPublishWorkAdapter {
    pub fn new(
        database: DatabaseConnection,
        events: TransactionalEventBus,
        admission: SharedScheduledPublishAdmission,
    ) -> Self {
        Self {
            cursors: PublishCursorStore::new(database.clone()),
            database,
            events,
            admission,
        }
    }

    /// Publishes this worker through the generic scheduler. The host only composes
    /// this method; it never receives Blog tables or Blog task types.
    pub async fn register_with(
        self,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        let adapter = Arc::new(self);
        scheduler.register(adapter.clone(), adapter).await
    }

    /// Rotate tenants using a shared durable fairness position, not a work lease.
    async fn next_due_tenant(&self) -> Result<Option<Uuid>, ModuleWorkError> {
        let now = chrono::Utc::now().fixed_offset();
        self.cursors.prune_idle(now).await?;
        // A losing replica must discover again from the winning position.
        // Bound retries under sustained contention; the host can poll again.
        for _ in 0..8 {
            let snapshot = self.cursors.load(Uuid::nil()).await?;
            let next = if let Some(last_tenant) = snapshot.position_id {
                let higher = due_posts(now)
                    .filter(blog_post::Column::TenantId.gt(last_tenant))
                    .order_by_asc(blog_post::Column::TenantId)
                    .one(&self.database)
                    .await
                    .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
                match higher {
                    Some(post) => Some(post.tenant_id),
                    None => due_posts(now)
                        .order_by_asc(blog_post::Column::TenantId)
                        .one(&self.database)
                        .await
                        .map(|post| post.map(|post| post.tenant_id))
                        .map_err(|error| ModuleWorkError::Source(error.to_string()))?,
                }
            } else {
                due_posts(now)
                    .order_by_asc(blog_post::Column::ScheduledAt)
                    .order_by_asc(blog_post::Column::Id)
                    .one(&self.database)
                    .await
                    .map(|post| post.map(|post| post.tenant_id))
                    .map_err(|error| ModuleWorkError::Source(error.to_string()))?
            };
            let Some(tenant_id) = next else {
                return Ok(None);
            };
            if tenant_id.is_nil() {
                return Err(ModuleWorkError::Source(
                    "Due Blog post has a nil tenant".into(),
                ));
            }
            if self
                .cursors
                .advance(&snapshot, None, Some(tenant_id))
                .await?
            {
                return Ok(Some(tenant_id));
            }
        }
        Err(ModuleWorkError::Source(
            "Scheduled Blog tenant cursor contention; retry discovery".into(),
        ))
    }
}

pub struct BlogScheduledPublishWorkRegistration;

#[async_trait]
impl ModuleWorkRegistration for BlogScheduledPublishWorkRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        let events = host.shared_get::<TransactionalEventBus>().ok_or_else(|| {
            ModuleWorkError::Handler(
                "blog scheduled publishing requires the host transactional event bus".to_string(),
            )
        })?;
        let admission = host
            .shared_get::<SharedScheduledPublishAdmission>()
            .ok_or_else(|| {
                ModuleWorkError::Handler(
                    "blog scheduled publishing requires transaction admission".to_string(),
                )
            })?;
        BlogScheduledPublishWorkAdapter::new(host.db_clone(), events, admission)
            .register_with(scheduler)
            .await
    }
}

#[async_trait]
impl ModuleWorkSource for BlogScheduledPublishWorkAdapter {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError> {
        if worker_slug != BLOG_SCHEDULED_PUBLISH_WORKER {
            return Ok(None);
        }
        Ok(self
            .next_due_tenant()
            .await?
            .map(|tenant_id| tenant_scoped_work_item(BLOG_SCHEDULED_PUBLISH_WORKER, tenant_id)))
    }

    async fn complete(
        &self,
        _item: &ModuleWorkItem,
        _outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError> {
        // The published post row is the durable completion state. The handler
        // has already attempted its separate fairness checkpoint; completion
        // must never overwrite it.
        Ok(())
    }
}

#[async_trait]
impl ModuleWorkHandler for BlogScheduledPublishWorkAdapter {
    fn worker_slug(&self) -> &'static str {
        BLOG_SCHEDULED_PUBLISH_WORKER
    }

    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        let tenant_id = work_item_tenant(&item, BLOG_SCHEDULED_PUBLISH_WORKER)?;
        let service = PostService::new(self.database.clone(), self.events.clone())
            .with_scheduled_publish_admission(self.admission.clone());
        let snapshot = self.cursors.load(tenant_id).await?;
        let after = snapshot.position_at.zip(snapshot.position_id);
        let (report, next) = service
            .publish_scheduled_posts_after(tenant_id, MAX_SCHEDULED_PUBLISH_BATCH, after)
            .await
            .map_err(|error| ModuleWorkError::Handler(error.to_string()))?;
        if !report.published_ids.is_empty() {
            tracing::info!(
                tenant_id = %tenant_id,
                published = report.published_ids.len(),
                "Blog scheduled publishing published due drafts"
            );
        }
        // Post effects are already committed independently. A lost checkpoint
        // CAS must never overwrite a newer pass or acknowledge a failed one.
        let checkpoint_saved = self
            .cursors
            .finish(&snapshot, next)
            .await
            .map_err(|error| {
                ModuleWorkError::Handler(format!(
                    "Scheduled Blog checkpoint failed after {} confirmed publications: {error}",
                    report.published_ids.len(),
                ))
            })?;
        if report.needs_retry() || !checkpoint_saved {
            if let Some(error) = &report.interruption {
                tracing::error!(
                    tenant_id = %tenant_id,
                    error = %error,
                    "Scheduled Blog publication pass interrupted"
                );
            }
            return Ok(ModuleWorkOutcome::Retryable {
                message: format!(
                    "Scheduled Blog publication: {} committed, {} unconfirmed attempts, interrupted={}, checkpoint_conflict={}",
                    report.published_ids.len(),
                    report.unconfirmed_attempts,
                    report.interruption.is_some(),
                    !checkpoint_saved,
                ),
            });
        }
        Ok(ModuleWorkOutcome::Completed)
    }
}

/// Blog-owned retention worker for `blog_preview_tokens`.
///
/// Expired tokens have no consumer, so they are pure storage growth. Deleting a post
/// already removes its tokens through the foreign key cascade; this worker bounds the
/// purely time-based residue.
///
/// Discovery uses the same rotating tenant cursor as the scheduled-publish
/// adapter: without rotation, a tenant whose delete keeps failing (or whose
/// backlog is simply very large) would be re-claimed every iteration — the
/// earliest-expired-token query returns that tenant again — and every other
/// tenant's cleanup would starve behind it.
#[derive(Clone)]
pub struct BlogPreviewTokenCleanupWorkAdapter {
    database: DatabaseConnection,
    events: TransactionalEventBus,
    // Fairness hint only: the expiry predicate remains the durable source of
    // work. Another host can claim the same tenant concurrently; the delete
    // re-checks expiry, so a duplicate claim is wasted work, never a double
    // effect.
    last_claimed_tenant: Arc<tokio::sync::Mutex<Option<Uuid>>>,
}

impl BlogPreviewTokenCleanupWorkAdapter {
    pub fn new(database: DatabaseConnection, events: TransactionalEventBus) -> Self {
        Self {
            database,
            events,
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

    /// Rotate tenants with expired tokens instead of re-claiming the earliest
    /// expired token's tenant forever. An instance restart simply begins a new
    /// fair cycle.
    async fn next_due_tenant(&self) -> Result<Option<Uuid>, ModuleWorkError> {
        // An async mutex is held over discovery to prevent concurrent local
        // claims from advancing the fairness cursor based on the same state.
        let mut last = self.last_claimed_tenant.lock().await;
        let now = chrono::Utc::now().fixed_offset();
        let expired_tokens = || {
            blog_preview_token::Entity::find()
                .filter(blog_preview_token::Column::TenantId.is_not_null())
                .filter(blog_preview_token::Column::ExpiresAt.lte(now))
        };

        let next = if let Some(last_tenant) = *last {
            let higher = expired_tokens()
                .filter(blog_preview_token::Column::TenantId.gt(last_tenant))
                .order_by_asc(blog_preview_token::Column::TenantId)
                .one(&self.database)
                .await
                .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
            match higher {
                Some(token) => Some(token.tenant_id),
                None => expired_tokens()
                    .order_by_asc(blog_preview_token::Column::TenantId)
                    .one(&self.database)
                    .await
                    .map(|token| token.map(|token| token.tenant_id))
                    .map_err(|error| ModuleWorkError::Source(error.to_string()))?,
            }
        } else {
            expired_tokens()
                .order_by_asc(blog_preview_token::Column::ExpiresAt)
                .one(&self.database)
                .await
                .map(|token| token.map(|token| token.tenant_id))
                .map_err(|error| ModuleWorkError::Source(error.to_string()))?
        };

        if let Some(tenant_id) = next {
            *last = Some(tenant_id);
        }
        Ok(next)
    }
}

pub struct BlogPreviewTokenCleanupWorkRegistration;

#[async_trait]
impl ModuleWorkRegistration for BlogPreviewTokenCleanupWorkRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        let events = host.shared_get::<TransactionalEventBus>().ok_or_else(|| {
            ModuleWorkError::Handler(
                "blog preview token cleanup requires the host transactional event bus".to_string(),
            )
        })?;
        BlogPreviewTokenCleanupWorkAdapter::new(host.db_clone(), events)
            .register_with(scheduler)
            .await
    }
}

#[async_trait]
impl ModuleWorkSource for BlogPreviewTokenCleanupWorkAdapter {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError> {
        if worker_slug != BLOG_PREVIEW_TOKEN_CLEANUP_WORKER {
            return Ok(None);
        }
        Ok(self
            .next_due_tenant()
            .await?
            .map(|tenant_id| tenant_scoped_work_item(BLOG_PREVIEW_TOKEN_CLEANUP_WORKER, tenant_id)))
    }

    async fn complete(
        &self,
        _item: &ModuleWorkItem,
        _outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError> {
        // The token rows are the durable state: a deleted token is no longer
        // expired-but-present, so there is no second state to record here.
        Ok(())
    }
}

#[async_trait]
impl ModuleWorkHandler for BlogPreviewTokenCleanupWorkAdapter {
    fn worker_slug(&self) -> &'static str {
        BLOG_PREVIEW_TOKEN_CLEANUP_WORKER
    }

    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        let tenant_id = work_item_tenant(&item, BLOG_PREVIEW_TOKEN_CLEANUP_WORKER)?;
        let service = PreviewTokenService::new(self.database.clone(), self.events.clone());
        let deleted = service
            .cleanup_expired(tenant_id, MAX_PREVIEW_TOKEN_CLEANUP_BATCH)
            .await
            .map_err(|error| ModuleWorkError::Handler(error.to_string()))?;

        if deleted > 0 {
            tracing::info!(
                tenant_id = %tenant_id,
                deleted,
                "Blog preview token cleanup removed expired tokens"
            );
        }
        Ok(ModuleWorkOutcome::Completed)
    }
}

/// Blog-owned reconciliation of routes whose target post no longer exists.
///
/// Such a route is normally removed by the delete transaction, and a deletion that
/// happened elsewhere is reported through `TargetDeleted`. Reconciliation is the
/// safety net for a missed delivery: it finds routes whose target post is absent,
/// removes them, and reports the purged routes through `UrlAliasPurged`, so a stale
/// redirect cannot survive indefinitely.
#[derive(Clone)]
pub struct BlogRouteReconciliationWorkAdapter {
    database: DatabaseConnection,
    events: TransactionalEventBus,
    // Fairness hint only, like the scheduled-publish cursor: the dangling-route
    // predicate remains the durable source of truth, and a pinned (always
    // failing) tenant must not starve the reconciliation of every other tenant.
    last_claimed_tenant: Arc<tokio::sync::Mutex<Option<Uuid>>>,
}

impl BlogRouteReconciliationWorkAdapter {
    pub fn new(database: DatabaseConnection, events: TransactionalEventBus) -> Self {
        Self {
            database,
            events,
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

    /// Rotate over tenants that own dangling routes. The first claim serves the
    /// tenant with the first stale route; later claims advance by tenant id so
    /// the same failing tenant is not re-claimed on every iteration.
    async fn next_due_tenant(&self) -> Result<Option<Uuid>, ModuleWorkError> {
        // An async mutex is held over discovery to prevent concurrent local
        // claims from advancing the fairness cursor based on the same state.
        let mut last = self.last_claimed_tenant.lock().await;
        let dangling_routes = || {
            blog_post_route::Entity::find()
                .filter(blog_post_route::Column::TenantId.is_not_null())
                .filter(dangling_route_condition())
        };

        let next = if let Some(last_tenant) = *last {
            let higher = dangling_routes()
                .filter(blog_post_route::Column::TenantId.gt(last_tenant))
                .order_by_asc(blog_post_route::Column::TenantId)
                .one(&self.database)
                .await
                .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
            match higher {
                Some(route) => Some(route.tenant_id),
                None => dangling_routes()
                    .order_by_asc(blog_post_route::Column::TenantId)
                    .one(&self.database)
                    .await
                    .map(|route| route.map(|route| route.tenant_id))
                    .map_err(|error| ModuleWorkError::Source(error.to_string()))?,
            }
        } else {
            dangling_routes()
                .order_by_asc(blog_post_route::Column::TenantId)
                .order_by_asc(blog_post_route::Column::SourceRoute)
                .one(&self.database)
                .await
                .map(|route| route.map(|route| route.tenant_id))
                .map_err(|error| ModuleWorkError::Source(error.to_string()))?
        };

        if let Some(tenant_id) = next {
            *last = Some(tenant_id);
        }
        Ok(next)
    }

    async fn reconcile_tenant(&self, tenant_id: Uuid) -> Result<u64, ModuleWorkError> {
        let stale = blog_post_route::Entity::find()
            .filter(blog_post_route::Column::TenantId.eq(tenant_id))
            .filter(dangling_route_condition())
            .order_by_asc(blog_post_route::Column::SourceRoute)
            .limit(ROUTE_RECONCILIATION_SCAN)
            .all(&self.database)
            .await
            .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
        if stale.is_empty() {
            return Ok(0);
        }

        let txn = self
            .database
            .begin()
            .await
            .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
        let owner = BlogPostRouteOwner::new(self.events.clone());
        let mut removed = 0u64;
        for route in stale {
            // The iteration removes at most ROUTE_RECONCILIATION_SCAN routes, no
            // matter how many routes one target owns. The remaining routes of a
            // target are removed by the next iteration.
            if removed >= ROUTE_RECONCILIATION_SCAN {
                break;
            }
            let budget = ROUTE_RECONCILIATION_SCAN - removed;
            removed += owner
                .remove_target_routes_up_to_in_tx(&txn, tenant_id, None, route.target_id, budget)
                .await
                .map_err(|error| ModuleWorkError::Handler(error.to_string()))?;
        }
        txn.commit()
            .await
            .map_err(|error| ModuleWorkError::Source(error.to_string()))?;
        Ok(removed)
    }
}

pub struct BlogRouteReconciliationWorkRegistration;

#[async_trait]
impl ModuleWorkRegistration for BlogRouteReconciliationWorkRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        let events = host.shared_get::<TransactionalEventBus>().ok_or_else(|| {
            ModuleWorkError::Handler(
                "blog route reconciliation requires the host transactional event bus".to_string(),
            )
        })?;
        BlogRouteReconciliationWorkAdapter::new(host.db_clone(), events)
            .register_with(scheduler)
            .await
    }
}

#[async_trait]
impl ModuleWorkSource for BlogRouteReconciliationWorkAdapter {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError> {
        if worker_slug != BLOG_ROUTE_RECONCILIATION_WORKER {
            return Ok(None);
        }
        Ok(self
            .next_due_tenant()
            .await?
            .map(|tenant_id| tenant_scoped_work_item(BLOG_ROUTE_RECONCILIATION_WORKER, tenant_id)))
    }

    async fn complete(
        &self,
        _item: &ModuleWorkItem,
        _outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError> {
        // The route rows are the durable state: a purged route is no longer stale.
        Ok(())
    }
}

#[async_trait]
impl ModuleWorkHandler for BlogRouteReconciliationWorkAdapter {
    fn worker_slug(&self) -> &'static str {
        BLOG_ROUTE_RECONCILIATION_WORKER
    }

    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        let tenant_id = work_item_tenant(&item, BLOG_ROUTE_RECONCILIATION_WORKER)?;
        let removed = self.reconcile_tenant(tenant_id).await?;
        if removed > 0 {
            tracing::info!(
                tenant_id = %tenant_id,
                removed,
                "Blog route reconciliation removed stale routes"
            );
        }
        Ok(ModuleWorkOutcome::Completed)
    }
}

/// A route of a `blog_post` target whose post is absent in the same tenant.
///
/// The correlated subquery mirrors what the owner checks on read, so discovery and
/// the authoritative predicate agree.
fn dangling_route_condition() -> Condition {
    // Correlated subquery: the posts of the route's own tenant.
    let tenant_post_ids = blog_post::Entity::find()
        .select_only()
        .column(blog_post::Column::Id)
        .filter(
            Expr::col((blog_post::Entity, blog_post::Column::Id)).eq(Expr::col((
                blog_post_route::Entity,
                blog_post_route::Column::TargetId,
            ))),
        )
        .filter(
            Expr::col((blog_post::Entity, blog_post::Column::TenantId)).eq(Expr::col((
                blog_post_route::Entity,
                blog_post_route::Column::TenantId,
            ))),
        )
        .into_query();

    Condition::all()
        .add(blog_post_route::Column::TargetKind.eq(BLOG_POST_TARGET_TYPE))
        .add(
            Expr::col((blog_post_route::Entity, blog_post_route::Column::TargetId))
                .not_in_subquery(tenant_post_ids),
        )
}

mod retention;
pub use retention::BlogCommentProjectionRetentionWorkRegistration;

/// The reconciliation worker is `runtime`-gated with the rest of this module, so these
/// tests run under `cargo test -p rustok-blog --features runtime`.
#[cfg(test)]
mod reconciliation_tests;

#[cfg(test)]
mod scheduled_publish_worker_tests;
