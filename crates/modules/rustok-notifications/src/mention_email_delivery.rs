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
const UNKNOWN: &str = "NOTIFICATION_EMAIL_OUTCOME_UNKNOWN";
const REFUSED: &str = "NOTIFICATION_EMAIL_REFUSED";
const LEASE_SECONDS: i64 = 60;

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

    /// Sends the localized template with a bounded transport deadline. A lost response is `Unknown`.
    async fn send(&self, message: MentionEmailMessage) -> MentionEmailOutcome;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MentionEmailDispatch {
    Ineligible,
    InFlight,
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
        if let Some(attempt) = self.attempt(tenant_id, &key).await? {
            return self.existing_outcome(attempt).await;
        }
        let Some(consent) = enrollment::Entity::find_by_id((tenant_id, item.recipient_id))
            .one(&self.db)
            .await?
        else {
            return Ok(MentionEmailDispatch::Ineligible);
        };
        let Some(enrolled_at) = consent.enrolled_at else {
            return Ok(MentionEmailDispatch::Ineligible);
        };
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
                return Ok(MentionEmailDispatch::Ineligible);
            }
            Err(error) => return Err(error.into()),
        };
        if occurred_at <= enrolled_at.timestamp_micros() {
            return Ok(MentionEmailDispatch::Ineligible);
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
            return Ok(MentionEmailDispatch::Ineligible);
        }
        let Some(recipient) = self.channel.recipient(tenant_id, item.recipient_id).await? else {
            return Ok(MentionEmailDispatch::Ineligible);
        };

        let delivery_id = Uuid::new_v4();
        let fence = delivery_id.to_string();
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
            return Ok(MentionEmailDispatch::Ineligible);
        }
        let now = Utc::now().fixed_offset();
        let expires_at = now + Duration::seconds(LEASE_SECONDS);
        let insert = delivery_attempt::Entity::insert(delivery_attempt::ActiveModel {
            id: Set(delivery_id),
            tenant_id: Set(tenant_id),
            notification_id: Set(notification_id),
            recipient_id: Set(item.recipient_id),
            channel: Set(NotificationChannel::Email),
            status: Set(DeliveryStatus::Leased),
            idempotency_key: Set(key.clone()),
            attempt_count: Set(1),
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
        .await?;
        txn.commit().await?;
        if insert == 0 {
            let attempt = self
                .attempt(tenant_id, &key)
                .await?
                .ok_or(NotificationError::SourceIdentityConflict)?;
            return self.existing_outcome(attempt).await;
        }

        let outcome = if Utc::now().fixed_offset() >= expires_at {
            MentionEmailOutcome::Unknown
        } else {
            self.channel
                .send(MentionEmailMessage {
                    tenant_id,
                    delivery_id,
                    recipient,
                })
                .await
        };
        if !self.settle(tenant_id, delivery_id, &fence, outcome).await? {
            return Ok(MentionEmailDispatch::ReconciliationRequired);
        }
        Ok(match outcome {
            MentionEmailOutcome::Accepted => MentionEmailDispatch::Accepted,
            MentionEmailOutcome::Refused => MentionEmailDispatch::Refused,
            MentionEmailOutcome::Unknown => MentionEmailDispatch::ReconciliationRequired,
        })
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
            if self
                .settle(
                    attempt.tenant_id,
                    attempt.id,
                    &fence,
                    MentionEmailOutcome::Unknown,
                )
                .await?
            {
                return Ok(MentionEmailDispatch::ReconciliationRequired);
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
        outcome: MentionEmailOutcome,
    ) -> NotificationResult<bool> {
        use delivery_attempt::Column;

        let now = Utc::now().fixed_offset();
        let (status, code, sent_at) = match outcome {
            MentionEmailOutcome::Accepted => (DeliveryStatus::Sent, None, Some(now)),
            MentionEmailOutcome::Refused => (DeliveryStatus::PermanentError, Some(REFUSED), None),
            MentionEmailOutcome::Unknown => (DeliveryStatus::PermanentError, Some(UNKNOWN), None),
        };
        let write = delivery_attempt::Entity::update_many()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::Id.eq(delivery_id))
            .filter(Column::Status.eq(DeliveryStatus::Leased))
            .filter(Column::LeaseOwner.eq(fence))
            .col_expr(Column::Status, Expr::value(status))
            .col_expr(Column::LeaseOwner, Expr::value(None::<String>))
            .col_expr(
                Column::LeaseExpiresAt,
                Expr::value(None::<chrono::DateTime<chrono::FixedOffset>>),
            )
            .col_expr(Column::LastErrorCode, Expr::value(code))
            .col_expr(Column::SentAt, Expr::value(sent_at))
            .col_expr(Column::UpdatedAt, Expr::value(now))
            .exec(&self.db)
            .await?;
        Ok(write.rows_affected == 1)
    }
}

fn stored_outcome(attempt: &delivery_attempt::Model) -> MentionEmailDispatch {
    match (attempt.status, attempt.last_error_code.as_deref()) {
        (DeliveryStatus::Sent, _) => MentionEmailDispatch::Accepted,
        (DeliveryStatus::PermanentError, Some(REFUSED)) => MentionEmailDispatch::Refused,
        _ => MentionEmailDispatch::ReconciliationRequired,
    }
}
