//! Tenant-qualified DLQ administration. Native replay borrows the host's
//! live credential authority; no portable DTO can assert that authority.
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};
use uuid::Uuid;

pub const MAX_DLQ_PAGE_SIZE: u64 = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DlqFilter {
    pub event_type: Option<String>,
    pub created_after: Option<DateTime<Utc>>,
    pub limit: u64,
}

impl DlqFilter {
    pub fn normalized(mut self) -> Self {
        self.limit = self.limit.clamp(1, MAX_DLQ_PAGE_SIZE);
        self.event_type = self
            .event_type
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DlqEvent {
    /// Effective tenant proven by the owner query, not included in HTTP output.
    pub tenant_id: Uuid,
    pub id: Uuid,
    pub event_type: String,
    pub schema_version: i16,
    pub retry_count: i32,
    pub replay_generation: i64,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DlqListRequest {
    pub tenant_id: Uuid,
    pub filter: DlqFilter,
}

fn require_identity(context: &PortContext, tenant: Uuid) -> Result<(), PortError> {
    if tenant.is_nil()
        || context.tenant_id.parse::<Uuid>().ok() != Some(tenant)
        || context.actor.kind != PortActorKind::User
        || context
            .actor
            .id
            .parse::<Uuid>()
            .ok()
            .is_none_or(|actor| actor.is_nil())
    {
        return Err(PortError::forbidden(
            "outbox.dlq_scope_denied",
            "DLQ requires the admitted tenant and operator identity",
        ));
    }
    Ok(())
}

impl DlqListRequest {
    pub fn validate(&self, context: &PortContext) -> Result<(), PortError> {
        require_identity(context, self.tenant_id)?;
        context.require_policy(PortCallPolicy::read())?;
        if self.filter.clone().normalized() != self.filter {
            return Err(PortError::validation(
                "outbox.dlq_filter_invalid",
                "DLQ filter must be normalized and bounded",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DlqPage {
    pub request: DlqListRequest,
    pub total: usize,
    pub items: Vec<DlqEvent>,
}

impl DlqPage {
    pub fn validate(&self, request: &DlqListRequest) -> Result<(), PortError> {
        let mut ids = BTreeSet::new();
        if &self.request != request
            || request.filter.clone().normalized() != request.filter
            || self.items.len() != self.total.min(request.filter.limit as usize)
            || self.items.iter().any(|row| {
                row.tenant_id != request.tenant_id
                    || row.id.is_nil()
                    || !ids.insert(row.id)
                    || row.replay_generation < 0
                    || row.retry_count < 0
                    || request
                        .filter
                        .event_type
                        .as_ref()
                        .is_some_and(|event_type| &row.event_type != event_type)
                    || request
                        .filter
                        .created_after
                        .is_some_and(|after| row.created_at < after)
            })
            || self
                .items
                .windows(2)
                .any(|pair| (pair[0].created_at, pair[0].id) < (pair[1].created_at, pair[1].id))
        {
            return Err(PortError::conflict(
                "outbox.dlq_page_mismatch",
                "DLQ page does not match the admitted scope or filter",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DlqReplayRequest {
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub client_id: Option<Uuid>,
    pub event_id: Uuid,
    pub idempotency_key: Uuid,
    pub generation: i64,
}

impl DlqReplayRequest {
    pub fn validate(&self, context: &PortContext) -> Result<(), PortError> {
        require_identity(context, self.tenant_id)?;
        context.require_policy(PortCallPolicy::write())?;
        if context.actor.id.parse::<Uuid>().ok() != Some(self.actor_id) {
            return Err(PortError::forbidden(
                "outbox.dlq_scope_denied",
                "DLQ replay actor differs from admitted operator",
            ));
        }
        if self.actor_id.is_nil()
            || self.event_id.is_nil()
            || self.idempotency_key.is_nil()
            || self.client_id.is_some_and(|id| id.is_nil())
            || context
                .idempotency_key
                .as_deref()
                .and_then(|key| key.parse::<Uuid>().ok())
                != Some(self.idempotency_key)
        {
            return Err(PortError::validation(
                "outbox.dlq_replay_identity_invalid",
                "DLQ replay identities must be non-nil and match admission",
            ));
        }
        if self.generation < 0 {
            return Err(PortError::validation(
                "outbox.dlq_replay_generation_invalid",
                "Replay generation must be nonnegative",
            ));
        }
        Ok(())
    }
}

/// Historical receipt evidence, not a claim about the event's current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DlqReplayReceipt {
    pub command: DlqReplayRequest,
    pub requeued_generation: i64,
}

impl DlqReplayReceipt {
    pub fn validate(&self, command: &DlqReplayRequest) -> Result<(), PortError> {
        if &self.command != command
            || command.generation.checked_add(1) != Some(self.requeued_generation)
        {
            return Err(PortError::conflict(
                "outbox.dlq_replay_receipt_mismatch",
                "DLQ receipt does not prove the admitted command",
            ));
        }
        Ok(())
    }
}

/// Credential/role fences before receipt/event locks. Never commits or
/// opens a second transaction. Only native trusted composition can supply it.
#[async_trait]
pub trait DlqReplayAuthority: Send + Sync {
    type Transaction: Sync;
    async fn prepare(&self, command: &DlqReplayRequest) -> Result<(), PortError>;
    async fn lock(&self, txn: &Self::Transaction) -> Result<DateTime<Utc>, PortError>;
    async fn check(
        &self,
        txn: &Self::Transaction,
        deadline: DateTime<Utc>,
    ) -> Result<(), PortError>;
}

#[async_trait]
pub trait OutboxDlqPort: Send + Sync {
    type Transaction: Sync;
    async fn list_failed_events(
        &self,
        context: PortContext,
        request: DlqListRequest,
    ) -> Result<DlqPage, PortError>;
    async fn replay_dlq(
        &self,
        context: PortContext,
        command: DlqReplayRequest,
        authority: &dyn DlqReplayAuthority<Transaction = Self::Transaction>,
    ) -> Result<DlqReplayReceipt, PortError>;
}

pub type SharedOutboxDlqPort<T> = Arc<dyn OutboxDlqPort<Transaction = T>>;

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;

    #[test]
    fn dlq_page_and_receipt_require_exact_scope() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let key = Uuid::new_v4();
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "und",
            "test",
        )
        .with_deadline(std::time::Duration::from_secs(5))
        .with_idempotency_key(key.to_string());
        let request = DlqListRequest {
            tenant_id: tenant,
            filter: DlqFilter {
                event_type: Some("  sample.failed ".into()),
                created_after: None,
                limit: 1,
            }
            .normalized(),
        };
        request.validate(&context).unwrap();
        let row = DlqEvent {
            tenant_id: tenant,
            id: Uuid::new_v4(),
            event_type: "sample.failed".into(),
            schema_version: 1,
            retry_count: 1,
            replay_generation: 0,
            last_error: None,
            created_at: Utc::now(),
        };
        let mut page = DlqPage {
            request: request.clone(),
            total: 2,
            items: vec![row],
        };
        page.validate(&request).unwrap();
        page.items[0].tenant_id = Uuid::new_v4();
        assert!(page.validate(&request).is_err());
        page.items.clear();
        assert!(page.validate(&request).is_err());
        page.total = 0;
        page.request.tenant_id = Uuid::new_v4();
        assert!(page.validate(&request).is_err());
        let command = DlqReplayRequest {
            tenant_id: tenant,
            actor_id: actor,
            client_id: None,
            event_id: Uuid::new_v4(),
            idempotency_key: key,
            generation: 8,
        };
        command.validate(&context).unwrap();
        let mut receipt = DlqReplayReceipt {
            command,
            requeued_generation: 9,
        };
        receipt.validate(&command).unwrap();
        receipt.command.event_id = Uuid::new_v4();
        assert!(receipt.validate(&command).is_err());
        assert!(
            command
                .validate(
                    &context
                        .clone()
                        .with_idempotency_key(Uuid::new_v4().to_string())
                )
                .is_err()
        );
        let mut foreign = command;
        foreign.actor_id = Uuid::new_v4();
        assert!(foreign.validate(&context).is_err());
    }
}
