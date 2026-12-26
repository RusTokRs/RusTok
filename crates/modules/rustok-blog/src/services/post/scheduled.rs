//! The scheduler-facing Blog owner command.
//!
//! `blog_scheduled_publish` (`src/services/scheduler.rs`) claims one tenant at a time and
//! calls this command, so the module owns the due-post scan while the host owns the timer
//! and the worker mode. Keeping the command next to its caller's contract is why it lives
//! here rather than with the request-path commands in `commands.rs`: it is operational,
//! never reachable from a transport, and the scheduler passes the system actor itself.

use super::commands::apply_status_transition_in_tx;
use super::*;

/// Host-provided transaction admission for scheduled Blog publication.
/// Implementations must lock current tenant, composition and Modules policy
/// authority on this exact transaction before returning success. No cached or
/// pre-transaction decision may authorize the mutation.
#[async_trait::async_trait]
pub trait ScheduledPublishAdmission: Send + Sync {
    async fn admit(
        &self,
        transaction: &DatabaseTransaction,
        storage: rustok_api::StorageScope,
    ) -> BlogResult<()>;
}

#[derive(Clone)]
pub struct SharedScheduledPublishAdmission(pub Arc<dyn ScheduledPublishAdmission>);

/// Exclusive continuation for one tenant's due-draft scan; never a lease.
pub type ScheduledPublishCursor = (chrono::DateTime<chrono::FixedOffset>, Uuid);

/// Confirmed outcomes of a tenant's scheduled publication pass.
/// An unconfirmed attempt can be a concurrent change or a storage failure;
/// it is not counted as a committed publication.
#[derive(Debug, Default)]
pub struct ScheduledPublishReport {
    pub published_ids: Vec<Uuid>,
    pub unconfirmed_attempts: u64,
    /// A scan or transaction-admission failure stopped this pass. Previously
    /// committed IDs remain authoritative; no caller should lose them.
    pub interruption: Option<BlogError>,
}

impl ScheduledPublishReport {
    pub fn needs_retry(&self) -> bool {
        self.unconfirmed_attempts > 0 || self.interruption.is_some()
    }
}

impl PostService {
    /// Attempt at most `limit` due drafts for one tenant, including failures.
    /// Starts at the beginning; callers that retain a continuation use
    /// `publish_scheduled_posts_after` to rotate past failed drafts.
    pub async fn publish_scheduled_posts(
        &self,
        storage: rustok_api::StorageScope,
        limit: u32,
    ) -> BlogResult<ScheduledPublishReport> {
        self.publish_scheduled_posts_after(storage, limit, None)
            .await
            .map(|(report, _)| report)
    }

    /// The cursor is a fairness hint, not an acknowledgement or a lease.
    /// On exhaustion return to the start on the next pass; on interruption
    /// resume after the last attempted candidate, not the last fetched one.
    #[instrument(skip(self, after), fields(storage = ?storage, limit))]
    pub async fn publish_scheduled_posts_after(
        &self,
        storage: rustok_api::StorageScope,
        limit: u32,
        after: Option<ScheduledPublishCursor>,
    ) -> BlogResult<(ScheduledPublishReport, Option<ScheduledPublishCursor>)> {
        if after.is_some_and(|(_, id)| id.is_nil()) {
            return Err(BlogError::validation(
                "Scheduled publication cursor ID must not be nil",
            ));
        }
        let limit = limit.clamp(1, MAX_SCHEDULED_PUBLISH_BATCH);
        let now = chrono::Utc::now();
        let mut report = ScheduledPublishReport::default();
        let mut last_attempted = after;
        let mut select = storage
            .rows::<blog_post::Entity>()
            .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Draft)))
            .filter(blog_post::Column::ScheduledAt.is_not_null())
            .filter(blog_post::Column::ScheduledAt.lte(now));

        if let Some((scheduled_at, id)) = after {
            select = select.filter(
                Condition::any()
                    .add(blog_post::Column::ScheduledAt.gt(scheduled_at))
                    .add(
                        Condition::all()
                            .add(blog_post::Column::ScheduledAt.eq(scheduled_at))
                            .add(blog_post::Column::Id.gt(id)),
                    ),
            );
        }

        let due = match select
            .order_by_asc(blog_post::Column::ScheduledAt)
            .order_by_asc(blog_post::Column::Id)
            .limit(u64::from(limit))
            .all(&self.db)
            .await
        {
            Ok(due) => due,
            Err(error) => {
                report.interruption = Some(BlogError::from(error));
                return Ok((report, last_attempted));
            }
        };
        let full_page = due.len() == limit as usize;

        for post in due {
            let Some(scheduled_at) = post.scheduled_at else {
                report.interruption = Some(BlogError::invariant(
                    "Due Blog post has no scheduled_at timestamp",
                ));
                return Ok((report, last_attempted));
            };
            // PostgreSQL must observe a disable committed while waiting for
            // the lifecycle fence, even if the pool default changes.
            use sea_orm::{DbBackend, IsolationLevel};
            let transaction = match self.db.get_database_backend() {
                DbBackend::Postgres => {
                    self.db
                        .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                        .await
                }
                DbBackend::Sqlite => self.db.begin().await,
                _ => {
                    report.interruption = Some(BlogError::invariant(
                        "Unsupported scheduled publication database backend",
                    ));
                    return Ok((report, last_attempted));
                }
            };
            let txn = match transaction {
                Ok(txn) => txn,
                Err(error) => {
                    report.interruption = Some(BlogError::from(error));
                    return Ok((report, last_attempted));
                }
            };
            let admitted = match self.scheduled_publish_admission.as_ref() {
                Some(admission) => admission.0.admit(&txn, storage).await,
                None => Err(BlogError::invariant(
                    "Scheduled Blog publication requires transaction admission",
                )),
            };
            if let Err(error) = admitted {
                report.interruption = Some(match txn.rollback().await {
                    Ok(()) => error,
                    Err(rollback) => BlogError::invariant(format!(
                        "Scheduled Blog admission failed: {error}; rollback failed: {rollback}"
                    )),
                });
                // No attempt was made; retain the preceding cursor and draft.
                return Ok((report, last_attempted));
            }
            last_attempted = Some((scheduled_at, post.id));

            // Same transition as manual publishing, with an additional exact
            // schedule predicate: a stale scan cannot consume a changed intent.
            if let Err(error) = apply_status_transition_in_tx(
                &txn,
                storage,
                post.id,
                post.author_id,
                post.version,
                BlogPostStatus::Draft,
                BlogPostStatus::Published,
                Some(post.published_at.map(Into::into).unwrap_or(now)),
                None,
                Some(scheduled_at),
            )
            .await
            {
                report.unconfirmed_attempts += 1;
                match error {
                    BlogError::Conflict(message) => tracing::warn!(
                        storage = ?storage,
                        post_id = %post.id,
                        error = %message,
                        "Scheduled Blog post changed concurrently; leaving it for retry"
                    ),
                    error => tracing::error!(
                        storage = ?storage,
                        post_id = %post.id,
                        error = %error,
                        "Scheduled Blog post could not be published; leaving it for retry"
                    ),
                }
                drop(txn);
                continue;
            }

            // Status transition and outbox announcement commit atomically.
            if let Err(error) = self
                .event_bus
                .publish_bound_in_tx(
                    &txn,
                    storage,
                    None,
                    DomainEvent::BlogPostPublished {
                        post_id: post.id,
                        author_id: Some(post.author_id),
                    },
                )
                .await
            {
                report.unconfirmed_attempts += 1;
                tracing::error!(
                    storage = ?storage,
                    post_id = %post.id,
                    error = %error,
                    "Scheduled Blog post announcement failed; leaving it for retry"
                );
                drop(txn);
                continue;
            }

            if let Err(error) = txn.commit().await {
                report.unconfirmed_attempts += 1;
                tracing::error!(
                    storage = ?storage,
                    post_id = %post.id,
                    error = %error,
                    "Scheduled Blog post commit failed; leaving it for retry"
                );
                continue;
            }
            report.published_ids.push(post.id);
        }

        Ok((report, if full_page { last_attempted } else { None }))
    }

    /// Count due drafts for one tenant.
    pub async fn count_due_scheduled_posts(
        &self,
        storage: rustok_api::StorageScope,
    ) -> BlogResult<u64> {
        use sea_orm::PaginatorTrait;
        let now = chrono::Utc::now();
        storage
            .rows::<blog_post::Entity>()
            .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Draft)))
            .filter(blog_post::Column::ScheduledAt.is_not_null())
            .filter(blog_post::Column::ScheduledAt.lte(now))
            .count(&self.db)
            .await
            .map_err(BlogError::from)
    }

    /// Ordered discovery for the operator CLI. Each write still checks its binding.
    pub async fn scheduled_post_scopes(&self) -> BlogResult<Vec<rustok_api::StorageScope>> {
        rustok_api::bound_table::work_partitions(
            &self.db,
            blog_post::Entity::find()
                .filter(blog_post::Column::Status.eq(status_to_storage(BlogPostStatus::Draft)))
                .filter(blog_post::Column::ScheduledAt.is_not_null())
                .filter(blog_post::Column::ScheduledAt.lte(chrono::Utc::now())),
        )
        .await
        .map_err(BlogError::from)
    }
}
