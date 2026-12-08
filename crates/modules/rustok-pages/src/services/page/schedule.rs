//! Scheduled page publishing: a Pages-owned job queue around `publish_reviewed`.
//!
//! Scheduling captures the exact reviewed publish command at request time; the bounded
//! sweep replays due commands unchanged as a system actor. See the
//! `2026-10-09-scheduled-page-publishing` decision record for the drift semantics.

use chrono::Utc;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, Condition, ConnectionTrait,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, QueryTrait,
    prelude::DateTimeWithTimeZone,
};
use serde_json::from_value;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::instrument;
use uuid::Uuid;

use rustok_api::{Action, Resource};
use rustok_core::SecurityContext;
use rustok_core::error::{ErrorKind, RichError};

use crate::dto::{
    PagePublishJobState, PagePublishScheduleResponse, PublishPageInput, SchedulePagePublishInput,
};
use crate::entities::page_publish_job;
use crate::error::{PagesError, PagesResult};
use crate::services::rbac::enforce_owned_scope;

use super::PageService;
use super::helpers::{body_revision_timestamp, next_body_revision_timestamp};
use super::reviewed_publish::{
    normalize_expected_body_revisions, normalize_idempotency_key, validate_reviewed_runtime,
};

/// Jobs give up after this many executions and stay `failed`.
pub const MAX_PAGE_PUBLISH_JOB_ATTEMPTS: i32 = 5;

/// Upper bound of job candidates per recovery or publication phase.
pub const MAX_PAGE_PUBLISH_JOBS_PER_SWEEP: u64 = 50;

/// How long a claimed (`executing`) job holds its lease. The lease must exceed
/// the worst-case `publish_reviewed` execution time with a wide margin; a
/// worker that crashes mid-publish leaves the job `executing` until the reaper
/// requeues it after this deadline. Replays are safe: the captured command
/// carries the publish `idempotency_key`.
pub const PAGE_PUBLISH_JOB_LEASE_SECS: i64 = 600;

pub const PAGE_PUBLISH_SCHEDULE_NOT_FOUND: &str = "PAGE_PUBLISH_SCHEDULE_NOT_FOUND";
pub const PAGE_PUBLISH_SCHEDULE_NOT_CANCELABLE: &str = "PAGE_PUBLISH_SCHEDULE_NOT_CANCELABLE";
pub const PAGE_PUBLISH_SCHEDULE_TIME_INVALID: &str = "PAGE_PUBLISH_SCHEDULE_TIME_INVALID";
pub const PAGE_PUBLISH_JOB_LEASE_EXPIRED: &str = "PAGE_PUBLISH_JOB_LEASE_EXPIRED";
const PAGE_PUBLISH_JOB_SUPERSEDED: &str = "PAGE_PUBLISH_JOB_SUPERSEDED";

/// Stable scheduler identity of the Pages scheduled-publish queue.
pub const PAGE_SCHEDULED_PUBLISH_WORKER: &str = "page_scheduled_publish";

/// How often one host executes the queue.
///
/// This is also the cadence of [`PagePublishScheduler`]'s own loop. It bounds work per host,
/// independently of the durable per-job retry deadline.
pub const PAGE_PUBLISH_SWEEP_INTERVAL_SECS: u64 = 30;

/// Minimum time before any worker may retry a job after a handled transient failure.
const PAGE_PUBLISH_RETRY_DELAY: chrono::TimeDelta = chrono::TimeDelta::seconds(30);

/// What one reaper pass did with expired `executing` jobs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PagePublishReapOutcome {
    /// Expired jobs returned to `scheduled` for the next sweep to reclaim.
    pub requeued: u64,
    /// Expired jobs whose attempts were exhausted: terminal `failed`.
    pub failed: u64,
    /// Expired jobs superseded by a newer `scheduled` job for the same page:
    /// terminal `canceled`, the newer schedule wins.
    pub superseded: u64,
}

/// What one due-sweep (reap + claim + execute) accomplished.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PagePublishSweepOutcome {
    /// Jobs that reached `published` in this sweep.
    pub published: u64,
    /// Reaper output for expired `executing` jobs found before claiming.
    pub reaped: PagePublishReapOutcome,
}

fn schedule_time_invalid(message: impl Into<String>) -> PagesError {
    PagesError::Rich(Box::new(
        RichError::new(ErrorKind::Validation, message.into())
            .with_user_message("Choose a publication time in the future.")
            .with_error_code(PAGE_PUBLISH_SCHEDULE_TIME_INVALID),
    ))
}

fn schedule_not_found(page_id: Uuid) -> PagesError {
    PagesError::Rich(Box::new(
        RichError::new(
            ErrorKind::NotFound,
            format!("Page `{page_id}` has no publish schedule"),
        )
        .with_error_code(PAGE_PUBLISH_SCHEDULE_NOT_FOUND),
    ))
}

fn schedule_not_cancelable(state: PagePublishJobState) -> PagesError {
    PagesError::Rich(Box::new(
        RichError::new(
            ErrorKind::Conflict,
            format!(
                "Page publish schedule is `{}` and cannot be canceled",
                state.as_str()
            ),
        )
        .with_user_message("Only a pending scheduled publication can be canceled.")
        .with_error_code(PAGE_PUBLISH_SCHEDULE_NOT_CANCELABLE),
    ))
}

fn schedule_response_from_model(model: page_publish_job::Model) -> PagePublishScheduleResponse {
    PagePublishScheduleResponse {
        id: model.id,
        page_id: model.page_id,
        publish_at: model.publish_at.to_string(),
        state: PagePublishJobState::parse(&model.state).unwrap_or(PagePublishJobState::Scheduled),
        attempts: model.attempts,
        last_error_code: model.last_error_code,
        last_error_message: model.last_error_message,
        publish_operation_id: model.publish_operation_id,
        created_by: model.created_by,
        created_at: model.created_at.to_string(),
        updated_at: model.updated_at.to_string(),
    }
}

/// Failures of the replayed publish command that must not be retried: they are the
/// deterministic reviewed-publish contract (drift, validation, authorization).
fn is_transient_publish_failure(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::Database
            | ErrorKind::ExternalService
            | ErrorKind::Internal
            | ErrorKind::RateLimited
            | ErrorKind::Timeout
    )
}

fn publish_failure_signature(error: PagesError) -> (ErrorKind, Option<String>, String) {
    let rich: RichError = error.into();
    let code = rich
        .error_code
        .clone()
        .unwrap_or_else(|| rich.kind.error_code().to_string());
    (rich.kind, Some(code), rich.message)
}

/// Shared readiness predicate for the Pages sweep and host worker discovery.
pub(super) fn due_scheduled_publish_jobs(now: DateTimeWithTimeZone) -> Condition {
    Condition::all()
        .add(page_publish_job::Column::State.eq(PagePublishJobState::Scheduled.as_str()))
        .add(page_publish_job::Column::PublishAt.lte(now))
        .add(
            Condition::any()
                .add(page_publish_job::Column::RetryNotBefore.is_null())
                .add(page_publish_job::Column::RetryNotBefore.lte(now)),
        )
}

impl PageService {
    /// Captures one reviewed publish command for later execution.
    ///
    /// A pending schedule is rewritten in place (one pending job per page); completed jobs
    /// stay as append-only history.
    #[instrument(skip(self, security))]
    pub async fn schedule_publish(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
        input: SchedulePagePublishInput,
    ) -> PagesResult<PagePublishScheduleResponse> {
        let txn = self.begin_page_write_transaction().await?;
        let page = self.find_page_for_update(&txn, tenant_id, page_id).await?;
        enforce_owned_scope(&security, Resource::Pages, Action::Publish, page.author_id)?;
        let publish_at = parse_schedule_time(&input.publish_at)?;
        let command = validate_schedule_command(input.command)?;
        let clock = Utc::now();
        let now = body_revision_timestamp(clock);
        let pending = self.pending_publish_job(&txn, tenant_id, page_id).await?;

        let model = if let Some(existing) = pending {
            let updated_at = next_body_revision_timestamp(clock, Some(&existing.updated_at))?;
            let mut active: page_publish_job::ActiveModel = existing.into();
            active.publish_at = Set(publish_at);
            active.retry_not_before = Set(None);
            active.command = Set(command);
            active.attempts = Set(0);
            active.lease_until = Set(None);
            active.last_error_code = Set(None);
            active.last_error_message = Set(None);
            active.created_by = Set(security.user_id);
            active.updated_at = Set(updated_at);
            active.update(&txn).await?
        } else {
            page_publish_job::ActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(tenant_id),
                page_id: Set(page_id),
                publish_at: Set(publish_at),
                retry_not_before: Set(None),
                state: Set(PagePublishJobState::Scheduled.as_str().to_string()),
                command: Set(command),
                attempts: Set(0),
                lease_until: Set(None),
                last_error_code: Set(None),
                last_error_message: Set(None),
                publish_operation_id: Set(None),
                created_by: Set(security.user_id),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(&txn)
            .await?
        };
        txn.commit().await?;
        Ok(schedule_response_from_model(model))
    }

    /// Cancels the pending schedule of one page.
    ///
    /// Cancellation targets the pending job, not the newest row of any state: a page that was
    /// published, rescheduled and published again holds terminal rows newer than its live
    /// schedule, so reading "the latest job" would report a completed publication as
    /// non-cancelable while a real pending job was still going to fire.
    #[instrument(skip(self, security))]
    pub async fn cancel_scheduled_publish(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
    ) -> PagesResult<PagePublishScheduleResponse> {
        let txn = self.begin_page_write_transaction().await?;
        let page = self.find_page_for_update(&txn, tenant_id, page_id).await?;
        enforce_owned_scope(&security, Resource::Pages, Action::Publish, page.author_id)?;

        // A page has at most one pending job (unique partial index), so this lookup is exact.
        let job = self.pending_publish_job(&txn, tenant_id, page_id).await?;
        let Some(job) = job else {
            // No pending schedule: report what the page's newest job is, or that it never had one.
            return match self.latest_publish_job(&txn, tenant_id, page_id).await? {
                Some(job) => {
                    let state = PagePublishJobState::parse(&job.state)
                        .unwrap_or(PagePublishJobState::Scheduled);
                    Err(schedule_not_cancelable(state))
                }
                None => Err(schedule_not_found(page_id)),
            };
        };

        let updated_at = next_body_revision_timestamp(Utc::now(), Some(&job.updated_at))?;
        let mut active: page_publish_job::ActiveModel = job.into();
        active.state = Set(PagePublishJobState::Canceled.as_str().to_string());
        active.retry_not_before = Set(None);
        active.updated_at = Set(updated_at);
        let model = active.update(&txn).await?;
        txn.commit().await?;
        Ok(schedule_response_from_model(model))
    }

    /// Returns the schedule of one page as the editor should see it: the pending job when there is
    /// one, otherwise the newest job of any state.
    ///
    /// The pending job has to win. A page that published on schedule and was then scheduled again
    /// keeps the earlier terminal row, and "newest row" would report the completed publication
    /// while the live schedule — the thing the editor is asking about — went unread.
    #[instrument(skip(self, security))]
    pub async fn page_publish_schedule(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        page_id: Uuid,
    ) -> PagesResult<Option<PagePublishScheduleResponse>> {
        let page = self.find_page(tenant_id, page_id).await?;
        enforce_owned_scope(&security, Resource::Pages, Action::Read, page.author_id)?;

        if let Some(pending) = self
            .pending_publish_job(&self.db, tenant_id, page_id)
            .await?
        {
            return Ok(Some(schedule_response_from_model(pending)));
        }
        Ok(self
            .latest_publish_job(&self.db, tenant_id, page_id)
            .await?
            .map(schedule_response_from_model))
    }

    /// Executes due jobs now; see [`Self::process_due_publish_jobs_as_of`].
    pub async fn process_due_publish_jobs(&self, limit: u64) -> PagesResult<u64> {
        self.process_due_publish_jobs_as_of(body_revision_timestamp(Utc::now()), limit)
            .await
    }

    /// Reaps expired `executing` jobs, then claims and executes due jobs; see
    /// [`Self::sweep_due_publish_jobs_as_of`].
    pub async fn process_due_publish_jobs_as_of(
        &self,
        now: sea_orm::prelude::DateTimeWithTimeZone,
        limit: u64,
    ) -> PagesResult<u64> {
        self.sweep_due_publish_jobs_as_of(now, limit)
            .await
            .map(|outcome| outcome.published)
    }

    /// Reaps a batch of expired `executing` jobs, then claims and executes a
    /// separate batch of scheduled jobs due at `now`. Each batch independently
    /// considers at most `limit` candidates, clamped to the supported range.
    ///
    /// Candidate discovery is advisory: claim the current row under the page write
    /// lock, and execute only the command from that claim.
    #[instrument(skip(self))]
    pub async fn sweep_due_publish_jobs_as_of(
        &self,
        now: DateTimeWithTimeZone,
        limit: u64,
    ) -> PagesResult<PagePublishSweepOutcome> {
        self.sweep_publish_jobs(None, now, limit).await
    }

    #[cfg(feature = "runtime")]
    pub(super) async fn sweep_tenant_publish_jobs_as_of(
        &self,
        tenant_id: Uuid,
        now: DateTimeWithTimeZone,
        limit: u64,
    ) -> PagesResult<PagePublishSweepOutcome> {
        self.sweep_publish_jobs(Some(tenant_id), now, limit).await
    }

    async fn sweep_publish_jobs(
        &self,
        tenant_id: Option<Uuid>,
        now: DateTimeWithTimeZone,
        limit: u64,
    ) -> PagesResult<PagePublishSweepOutcome> {
        let limit = limit.clamp(1, MAX_PAGE_PUBLISH_JOBS_PER_SWEEP);
        let reaped = self
            .reap_expired_publish_jobs(tenant_id, now, limit)
            .await?;
        let due = page_publish_job::Entity::find()
            .filter(due_scheduled_publish_jobs(now))
            .apply_if(tenant_id, |query, tenant_id| {
                query.filter(page_publish_job::Column::TenantId.eq(tenant_id))
            })
            .order_by_asc(page_publish_job::Column::PublishAt)
            .order_by_asc(page_publish_job::Column::Id)
            .limit(limit)
            .all(&self.db)
            .await?;

        let mut published = 0_u64;
        for candidate in due {
            let Some(job) = self.claim_publish_job(&candidate, now).await? else {
                continue;
            };
            let result = match from_value(job.command.clone()) {
                Ok(command) => self.publish_reviewed_for_job(&job, command).await,
                Err(error) => Err(PagesError::validation(format!(
                    "Stored page publish command for job `{}` is invalid: {error}",
                    job.id
                ))),
            };
            match result {
                Ok(_) => published += 1,
                Err(error) => self.fail_publish_job(&job, error, now).await?,
            }
        }
        Ok(PagePublishSweepOutcome { published, reaped })
    }

    async fn lock_publish_job_page(
        &self,
        job: &page_publish_job::Model,
    ) -> PagesResult<Option<DatabaseTransaction>> {
        let txn = self.begin_page_write_transaction().await?;
        match self
            .find_page_for_update(&txn, job.tenant_id, job.page_id)
            .await
        {
            Ok(_) => Ok(Some(txn)),
            Err(PagesError::PageNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn claim_publish_job(
        &self,
        candidate: &page_publish_job::Model,
        now: DateTimeWithTimeZone,
    ) -> PagesResult<Option<page_publish_job::Model>> {
        let Some(txn) = self.lock_publish_job_page(candidate).await? else {
            return Ok(None);
        };
        let Some(job) = find_publish_job(&txn, candidate).await? else {
            return Ok(None);
        };
        // Repeat readiness under the page lock: discovery may predate another worker's failure.
        if job.state != PagePublishJobState::Scheduled.as_str()
            || job.publish_at > now
            || job.retry_not_before.is_some_and(|deadline| deadline > now)
        {
            return Ok(None);
        }
        let attempt = job.attempts.checked_add(1).ok_or_else(|| {
            PagesError::validation(format!(
                "Page publish job `{}` exhausted its attempt counter",
                job.id
            ))
        })?;
        let claimed_at = Utc::now();
        let lease_until = body_revision_timestamp(
            now.with_timezone(&Utc).max(claimed_at)
                + chrono::Duration::seconds(PAGE_PUBLISH_JOB_LEASE_SECS),
        );
        let updated_at = next_body_revision_timestamp(claimed_at, Some(&job.updated_at))?;
        let mut active: page_publish_job::ActiveModel = job.into();
        active.state = Set(PagePublishJobState::Executing.as_str().to_string());
        active.attempts = Set(attempt);
        active.lease_until = Set(Some(lease_until));
        active.retry_not_before = Set(None);
        active.updated_at = Set(updated_at);
        let claimed = active.update(&txn).await?;
        txn.commit().await?;
        Ok(Some(claimed))
    }

    async fn fail_publish_job(
        &self,
        claim: &page_publish_job::Model,
        error: PagesError,
        sweep_as_of: DateTimeWithTimeZone,
    ) -> PagesResult<()> {
        let Some(txn) = self.lock_publish_job_page(claim).await? else {
            return Ok(());
        };
        let Some(job) = find_publish_job(&txn, claim).await? else {
            return Ok(());
        };
        if !owns_publish_claim(&job, claim) {
            return Ok(());
        }

        let (kind, mut code, mut message) = publish_failure_signature(error);
        let retryable = is_transient_publish_failure(kind)
            || code.as_deref() == Some(PAGE_PUBLISH_JOB_LEASE_EXPIRED);
        let state = if !retryable || job.attempts >= MAX_PAGE_PUBLISH_JOB_ATTEMPTS {
            PagePublishJobState::Failed
        } else if self
            .pending_publish_job(&txn, job.tenant_id, job.page_id)
            .await?
            .is_some()
        {
            code = Some(PAGE_PUBLISH_JOB_SUPERSEDED.to_string());
            message = "A newer pending publication superseded this retry.".to_string();
            PagePublishJobState::Canceled
        } else {
            PagePublishJobState::Scheduled
        };
        let failed_at = Utc::now();
        let retry_not_before = if state == PagePublishJobState::Scheduled {
            let deadline = failed_at
                .max(sweep_as_of.with_timezone(&Utc))
                .checked_add_signed(PAGE_PUBLISH_RETRY_DELAY)
                .ok_or_else(|| PagesError::validation("Page publish retry deadline overflowed"))?;
            Some(body_revision_timestamp(deadline))
        } else {
            None
        };
        let updated_at = next_body_revision_timestamp(failed_at, Some(&job.updated_at))?;
        let mut active: page_publish_job::ActiveModel = job.into();
        active.state = Set(state.as_str().to_string());
        active.lease_until = Set(None);
        active.retry_not_before = Set(retry_not_before);
        active.last_error_code = Set(code);
        active.last_error_message = Set(Some(message));
        active.updated_at = Set(updated_at);
        active.update(&txn).await?;
        txn.commit().await?;
        Ok(())
    }

    /// Returns a batch of expired `executing` jobs to a runnable or terminal
    /// state so a crashed worker cannot strand a publication forever.
    /// Each call considers at most [`MAX_PAGE_PUBLISH_JOBS_PER_SWEEP`] candidates;
    /// later passes handle any remaining backlog.
    ///
    /// - attempts exhausted -> terminal `failed` (operator attention needed);
    /// - a newer `scheduled` job exists for the same page -> terminal
    ///   `canceled`: the newer schedule wins, and requeuing would violate
    ///   `uq_page_publish_jobs_active`;
    /// - otherwise -> back to `scheduled` with the lease cleared; the next
    ///   sweep reclaims it. Replays stay safe: the captured command carries the
    ///   publish `idempotency_key`.
    ///
    /// `lease_until IS NULL` counts as expired — only rows that predate the
    /// lease column (or were edited manually) can be `executing` without one.
    /// Rechecks each claim under the same page write lock used to claim, cancel,
    /// reschedule and finalize jobs.
    #[instrument(skip(self))]
    pub async fn reap_expired_publish_jobs_as_of(
        &self,
        now: DateTimeWithTimeZone,
    ) -> PagesResult<PagePublishReapOutcome> {
        self.reap_expired_publish_jobs(None, now, MAX_PAGE_PUBLISH_JOBS_PER_SWEEP)
            .await
    }

    async fn reap_expired_publish_jobs(
        &self,
        tenant_id: Option<Uuid>,
        now: DateTimeWithTimeZone,
        limit: u64,
    ) -> PagesResult<PagePublishReapOutcome> {
        let expired = Condition::any()
            .add(page_publish_job::Column::LeaseUntil.lte(now))
            .add(page_publish_job::Column::LeaseUntil.is_null());

        let stranded = page_publish_job::Entity::find()
            .filter(page_publish_job::Column::State.eq(PagePublishJobState::Executing.as_str()))
            .filter(expired)
            .apply_if(tenant_id, |query, tenant_id| {
                query.filter(page_publish_job::Column::TenantId.eq(tenant_id))
            })
            .order_by_asc(page_publish_job::Column::PublishAt)
            .order_by_asc(page_publish_job::Column::Id)
            .limit(limit)
            .all(&self.db)
            .await?;

        let mut outcome = PagePublishReapOutcome::default();
        for candidate in stranded {
            let Some(txn) = self.lock_publish_job_page(&candidate).await? else {
                continue;
            };
            let Some(job) = find_publish_job(&txn, &candidate).await? else {
                continue;
            };
            if !owns_publish_claim(&job, &candidate)
                || job.lease_until.is_some_and(|deadline| deadline > now)
            {
                continue;
            }
            let superseded_by_newer_schedule = self
                .pending_publish_job(&txn, job.tenant_id, job.page_id)
                .await?
                .is_some();
            let next_state = if job.attempts >= MAX_PAGE_PUBLISH_JOB_ATTEMPTS {
                PagePublishJobState::Failed
            } else if superseded_by_newer_schedule {
                PagePublishJobState::Canceled
            } else {
                PagePublishJobState::Scheduled
            };
            let message = format!(
                "Publish job `{}` was left `executing` past its lease by a worker that \
                 never reported an outcome; the reaper moved it to `{}`.",
                job.id,
                next_state.as_str(),
            );
            let updated_at = next_body_revision_timestamp(Utc::now(), Some(&job.updated_at))?;
            let mut active: page_publish_job::ActiveModel = job.into();
            active.state = Set(next_state.as_str().to_string());
            active.lease_until = Set(None);
            active.last_error_code = Set(Some(PAGE_PUBLISH_JOB_LEASE_EXPIRED.to_string()));
            active.last_error_message = Set(Some(message));
            active.updated_at = Set(updated_at);
            active.update(&txn).await?;
            txn.commit().await?;
            match next_state {
                PagePublishJobState::Failed => outcome.failed += 1,
                PagePublishJobState::Canceled => outcome.superseded += 1,
                PagePublishJobState::Scheduled => outcome.requeued += 1,
                PagePublishJobState::Published | PagePublishJobState::Executing => {}
            }
        }
        Ok(outcome)
    }

    /// The page's pending (not yet executed) job; at most one by the unique partial index.
    async fn pending_publish_job<C: ConnectionTrait>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Option<page_publish_job::Model>> {
        Ok(page_publish_job::Entity::find()
            .filter(page_publish_job::Column::TenantId.eq(tenant_id))
            .filter(page_publish_job::Column::PageId.eq(page_id))
            .filter(page_publish_job::Column::State.eq(PagePublishJobState::Scheduled.as_str()))
            .one(conn)
            .await?)
    }

    /// The page's most recently changed job of any state.
    ///
    /// Ordered by `updated_at`: an `executing` row is rewritten by the reaper and a requeued row
    /// returns to `scheduled`, so `created_at` alone would put a stale terminal row first.
    async fn latest_publish_job<C: ConnectionTrait>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        page_id: Uuid,
    ) -> PagesResult<Option<page_publish_job::Model>> {
        Ok(page_publish_job::Entity::find()
            .filter(page_publish_job::Column::TenantId.eq(tenant_id))
            .filter(page_publish_job::Column::PageId.eq(page_id))
            .order_by_desc(page_publish_job::Column::UpdatedAt)
            .order_by_desc(page_publish_job::Column::CreatedAt)
            .order_by_desc(page_publish_job::Column::Id)
            .one(conn)
            .await?)
    }
}

async fn find_publish_job(
    conn: &DatabaseTransaction,
    identity: &page_publish_job::Model,
) -> PagesResult<Option<page_publish_job::Model>> {
    Ok(page_publish_job::Entity::find_by_id(identity.id)
        .filter(page_publish_job::Column::TenantId.eq(identity.tenant_id))
        .filter(page_publish_job::Column::PageId.eq(identity.page_id))
        .one(conn)
        .await?)
}

fn owns_publish_claim(current: &page_publish_job::Model, claim: &page_publish_job::Model) -> bool {
    current.state == PagePublishJobState::Executing.as_str()
        && current.attempts == claim.attempts
        && current.lease_until == claim.lease_until
        && current.updated_at == claim.updated_at
}

pub(super) async fn ensure_publish_job_claim_in_tx(
    txn: &DatabaseTransaction,
    claim: &page_publish_job::Model,
) -> PagesResult<()> {
    let active = find_publish_job(txn, claim).await?.is_some_and(|current| {
        owns_publish_claim(&current, claim)
            && current
                .lease_until
                .is_some_and(|lease| lease > body_revision_timestamp(Utc::now()))
    });
    if !active {
        return Err(PagesError::Rich(Box::new(
            RichError::new(
                ErrorKind::Conflict,
                "Scheduled publication no longer holds its lease",
            )
            .with_error_code(PAGE_PUBLISH_JOB_LEASE_EXPIRED),
        )));
    }
    Ok(())
}

/// Complete the still-locked claim in the same transaction as the publish receipt.
pub(super) async fn complete_publish_job_in_tx(
    txn: &DatabaseTransaction,
    claim: &page_publish_job::Model,
    operation_id: Uuid,
) -> PagesResult<()> {
    let mut active: page_publish_job::ActiveModel = claim.clone().into();
    active.state = Set(PagePublishJobState::Published.as_str().to_string());
    active.lease_until = Set(None);
    active.publish_operation_id = Set(Some(operation_id));
    active.last_error_code = Set(None);
    active.last_error_message = Set(None);
    active.updated_at = Set(next_body_revision_timestamp(
        Utc::now(),
        Some(&claim.updated_at),
    )?);
    active.update(txn).await?;
    Ok(())
}

fn parse_schedule_time(value: &str) -> PagesResult<sea_orm::prelude::DateTimeWithTimeZone> {
    let parsed = chrono::DateTime::parse_from_rfc3339(value.trim()).map_err(|error| {
        schedule_time_invalid(format!("publish_at must be an RFC 3339 timestamp: {error}"))
    })?;
    let publish_at = body_revision_timestamp(parsed.with_timezone(&Utc));
    if publish_at <= body_revision_timestamp(Utc::now()) {
        return Err(schedule_time_invalid(
            "publish_at must be later than the current time",
        ));
    }
    Ok(publish_at)
}

fn validate_schedule_command(command: PublishPageInput) -> PagesResult<serde_json::Value> {
    normalize_idempotency_key(&command.idempotency_key)?;
    normalize_expected_body_revisions(command.expected_body_revisions.clone())?;
    validate_reviewed_runtime(command.runtime.clone())?;
    serde_json::to_value(command).map_err(|error| {
        PagesError::validation(format!("Publish command is not serializable: {error}"))
    })
}

/// Relay-style runner hosts embed next to the outbox relay.
pub struct PagePublishScheduler {
    service: PageService,
    interval: std::time::Duration,
    batch: u64,
    metrics: Arc<PagePublishSchedulerMetrics>,
}

/// In-process sweep counters, mirroring the outbox relay metrics surface.
#[derive(Default)]
struct PagePublishSchedulerMetrics {
    sweeps_total: AtomicU64,
    published_total: AtomicU64,
    requeued_total: AtomicU64,
    reaped_failed_total: AtomicU64,
    superseded_total: AtomicU64,
}

/// Point-in-time view of the scheduler counters.
///
/// `requeued_total` counts crash recoveries (expired leases returned to
/// `scheduled`); `reaped_failed_total` counts stranded publications that
/// exhausted their attempts and need operator attention.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PagePublishSchedulerMetricsSnapshot {
    pub sweeps_total: u64,
    pub published_total: u64,
    pub requeued_total: u64,
    pub reaped_failed_total: u64,
    pub superseded_total: u64,
}

impl PagePublishSchedulerMetrics {
    fn record(&self, outcome: &PagePublishSweepOutcome) {
        self.sweeps_total.fetch_add(1, Ordering::Relaxed);
        self.published_total
            .fetch_add(outcome.published, Ordering::Relaxed);
        self.requeued_total
            .fetch_add(outcome.reaped.requeued, Ordering::Relaxed);
        self.reaped_failed_total
            .fetch_add(outcome.reaped.failed, Ordering::Relaxed);
        self.superseded_total
            .fetch_add(outcome.reaped.superseded, Ordering::Relaxed);
    }

    fn snapshot(&self) -> PagePublishSchedulerMetricsSnapshot {
        PagePublishSchedulerMetricsSnapshot {
            sweeps_total: self.sweeps_total.load(Ordering::Relaxed),
            published_total: self.published_total.load(Ordering::Relaxed),
            requeued_total: self.requeued_total.load(Ordering::Relaxed),
            reaped_failed_total: self.reaped_failed_total.load(Ordering::Relaxed),
            superseded_total: self.superseded_total.load(Ordering::Relaxed),
        }
    }
}

impl PagePublishScheduler {
    pub fn new(service: PageService) -> Self {
        Self {
            service,
            interval: std::time::Duration::from_secs(30),
            batch: MAX_PAGE_PUBLISH_JOBS_PER_SWEEP,
            metrics: Arc::new(PagePublishSchedulerMetrics::default()),
        }
    }

    pub fn with_interval(mut self, interval: std::time::Duration) -> Self {
        self.interval = interval;
        self
    }

    /// Current sweep counters; see [`PagePublishSchedulerMetricsSnapshot`].
    pub fn metrics(&self) -> PagePublishSchedulerMetricsSnapshot {
        self.metrics.snapshot()
    }

    /// Runs sweeps until the process stops.
    pub async fn run(&self) -> PagesResult<()> {
        loop {
            self.process_due_once().await?;
            tokio::time::sleep(self.interval).await;
        }
    }

    /// One bounded sweep (reap expired leases, then claim and execute due jobs).
    pub async fn process_due_once(&self) -> PagesResult<PagePublishSweepOutcome> {
        let outcome = self
            .service
            .sweep_due_publish_jobs_as_of(body_revision_timestamp(Utc::now()), self.batch)
            .await?;
        self.metrics.record(&outcome);
        Ok(outcome)
    }
}
