use crate::services::comment::comments_public_read_port_context;
use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortContext};
use rustok_comments_ports::{CommentsThreadPort, ListCommentsFilter};
use rustok_core::Error;
use rustok_core::events::TransactionalEventBus;
use rustok_core::events::{EventEnvelope, EventHandler, HandlerResult};
use rustok_events::DomainEvent;
use sea_orm::{
    ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, TransactionTrait, sea_query::Expr,
};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

use crate::entities::{blog_comment_projection_delivery, blog_post};
use crate::error::{BlogError, BlogResult};
use crate::services::BLOG_POST_TARGET_TYPE;

const COMMENTS_PROJECTION_PORT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_COMMENT_PROJECTION_ATTEMPTS: usize = 5;
/// Maximum posts reconciled by one operator invocation.
pub const MAX_COMMENT_COUNT_RECONCILIATION_BATCH: u32 = 100;

/// Reads the current public total from the Comments owner under a real caller-side
/// deadline. PortContext carries deadline metadata, but in-process providers only
/// validate that metadata and do not enforce elapsed time themselves.
async fn read_authoritative_comment_count(
    comments_thread_port: &dyn CommentsThreadPort,
    context: PortContext,
    post_id: Uuid,
    timeout: Duration,
) -> Result<i32, Error> {
    let (_, owner_total) = tokio::time::timeout(
        timeout,
        comments_thread_port.list_public_comments_for_target(
            context,
            BLOG_POST_TARGET_TYPE.to_string(),
            post_id,
            ListCommentsFilter {
                locale: PLATFORM_FALLBACK_LOCALE.to_string(),
                page: 1,
                per_page: 1,
            },
            Some(PLATFORM_FALLBACK_LOCALE.to_string()),
        ),
    )
    .await
    .map_err(|_| {
        Error::External(format!(
            "Blog comment projection timed out while reading authoritative Comments state for post {post_id}"
        ))
    })?
    .map_err(|error| {
        Error::External(format!(
            "Blog comment projection could not read authoritative Comments state: {}",
            error.message
        ))
    })?;

    authoritative_comment_count(owner_total)
}

/// Stable identity extracted from a Comments lifecycle event. The event is an
/// invalidation signal only: its status and envelope ordering are not state
/// authority. Blog re-reads the current public total from the Comments owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CommentProjectionChange {
    comment_id: Uuid,
    post_id: Uuid,
}

fn comment_projection_change(event: &DomainEvent) -> Option<CommentProjectionChange> {
    match event {
        DomainEvent::CommentCreated {
            comment_id,
            target_type,
            target_id,
            ..
        }
        | DomainEvent::CommentUpdated {
            comment_id,
            target_type,
            target_id,
            ..
        }
        | DomainEvent::CommentStatusChanged {
            comment_id,
            target_type,
            target_id,
            ..
        }
        | DomainEvent::CommentDeleted {
            comment_id,
            target_type,
            target_id,
            ..
        } if target_type == BLOG_POST_TARGET_TYPE => Some(CommentProjectionChange {
            comment_id: *comment_id,
            post_id: *target_id,
        }),
        _ => None,
    }
}

fn authoritative_comment_count(total: u64) -> Result<i32, Error> {
    i32::try_from(total).map_err(|_| {
        Error::Internal("Blog comment projection count exceeds the storage range".into())
    })
}

/// One post whose stored public count differed from the authoritative Comments total.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct BlogCommentCountReconciliationChange {
    pub post_id: Uuid,
    pub previous_count: i32,
    pub authoritative_count: i32,
}

/// Result of one bounded, tenant-scoped comment-count reconciliation page.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct BlogCommentCountReconciliationReport {
    pub scanned: u64,
    pub would_change: u64,
    pub updated: u64,
    pub changes: Vec<BlogCommentCountReconciliationChange>,
    pub next_after_post_id: Option<Uuid>,
}

/// Projects Comments lifecycle invalidations into Blog-owned reply-count state.
///
/// The Comments owner remains authoritative. The handler captures the current
/// per-post projection revision, reads the public total through Comments outside
/// a Blog transaction, then opens a short transaction and locks the tenant-scoped
/// post. A changed revision forces a fresh owner read before the absolute count
/// can be committed. Event IDs are exact-delivery identities, never causal order.
pub struct BlogCommentProjectionHandler {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    comments_thread_port: Option<Arc<dyn CommentsThreadPort>>,
}

impl BlogCommentProjectionHandler {
    /// The host supplies the selected transactional Events writer and the
    /// optional Comments owner port. A missing port is a retryable projection
    /// failure, never an implicit zero count.
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        comments_thread_port: Option<Arc<dyn CommentsThreadPort>>,
    ) -> Self {
        Self {
            db,
            event_bus,
            comments_thread_port,
        }
    }

    /// Reconciles one bounded page of a tenant's persisted public comment counts.
    ///
    /// This is an operator-only maintenance path, not a request-path read. It
    /// uses the Comments owner port once per post, outside Blog transactions,
    /// then applies a per-post revision fence and parent-row lock before writing.
    /// A successful non-dry-run read advances the post's projection generation,
    /// even if the count is unchanged; only changed counts produce reindex events.
    #[tracing::instrument(skip(self), fields(storage = ?storage, limit, dry_run))]
    pub async fn reconcile_comment_counts(
        &self,
        storage: rustok_api::StorageScope,
        after_post_id: Option<Uuid>,
        limit: u32,
        dry_run: bool,
    ) -> BlogResult<BlogCommentCountReconciliationReport> {
        if after_post_id.is_some_and(|id| id.is_nil()) {
            return Err(BlogError::validation("After post ID must not be nil"));
        }
        let comments_thread_port = self
            .comments_thread_port
            .as_deref()
            .ok_or(BlogError::CommentsUnavailable)?;
        let limit = limit.clamp(1, MAX_COMMENT_COUNT_RECONCILIATION_BATCH);
        let mut query = storage
            .rows::<blog_post::Entity>()
            .order_by_asc(blog_post::Column::Id)
            .limit(u64::from(limit));
        if let Some(after_post_id) = after_post_id {
            query = query.filter(blog_post::Column::Id.gt(after_post_id));
        }
        let posts = query.all(&self.db).await?;
        let next_after_post_id = if posts.len() == limit as usize {
            posts.last().map(|post| post.id)
        } else {
            None
        };
        let mut report = BlogCommentCountReconciliationReport {
            scanned: posts.len() as u64,
            next_after_post_id,
            ..BlogCommentCountReconciliationReport::default()
        };

        for post in posts {
            let mut reconciled = false;
            for attempt in 0..MAX_COMMENT_PROJECTION_ATTEMPTS {
                let Some(observed_revision) =
                    read_comment_projection_revision(&self.db, storage, post.id).await?
                else {
                    reconciled = true;
                    break;
                };
                let context = comments_public_read_port_context(
                    storage,
                    PLATFORM_FALLBACK_LOCALE,
                    post.id,
                    COMMENTS_PROJECTION_PORT_TIMEOUT,
                );
                let authoritative_count = read_authoritative_comment_count(
                    comments_thread_port,
                    context,
                    post.id,
                    COMMENTS_PROJECTION_PORT_TIMEOUT,
                )
                .await
                .map_err(BlogError::from)?;

                let txn = self.db.begin().await?;
                let Some(current_post) = blog_post::Entity::find_by_id(post.id)
                    .filter(storage.predicate::<blog_post::Entity>())
                    .lock_exclusive()
                    .one(&txn)
                    .await?
                else {
                    txn.commit().await?;
                    reconciled = true;
                    break;
                };
                let current_revision = current_post.comment_projection_revision;
                if current_revision != observed_revision {
                    txn.rollback().await?;
                    if attempt + 1 == MAX_COMMENT_PROJECTION_ATTEMPTS {
                        return Err(BlogError::conflict(format!(
                            "Blog comment count reconciliation remained contended for post {}",
                            post.id
                        )));
                    }
                    continue;
                }
                if current_post.comment_count < 0 {
                    return Err(BlogError::invariant(format!(
                        "Blog post {} has a negative stored comment count",
                        post.id
                    )));
                }
                let changed = current_post.comment_count != authoritative_count;
                if !dry_run {
                    if persist_comment_projection_in_tx(
                        storage,
                        &txn,
                        &current_post,
                        authoritative_count,
                    )
                    .await
                    .map_err(BlogError::from)?
                    .is_none()
                    {
                        txn.rollback().await?;
                        continue;
                    }
                    if changed {
                        self.event_bus
                            .publish_bound_in_tx(
                                &txn,
                                storage,
                                None,
                                DomainEvent::ReindexRequested {
                                    target_type: "blog".to_string(),
                                    target_id: Some(post.id),
                                },
                            )
                            .await
                            .map_err(BlogError::from)?;
                    }
                }
                if changed {
                    report.would_change += 1;
                    report.changes.push(BlogCommentCountReconciliationChange {
                        post_id: post.id,
                        previous_count: current_post.comment_count,
                        authoritative_count,
                    });
                    if !dry_run {
                        report.updated += 1;
                    }
                }
                txn.commit().await?;
                reconciled = true;
                break;
            }
            if !reconciled {
                return Err(BlogError::conflict(format!(
                    "Blog comment count reconciliation could not settle post {}",
                    post.id
                )));
            }
        }

        Ok(report)
    }

    async fn project(&self, envelope: &EventEnvelope) -> HandlerResult {
        let Some(change) = comment_projection_change(&envelope.event) else {
            return Ok(());
        };

        let storage = envelope
            .storage_scope()
            .map_err(|_| Error::Internal("Invalid event storage binding".into()))?;
        // A missing target is terminal. Check before the owner call so a
        // deleted Blog post does not retry forever when Comments is offline.
        if blog_post::Entity::find_by_id(change.post_id)
            .filter(storage.predicate::<blog_post::Entity>())
            .one(&self.db)
            .await?
            .is_none()
        {
            let txn = self.db.begin().await?;
            blog_comment_projection_delivery::Entity::delete_many()
                .filter(storage.predicate::<blog_comment_projection_delivery::Entity>())
                .filter(blog_comment_projection_delivery::Column::PostId.eq(change.post_id))
                .exec(&txn)
                .await?;
            txn.commit().await?;
            return Ok(());
        }

        // Fast path for exact replays. The in-transaction check below closes
        // the race where two workers receive the same event simultaneously.
        if let Some(delivery) = blog_comment_projection_delivery::Entity::find_by_id(envelope.id)
            .filter(storage.predicate::<blog_comment_projection_delivery::Entity>())
            .one(&self.db)
            .await?
        {
            if delivery.post_id != change.post_id || delivery.comment_id != change.comment_id {
                return Err(Error::Internal(
                    "Blog comment projection event identity belongs to another scope".into(),
                ));
            }
            return Ok(());
        }

        let comments_thread_port = self.comments_thread_port.as_ref().ok_or_else(|| {
            Error::Internal("Blog comment projection requires the Comments owner port".into())
        })?;

        // Read owner state outside a Blog transaction. The per-post projection
        // revision below is an optimistic concurrency token: if another worker
        // commits while this read is in flight, retry with a fresh owner read.
        // This avoids holding a pooled Blog DB connection across a port call.
        for _attempt in 0..MAX_COMMENT_PROJECTION_ATTEMPTS {
            let Some(observed_revision) =
                read_comment_projection_revision(&self.db, storage, change.post_id).await?
            else {
                return Ok(());
            };

            let port_context = comments_public_read_port_context(
                storage,
                PLATFORM_FALLBACK_LOCALE,
                change.post_id,
                COMMENTS_PROJECTION_PORT_TIMEOUT,
            )
            .with_causation_id(envelope.id.to_string());
            let authoritative_count = read_authoritative_comment_count(
                comments_thread_port.as_ref(),
                port_context,
                change.post_id,
                COMMENTS_PROJECTION_PORT_TIMEOUT,
            )
            .await?;

            let txn = self.db.begin().await?;
            let Some(post) = blog_post::Entity::find_by_id(change.post_id)
                .filter(storage.predicate::<blog_post::Entity>())
                .lock_exclusive()
                .one(&txn)
                .await?
            else {
                blog_comment_projection_delivery::Entity::delete_many()
                    .filter(storage.predicate::<blog_comment_projection_delivery::Entity>())
                    .filter(blog_comment_projection_delivery::Column::PostId.eq(change.post_id))
                    .exec(&txn)
                    .await?;
                txn.commit().await?;
                return Ok(());
            };

            if let Some(delivery) =
                blog_comment_projection_delivery::Entity::find_by_id(envelope.id)
                    .filter(storage.predicate::<blog_comment_projection_delivery::Entity>())
                    .one(&txn)
                    .await?
            {
                if delivery.post_id != change.post_id || delivery.comment_id != change.comment_id {
                    return Err(Error::Internal(
                        "Blog comment projection event identity belongs to another scope".into(),
                    ));
                }
                txn.commit().await?;
                return Ok(());
            }

            let current_revision = post.comment_projection_revision;
            if current_revision != observed_revision {
                txn.rollback().await?;
                continue;
            }

            if post.comment_count < 0 {
                return Err(Error::Internal(
                    "Blog comment projection encountered a negative stored count".into(),
                ));
            }
            let applied_delta = authoritative_count
                .checked_sub(post.comment_count)
                .ok_or_else(|| {
                    Error::Internal("Blog comment projection delta is out of range".into())
                })?;
            let Some(next_projection_revision) =
                persist_comment_projection_in_tx(storage, &txn, &post, authoritative_count).await?
            else {
                txn.rollback().await?;
                continue;
            };
            let post_updated = applied_delta != 0;

            storage
                .insert_on::<blog_comment_projection_delivery::Entity>(
                    &txn,
                    [blog_comment_projection_delivery::Model {
                        event_id: envelope.id,
                        comment_id: change.comment_id,
                        post_id: change.post_id,
                        projection_revision: next_projection_revision,
                        delta: applied_delta,
                        processed_at: Utc::now().into(),
                    }],
                )
                .await?;

            if post_updated {
                self.event_bus
                    .publish_bound_in_tx(
                        &txn,
                        storage,
                        envelope.actor_id,
                        DomainEvent::ReindexRequested {
                            target_type: "blog".to_string(),
                            target_id: Some(change.post_id),
                        },
                    )
                    .await?;
            }
            txn.commit().await?;
            return Ok(());
        }

        Err(Error::Internal(format!(
            "Blog comment projection for post {} remained contended after {} attempts",
            change.post_id, MAX_COMMENT_PROJECTION_ATTEMPTS
        )))
    }
}

#[async_trait]
impl EventHandler for BlogCommentProjectionHandler {
    fn name(&self) -> &'static str {
        "blog_comment_projection"
    }

    fn handles(&self, event: &DomainEvent) -> bool {
        comment_projection_change(event).is_some()
    }

    async fn handle(&self, envelope: &EventEnvelope) -> HandlerResult {
        self.project(envelope).await
    }
}

#[cfg(test)]
mod tests;

/// The parent row, not the delivery ledger, owns the durable generation.
/// Retention and reconciliation cannot reset it or fabricate receipt IDs.
pub(super) async fn read_comment_projection_revision(
    db: &DatabaseConnection,
    storage: rustok_api::StorageScope,
    post_id: Uuid,
) -> Result<Option<i64>, sea_orm::DbErr> {
    blog_post::Entity::find_by_id(post_id)
        .filter(storage.predicate::<blog_post::Entity>())
        .select_only()
        .column(blog_post::Column::CommentProjectionRevision)
        .into_tuple::<i64>()
        .one(db)
        .await
}

/// Shared write fence for event invalidations and operator reconciliation.
/// Always advance on an accepted owner read, including a no-op count, to
/// prevent both ABA and a stale read overwriting a newer unchanged count.
async fn persist_comment_projection_in_tx(
    storage: rustok_api::StorageScope,
    txn: &DatabaseTransaction,
    post: &blog_post::Model,
    authoritative_count: i32,
) -> Result<Option<i64>, Error> {
    let next = post
        .comment_projection_revision
        .checked_add(1)
        .ok_or_else(|| {
            Error::Internal(format!(
                "Blog comment projection revision exhausted for post {}",
                post.id
            ))
        })?;
    let result = blog_post::Entity::update_many()
        .col_expr(
            blog_post::Column::CommentCount,
            Expr::value(authoritative_count),
        )
        .col_expr(
            blog_post::Column::CommentProjectionRevision,
            Expr::value(next),
        )
        .filter(blog_post::Column::Id.eq(post.id))
        .filter(storage.predicate::<blog_post::Entity>())
        .filter(blog_post::Column::CommentProjectionRevision.eq(post.comment_projection_revision))
        .filter(blog_post::Column::CommentCount.eq(post.comment_count))
        .exec(txn)
        .await?;
    Ok((result.rows_affected == 1).then_some(next))
}
