use std::sync::Arc;

use async_trait::async_trait;
use chrono::{Duration, Utc};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait,
    sea_query::Expr,
};
use uuid::Uuid;

use crate::{
    NotificationInboxOpenDecision, NotificationInboxOpenRequest, NotificationInboxOpenService,
    NotificationRecipientPolicy, NotificationSourceEventRef, NotificationSourceRegistry,
    NotificationSourceSlug, NotificationTypeKey,
    entities::{delivery_attempt, notification},
    error::{NotificationError, NotificationResult},
    mention_email::enrollment,
    model::{DeliveryStatus, NotificationChannel},
};

const SOURCE: &str = "forum";
const EVENT: &str = "forum.mention.user_added";
pub(crate) const UNKNOWN: &str = "NOTIFICATION_EMAIL_OUTCOME_UNKNOWN";
pub(crate) const REFUSED: &str = "NOTIFICATION_EMAIL_REFUSED";
const SAFE_RETRY: &str = "NOTIFICATION_EMAIL_NOT_ACCEPTED_RETRYABLE";
const EXHAUSTED: &str = "NOTIFICATION_EMAIL_RETRY_EXHAUSTED";
const CANCELLED: &str = "NOTIFICATION_EMAIL_ELIGIBILITY_CHANGED";
const LEASE_SECONDS: i64 = 60;
const MAX_ATTEMPTS: i32 = 5;

/// Exact recipient information resolved by the host's trusted Auth, locale and storefront adapters.
pub struct MentionEmailRecipient {
    pub mailbox: String,
    pub locale: String,
    pub inbox_url: String,
}

pub struct MentionEmailMessage {
    pub tenant_id: Uuid,
    pub delivery_id: Uuid,
    pub recipient: MentionEmailRecipient,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MentionEmailOutcome {
    Accepted,
    /// The channel has affirmative evidence that SMTP did not accept the message.
    RetryableNotAccepted,
    Refused,
    Unknown,
}

#[async_trait]
pub trait MentionEmailChannel: Send + Sync {
    /// The implementation checks current tenant capability and resolves an eligible verified mailbox.
    async fn recipient(
        &self,
        tenant_id: Uuid,
        recipient_id: Uuid,
    ) -> NotificationResult<Option<MentionEmailRecipient>>;

    /// Sends the localized template with a bounded transport deadline.
    /// Only an explicit temporary SMTP refusal or a proven pre-send failure
    /// may return `RetryableNotAccepted`; a lost response is `Unknown`.
    async fn send(&self, message: MentionEmailMessage) -> MentionEmailOutcome;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MentionEmailDispatch {
    Ineligible,
    InFlight,
    RetryScheduled,
    Accepted,
    Refused,
    ReconciliationRequired,
}

/// Owner command for one explicitly selected committed inbox item.
pub struct MentionEmailDelivery {
    db: DatabaseConnection,
    sources: Arc<NotificationSourceRegistry>,
    inbox: NotificationInboxOpenService,
    channel: Arc<dyn MentionEmailChannel>,
}

impl MentionEmailDelivery {
    pub fn new(
        db: DatabaseConnection,
        sources: Arc<NotificationSourceRegistry>,
        policy: Arc<dyn NotificationRecipientPolicy>,
        channel: Arc<dyn MentionEmailChannel>,
    ) -> Self {
        Self {
            inbox: NotificationInboxOpenService::new(db.clone(), sources.clone(), policy),
            db,
            sources,
            channel,
        }
    }

    pub async fn dispatch(
        &self,
        tenant_id: Uuid,
        notification_id: Uuid,
    ) -> NotificationResult<MentionEmailDispatch> {
        let Some(item) = notification::Entity::find_by_id(notification_id)
            .filter(notification::Column::TenantId.eq(tenant_id))
            .filter(notification::Column::SourceSlug.eq(SOURCE))
            .filter(notification::Column::NotificationType.eq(EVENT))
            .one(&self.db)
            .await?
        else {
            return Ok(MentionEmailDispatch::Ineligible);
        };
        let key = format!("forum-mention-email:{notification_id}");
        let existing = self.attempt(tenant_id, &key).await?;
        if let Some(attempt) = existing.as_ref() {
            if !retryable_attempt(attempt)
                || attempt
                    .next_attempt_at
                    .is_none_or(|at| at > Utc::now().fixed_offset())
            {
                return self.existing_outcome(attempt.clone()).await;
            }
        }
        let Some(consent) = enrollment::Entity::find_by_id((tenant_id, item.recipient_id))
            .one(&self.db)
            .await?
        else {
            return self.cancel_retry(existing.as_ref()).await;
        };
        let Some(enrolled_at) = consent.enrolled_at else {
            return self.cancel_retry(existing.as_ref()).await;
        };
        if existing.as_ref().is_some_and(|attempt| {
            attempt.mention_email_enrollment_revision != Some(consent.revision)
        }) {
            return self.cancel_retry(existing.as_ref()).await;
        }
        let source = self
            .sources
            .get_by_str(SOURCE)
            .ok_or(NotificationError::SourceUnavailable)?;
        let reference = NotificationSourceEventRef::new(
            tenant_id,
            item.source_event_id,
            NotificationSourceSlug::new(SOURCE).map_err(|_| NotificationError::InvalidEvent)?,
            NotificationTypeKey::new(EVENT).map_err(|_| NotificationError::InvalidEvent)?,
            u64::try_from(item.source_revision).map_err(|_| NotificationError::InvalidEvent)?,
        )
        .map_err(|_| NotificationError::InvalidEvent)?;
        let occurred_at = match source
            .visible_mention_occurred_at(reference, item.recipient_id)
            .await
        {
            Ok(Some(at)) => at,
            Ok(None)
            | Err(
                crate::NotificationProviderError::InvalidEvent
                | crate::NotificationProviderError::Rejected,
            ) => {
                return self.cancel_retry(existing.as_ref()).await;
            }
            Err(error) => return Err(error.into()),
        };
        if occurred_at <= enrolled_at.timestamp_micros() {
            return self.cancel_retry(existing.as_ref()).await;
        }
        if self
            .inbox
            .authorize_open(NotificationInboxOpenRequest {
                tenant_id,
                recipient_id: item.recipient_id,
                notification_id,
            })
            .await?
            == NotificationInboxOpenDecision::Unavailable
        {
            return self.cancel_retry(existing.as_ref()).await;
        }
        let Some(recipient) = self.channel.recipient(tenant_id, item.recipient_id).await? else {
            return self.cancel_retry(existing.as_ref()).await;
        };

        let delivery_id = existing.as_ref().map_or_else(Uuid::new_v4, |row| row.id);
        let attempt_count = existing.as_ref().map_or(1, |row| row.attempt_count + 1);
        let fence = Uuid::new_v4().to_string();
        let txn = self.db.begin().await?;
        // This conditional write holds the exact consent row through attempt admission.
        let locked = enrollment::Entity::update_many()
            .filter(enrollment::Column::TenantId.eq(tenant_id))
            .filter(enrollment::Column::RecipientId.eq(item.recipient_id))
            .filter(enrollment::Column::Revision.eq(consent.revision))
            .filter(enrollment::Column::EnrolledAt.is_not_null())
            .col_expr(
                enrollment::Column::Revision,
                Expr::col(enrollment::Column::Revision),
            )
            .exec(&txn)
            .await?;
        if locked.rows_affected == 0 {
            txn.rollback().await?;
            return self.cancel_retry(existing.as_ref()).await;
        }
        let now = Utc::now().fixed_offset();
        let expires_at = now + Duration::seconds(LEASE_SECONDS);
        let written = if let Some(previous) = existing.as_ref() {
            use delivery_attempt::Column;
            delivery_attempt::Entity::update_many()
                .filter(Column::TenantId.eq(tenant_id))
                .filter(Column::Id.eq(delivery_id))
                .filter(Column::Status.eq(DeliveryStatus::RetryableError))
                .filter(Column::LastErrorCode.eq(SAFE_RETRY))
                .filter(Column::AttemptCount.eq(previous.attempt_count))
                .filter(Column::MentionEmailEnrollmentRevision.eq(consent.revision))
                .filter(Column::NextAttemptAt.lte(now))
                .set(delivery_attempt::ActiveModel {
                    status: Set(DeliveryStatus::Leased),
                    attempt_count: Set(attempt_count),
                    next_attempt_at: Set(None),
                    lease_owner: Set(Some(fence.clone())),
                    lease_expires_at: Set(Some(expires_at)),
                    updated_at: Set(now),
                    ..Default::default()
                })
                .exec(&txn)
                .await?
                .rows_affected
        } else {
            delivery_attempt::Entity::insert(delivery_attempt::ActiveModel {
                id: Set(delivery_id),
                tenant_id: Set(tenant_id),
                notification_id: Set(notification_id),
                recipient_id: Set(item.recipient_id),
                channel: Set(NotificationChannel::Email),
                status: Set(DeliveryStatus::Leased),
                idempotency_key: Set(key.clone()),
                attempt_count: Set(1),
                mention_email_enrollment_revision: Set(Some(consent.revision)),
                lease_owner: Set(Some(fence.clone())),
                lease_expires_at: Set(Some(expires_at)),
                created_at: Set(now),
                updated_at: Set(now),
                ..Default::default()
            })
            .on_conflict(
                sea_orm::sea_query::OnConflict::columns([
                    delivery_attempt::Column::TenantId,
                    delivery_attempt::Column::Channel,
                    delivery_attempt::Column::IdempotencyKey,
                ])
                .do_nothing()
                .to_owned(),
            )
            .exec_without_returning(&txn)
            .await?
        };
        txn.commit().await?;
        if written == 0 {
            let attempt = self
                .attempt(tenant_id, &key)
                .await?
                .ok_or(NotificationError::SourceIdentityConflict)?;
            return self.existing_outcome(attempt).await;
        }

        // A timeout before polling the channel is known not to have sent.
        // Once the channel is polled, a deadline expiry is ambiguous.
        let remaining = (expires_at - Utc::now().fixed_offset())
            .to_std()
            .unwrap_or_default();
        let outcome = if remaining.is_zero() {
            MentionEmailOutcome::RetryableNotAccepted
        } else {
            match tokio::time::timeout(
                remaining,
                self.channel.send(MentionEmailMessage {
                    tenant_id,
                    delivery_id,
                    recipient,
                }),
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => MentionEmailOutcome::Unknown,
            }
        };
        if let Some(result) = self
            .settle(tenant_id, delivery_id, &fence, attempt_count, outcome)
            .await?
        {
            return Ok(result);
        }
        let current = self
            .attempt(tenant_id, &key)
            .await?
            .ok_or(NotificationError::SourceIdentityConflict)?;
        Ok(stored_outcome(&current))
    }

    /// Only an explicitly safe refusal can be cancelled before its next claim.
    /// The old attempt identity is never used to overwrite a concurrent claim.
    async fn cancel_retry(
        &self,
        existing: Option<&delivery_attempt::Model>,
    ) -> NotificationResult<MentionEmailDispatch> {
        let Some(attempt) = existing else {
            return Ok(MentionEmailDispatch::Ineligible);
        };
        use delivery_attempt::Column;
        let write = delivery_attempt::Entity::update_many()
            .filter(Column::TenantId.eq(attempt.tenant_id))
            .filter(Column::Id.eq(attempt.id))
            .filter(Column::Status.eq(DeliveryStatus::RetryableError))
            .filter(Column::LastErrorCode.eq(SAFE_RETRY))
            .filter(Column::AttemptCount.eq(attempt.attempt_count))
            .set(delivery_attempt::ActiveModel {
                status: Set(DeliveryStatus::Cancelled),
                next_attempt_at: Set(None),
                last_error_code: Set(Some(CANCELLED.into())),
                last_error_message: Set(None),
                updated_at: Set(Utc::now().fixed_offset()),
                ..Default::default()
            })
            .exec(&self.db)
            .await?;
        if write.rows_affected == 1 {
            return Ok(MentionEmailDispatch::Ineligible);
        }
        let current = self
            .attempt(attempt.tenant_id, &attempt.idempotency_key)
            .await?
            .ok_or(NotificationError::SourceIdentityConflict)?;
        self.existing_outcome(current).await
    }

    async fn attempt(
        &self,
        tenant_id: Uuid,
        key: &str,
    ) -> NotificationResult<Option<delivery_attempt::Model>> {
        Ok(delivery_attempt::Entity::find()
            .filter(delivery_attempt::Column::TenantId.eq(tenant_id))
            .filter(delivery_attempt::Column::Channel.eq(NotificationChannel::Email))
            .filter(delivery_attempt::Column::IdempotencyKey.eq(key))
            .one(&self.db)
            .await?)
    }

    async fn existing_outcome(
        &self,
        attempt: delivery_attempt::Model,
    ) -> NotificationResult<MentionEmailDispatch> {
        if attempt.status == DeliveryStatus::Leased {
            let expires = attempt
                .lease_expires_at
                .ok_or(NotificationError::SourceIdentityConflict)?;
            if expires > Utc::now().fixed_offset() {
                return Ok(MentionEmailDispatch::InFlight);
            }
            let fence = attempt
                .lease_owner
                .ok_or(NotificationError::SourceIdentityConflict)?;
            if let Some(result) = self
                .settle(
                    attempt.tenant_id,
                    attempt.id,
                    &fence,
                    attempt.attempt_count,
                    MentionEmailOutcome::Unknown,
                )
                .await?
            {
                return Ok(result);
            }
            let current = self
                .attempt(attempt.tenant_id, &attempt.idempotency_key)
                .await?
                .ok_or(NotificationError::SourceIdentityConflict)?;
            return Ok(stored_outcome(&current));
        }
        Ok(stored_outcome(&attempt))
    }

    async fn settle(
        &self,
        tenant_id: Uuid,
        delivery_id: Uuid,
        fence: &str,
        attempt_count: i32,
        outcome: MentionEmailOutcome,
    ) -> NotificationResult<Option<MentionEmailDispatch>> {
        use delivery_attempt::Column;

        let now = Utc::now().fixed_offset();
        let (status, code, sent_at, next_attempt_at, dispatch) = match outcome {
            MentionEmailOutcome::Accepted => (
                DeliveryStatus::Sent,
                None,
                Some(now),
                None,
                MentionEmailDispatch::Accepted,
            ),
            MentionEmailOutcome::RetryableNotAccepted if attempt_count < MAX_ATTEMPTS => (
                DeliveryStatus::RetryableError,
                Some(SAFE_RETRY),
                None,
                Some(now + Duration::seconds(30 * (1_i64 << (attempt_count - 1).clamp(0, 3)))),
                MentionEmailDispatch::RetryScheduled,
            ),
            MentionEmailOutcome::RetryableNotAccepted => (
                DeliveryStatus::PermanentError,
                Some(EXHAUSTED),
                None,
                None,
                MentionEmailDispatch::Refused,
            ),
            MentionEmailOutcome::Refused => (
                DeliveryStatus::PermanentError,
                Some(REFUSED),
                None,
                None,
                MentionEmailDispatch::Refused,
            ),
            MentionEmailOutcome::Unknown => (
                DeliveryStatus::PermanentError,
                Some(UNKNOWN),
                None,
                None,
                MentionEmailDispatch::ReconciliationRequired,
            ),
        };
        let write = delivery_attempt::Entity::update_many()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::Id.eq(delivery_id))
            .filter(Column::Status.eq(DeliveryStatus::Leased))
            .filter(Column::LeaseOwner.eq(fence))
            .filter(Column::AttemptCount.eq(attempt_count))
            .set(delivery_attempt::ActiveModel {
                status: Set(status),
                lease_owner: Set(None),
                lease_expires_at: Set(None),
                next_attempt_at: Set(next_attempt_at),
                last_error_code: Set(code.map(str::to_string)),
                last_error_message: Set(None),
                sent_at: Set(sent_at),
                updated_at: Set(now),
                ..Default::default()
            })
            .exec(&self.db)
            .await?;
        Ok((write.rows_affected == 1).then_some(dispatch))
    }
}

fn retryable_attempt(attempt: &delivery_attempt::Model) -> bool {
    attempt.status == DeliveryStatus::RetryableError
        && attempt.last_error_code.as_deref() == Some(SAFE_RETRY)
        && (1..MAX_ATTEMPTS).contains(&attempt.attempt_count)
        && attempt
            .mention_email_enrollment_revision
            .is_some_and(|revision| revision > 0)
        && attempt.next_attempt_at.is_some()
}

fn stored_outcome(attempt: &delivery_attempt::Model) -> MentionEmailDispatch {
    match (attempt.status, attempt.last_error_code.as_deref()) {
        (DeliveryStatus::Sent, _) => MentionEmailDispatch::Accepted,
        (DeliveryStatus::Leased, _) => MentionEmailDispatch::InFlight,
        (DeliveryStatus::RetryableError, _) if retryable_attempt(attempt) => {
            MentionEmailDispatch::RetryScheduled
        }
        (DeliveryStatus::Cancelled, _) => MentionEmailDispatch::Ineligible,
        (DeliveryStatus::PermanentError, Some(REFUSED | EXHAUSTED)) => {
            MentionEmailDispatch::Refused
        }
        _ => MentionEmailDispatch::ReconciliationRequired,
    }
}
