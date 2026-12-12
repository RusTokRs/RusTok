use chrono::Utc;
use rustok_api::{HostAuthority, current_host_authority};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait,
};
use uuid::Uuid;

use crate::{
    entities::{delivery_attempt, mention_email_reconciliation as receipt},
    mention_email_delivery::{REFUSED, UNKNOWN},
    model::{DeliveryStatus, NotificationChannel},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MentionEmailTerminalDecision {
    ConfirmedAccepted,
    ConfirmedNotAccepted,
}

impl MentionEmailTerminalDecision {
    fn code(self) -> &'static str {
        match self {
            Self::ConfirmedAccepted => "accepted",
            Self::ConfirmedNotAccepted => "not_accepted",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MentionEmailUncertainAttempt {
    pub delivery_id: Uuid,
    pub attempt_count: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MentionEmailReconciliationRequest {
    pub tenant_id: Uuid,
    pub notification_id: Uuid,
    pub expected: MentionEmailUncertainAttempt,
    /// Opaque reference to independently retained SMTP evidence, not a mailbox or transcript.
    pub evidence_id: Uuid,
    pub decision: MentionEmailTerminalDecision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MentionEmailReconciliationResult {
    Resolved,
    AlreadyResolved,
    Conflict,
}

#[derive(Debug, thiserror::Error)]
pub enum MentionEmailReconciliationError {
    #[error("host operator authority required")]
    Forbidden,
    #[error("invalid mention email reconciliation identity")]
    Invalid,
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
}

/// Owner-only terminal reconciliation. Host credential middleware must establish
/// the task-local operator authority. This service never dispatches an email.
pub struct MentionEmailReconciliationService {
    db: DatabaseConnection,
}

impl MentionEmailReconciliationService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn inspect(
        &self,
        tenant_id: Uuid,
        notification_id: Uuid,
    ) -> Result<Option<MentionEmailUncertainAttempt>, MentionEmailReconciliationError> {
        current_host_authority()
            .filter(|authority| authority.allows(HostAuthority::Read))
            .ok_or(MentionEmailReconciliationError::Forbidden)?;
        if tenant_id.is_nil() || notification_id.is_nil() {
            return Err(MentionEmailReconciliationError::Invalid);
        }
        use delivery_attempt::Column;
        let row = delivery_attempt::Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::NotificationId.eq(notification_id))
            .filter(Column::Channel.eq(NotificationChannel::Email))
            .filter(Column::IdempotencyKey.eq(format!("forum-mention-email:{notification_id}")))
            .filter(Column::Status.eq(DeliveryStatus::PermanentError))
            .filter(Column::LastErrorCode.eq(UNKNOWN))
            .filter(Column::AttemptCount.gt(0))
            .one(&self.db)
            .await?;
        Ok(row.map(|row| MentionEmailUncertainAttempt {
            delivery_id: row.id,
            attempt_count: row.attempt_count,
        }))
    }

    pub async fn resolve_terminal(
        &self,
        request: MentionEmailReconciliationRequest,
    ) -> Result<MentionEmailReconciliationResult, MentionEmailReconciliationError> {
        let actor_id = current_host_authority()
            .filter(|authority| authority.allows(HostAuthority::Manage))
            .ok_or(MentionEmailReconciliationError::Forbidden)?
            .actor_id();
        if request.tenant_id.is_nil()
            || request.notification_id.is_nil()
            || request.expected.delivery_id.is_nil()
            || request.expected.attempt_count <= 0
            || request.evidence_id.is_nil()
        {
            return Err(MentionEmailReconciliationError::Invalid);
        }
        use delivery_attempt::Column;
        let txn = self.db.begin().await?;
        let identity = delivery_attempt::Entity::find_by_id(request.expected.delivery_id)
            .filter(Column::TenantId.eq(request.tenant_id))
            .filter(Column::NotificationId.eq(request.notification_id))
            .filter(Column::Channel.eq(NotificationChannel::Email))
            .filter(
                Column::IdempotencyKey
                    .eq(format!("forum-mention-email:{}", request.notification_id)),
            )
            .filter(Column::AttemptCount.eq(request.expected.attempt_count));
        if identity.one(&txn).await?.is_none() {
            txn.rollback().await?;
            return Ok(MentionEmailReconciliationResult::Conflict);
        }

        let now = Utc::now().fixed_offset();
        let (status, error_code, sent_at) = match request.decision {
            MentionEmailTerminalDecision::ConfirmedAccepted => {
                (DeliveryStatus::Sent, None, Some(now))
            }
            MentionEmailTerminalDecision::ConfirmedNotAccepted => (
                DeliveryStatus::PermanentError,
                Some(REFUSED.to_string()),
                None,
            ),
        };
        let changed = delivery_attempt::Entity::update_many()
            .filter(Column::Id.eq(request.expected.delivery_id))
            .filter(Column::TenantId.eq(request.tenant_id))
            .filter(Column::NotificationId.eq(request.notification_id))
            .filter(Column::Channel.eq(NotificationChannel::Email))
            .filter(
                Column::IdempotencyKey
                    .eq(format!("forum-mention-email:{}", request.notification_id)),
            )
            .filter(Column::AttemptCount.eq(request.expected.attempt_count))
            .filter(Column::Status.eq(DeliveryStatus::PermanentError))
            .filter(Column::LastErrorCode.eq(UNKNOWN))
            .set(delivery_attempt::ActiveModel {
                status: Set(status),
                last_error_code: Set(error_code),
                last_error_message: Set(None),
                next_attempt_at: Set(None),
                sent_at: Set(sent_at),
                updated_at: Set(now),
                ..Default::default()
            })
            .exec(&txn)
            .await?;
        if changed.rows_affected == 1 {
            receipt::Entity::insert(receipt::ActiveModel {
                delivery_id: Set(request.expected.delivery_id),
                attempt_count: Set(request.expected.attempt_count),
                actor_id: Set(actor_id),
                evidence_id: Set(request.evidence_id),
                decision: Set(request.decision.code().to_string()),
                resolved_at: Set(now),
            })
            .exec(&txn)
            .await?;
            txn.commit().await?;
            return Ok(MentionEmailReconciliationResult::Resolved);
        }

        let recorded = receipt::Entity::find_by_id(request.expected.delivery_id)
            .one(&txn)
            .await?;
        txn.rollback().await?;
        Ok(
            if recorded.is_some_and(|row| {
                row.attempt_count == request.expected.attempt_count
                    && row.actor_id == actor_id
                    && row.evidence_id == request.evidence_id
                    && row.decision == request.decision.code()
            }) {
                MentionEmailReconciliationResult::AlreadyResolved
            } else {
                MentionEmailReconciliationResult::Conflict
            },
        )
    }
}
