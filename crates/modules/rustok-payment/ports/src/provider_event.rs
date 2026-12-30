//! Portable owner-verified normalized provider event projection. Raw payloads remain private.
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset};
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use thiserror::Error;
use uuid::Uuid;

pub const MAX_WEBHOOK_IDENTITY_LENGTH: usize = 191;

pub const PROVIDER_EVENT_RECEIVED: &str = "received";
pub const PROVIDER_EVENT_PROCESSING: &str = "processing";
pub const PROVIDER_EVENT_FAILED: &str = "failed";
pub const PROVIDER_EVENT_PROCESSED: &str = "processed";
pub const PROVIDER_EVENT_DEAD_LETTER: &str = "dead_letter";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaymentProviderEventSnapshot {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub provider_id: String,
    pub delivery_id: String,
    pub idempotency_key: String,
    pub signature_verified: bool,
    pub status: String,
    pub event_type: Option<String>,
    pub external_reference: Option<String>,
    pub event_metadata: Option<Value>,
    pub processed_at: Option<DateTime<FixedOffset>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PaymentProviderEventContext {
    pub event_id: Uuid,
    pub tenant_id: Uuid,
    pub provider_id: String,
    pub delivery_id: String,
    pub idempotency_key: String,
}

#[derive(Clone, Debug, Error)]
#[error("{code}: {message}")]
pub struct PaymentProviderEventApplyError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

impl PaymentProviderEventApplyError {
    pub fn new(code: impl Into<String>, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PaymentProviderWebhookResult {
    pub provider_id: String,
    pub delivery_id: String,
    pub external_reference: Option<String>,
    pub event_type: String,
    pub replay_key: String,
    pub metadata: Value,
}

/// Proves the exact owner-verified live callback identity, independently of
/// historical journal status. The callback happens after domain application
/// and before the owner's processed checkpoint.
pub fn validate_payment_provider_observation(
    context: &PaymentProviderEventContext,
    event: &PaymentProviderWebhookResult,
) -> Result<(), PaymentProviderEventApplyError> {
    let valid_identity =
        |value: &str| !value.trim().is_empty() && value.len() <= MAX_WEBHOOK_IDENTITY_LENGTH;
    if context.event_id.is_nil()
        || context.tenant_id.is_nil()
        || context.provider_id != event.provider_id
        || context.delivery_id != event.delivery_id
        || context.idempotency_key != event.replay_key
        || !valid_identity(&event.provider_id)
        || !valid_identity(&event.delivery_id)
        || !valid_identity(&event.replay_key)
        || !valid_identity(&event.event_type)
        || !event.metadata.is_object()
    {
        return Err(PaymentProviderEventApplyError::new(
            "payment.provider_observation_identity_conflict",
            "Normalized provider event does not match the owner callback identity",
            false,
        ));
    }
    Ok(())
}

/// Selected callback after Payment domain application, before journal completion.
#[async_trait]
pub trait PaymentProviderProcessedEventObserver: Send + Sync {
    async fn observe(
        &self,
        context: PaymentProviderEventContext,
        event: PaymentProviderWebhookResult,
    ) -> Result<(), PaymentProviderEventApplyError>;
}

#[derive(Clone, Default)]
pub struct PaymentProviderEventObservers {
    observers: Arc<Vec<Arc<dyn PaymentProviderProcessedEventObserver>>>,
}

impl PaymentProviderEventObservers {
    pub fn new(observers: Vec<Arc<dyn PaymentProviderProcessedEventObserver>>) -> Self {
        Self {
            observers: Arc::new(observers),
        }
    }

    pub fn with_observer(
        mut self,
        observer: Arc<dyn PaymentProviderProcessedEventObserver>,
    ) -> Self {
        Arc::make_mut(&mut self.observers).push(observer);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.observers.is_empty()
    }

    pub async fn observe(
        &self,
        context: PaymentProviderEventContext,
        event: PaymentProviderWebhookResult,
    ) -> Result<(), PaymentProviderEventApplyError> {
        validate_payment_provider_observation(&context, &event)?;
        for observer in self.observers.iter() {
            observer.observe(context.clone(), event.clone()).await?;
        }
        Ok(())
    }
}

pub const PAYMENT_REVERSAL_REFUND_COMPLETED: &str = "refund.completed";
pub const PAYMENT_REVERSAL_CHARGEBACK_COMPLETED: &str = "chargeback.completed";
pub const PAYMENT_REVERSAL_EVENT_PAGE_LIMIT: u64 = 200;
pub const PAYMENT_REVERSAL_EVENT_READER_ACTOR: &str = "commerce-marketplace-financial";

pub type PaymentProviderEventCursor = (DateTime<FixedOffset>, Uuid);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessedPaymentReversalPageRequest {
    pub after: Option<PaymentProviderEventCursor>,
    pub limit: u64,
}

/// Trusted host-only recovery read authority. The point lookup is tenant-scoped;
/// the bounded page is specifically for cross-tenant reversal recovery workers,
/// not a public tenant API or general journal access. No raw webhook payload.
#[async_trait]
pub trait PaymentProviderEventReadPort: Send + Sync {
    async fn find_processed_reversal_event(
        &self,
        context: PortContext,
        event_id: Uuid,
    ) -> Result<Option<PaymentProviderEventSnapshot>, PortError>;

    async fn list_processed_reversal_page(
        &self,
        request: ProcessedPaymentReversalPageRequest,
    ) -> Result<Vec<PaymentProviderEventSnapshot>, PortError>;
}

pub fn validate_payment_reversal_lookup_context(
    context: &PortContext,
    event_id: Uuid,
) -> Result<Uuid, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id != PAYMENT_REVERSAL_EVENT_READER_ACTOR
    {
        return Err(PortError::forbidden(
            "payment.reversal_event_reader_required",
            "Trusted reversal recovery reader required",
        ));
    }
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::validation(
                "payment.reversal_event_scope_invalid",
                "Invalid reversal event scope",
            )
        })?;
    if event_id.is_nil() {
        return Err(PortError::validation(
            "payment.reversal_event_scope_invalid",
            "Invalid reversal event scope",
        ));
    }
    Ok(tenant_id)
}

pub fn is_payment_reversal_event_type(event_type: &str) -> bool {
    matches!(
        event_type,
        PAYMENT_REVERSAL_REFUND_COMPLETED | PAYMENT_REVERSAL_CHARGEBACK_COMPLETED
    )
}

fn event_proof_failed() -> PortError {
    PortError::invariant_violation(
        "payment.reversal_event_unverified",
        "Processed reversal event proof is inconsistent",
    )
}

pub fn validate_processed_payment_reversal_event(
    event: &PaymentProviderEventSnapshot,
) -> Result<PaymentProviderEventCursor, PortError> {
    let valid_identity =
        |value: &str| !value.trim().is_empty() && value.len() <= MAX_WEBHOOK_IDENTITY_LENGTH;
    if event.id.is_nil()
        || event.tenant_id.is_nil()
        || !event.signature_verified
        || event.status != PROVIDER_EVENT_PROCESSED
        || !event
            .event_type
            .as_deref()
            .is_some_and(is_payment_reversal_event_type)
        || !valid_identity(&event.provider_id)
        || !valid_identity(&event.delivery_id)
        || !valid_identity(&event.idempotency_key)
        || !event.event_metadata.as_ref().is_some_and(Value::is_object)
    {
        return Err(event_proof_failed());
    }
    event
        .processed_at
        .map(|at| (at, event.id))
        .ok_or_else(event_proof_failed)
}

pub fn validate_processed_payment_reversal_lookup(
    tenant_id: Uuid,
    event_id: Uuid,
    event: &PaymentProviderEventSnapshot,
) -> Result<(), PortError> {
    validate_processed_payment_reversal_event(event)?;
    if tenant_id != event.tenant_id || event_id != event.id {
        return Err(event_proof_failed());
    }
    Ok(())
}

pub fn validate_processed_payment_reversal_page_request(
    request: &ProcessedPaymentReversalPageRequest,
) -> Result<(), PortError> {
    if !(1..=PAYMENT_REVERSAL_EVENT_PAGE_LIMIT).contains(&request.limit)
        || request.after.is_some_and(|(_, id)| id.is_nil())
    {
        return Err(PortError::validation(
            "payment.reversal_page_invalid",
            "Invalid reversal recovery page request",
        ));
    }
    Ok(())
}

/// Every returned row is proven before filtering by Marketplace metadata.
/// The next cursor derives from the last source row, even for a full page
/// with no Marketplace matches.
pub fn validate_processed_payment_reversal_page(
    request: &ProcessedPaymentReversalPageRequest,
    events: &[PaymentProviderEventSnapshot],
) -> Result<Option<PaymentProviderEventCursor>, PortError> {
    validate_processed_payment_reversal_page_request(request)?;
    if events.len() as u64 > request.limit {
        return Err(event_proof_failed());
    }
    let mut cursor = request.after;
    let mut ids = HashSet::with_capacity(events.len());
    for event in events {
        let next = validate_processed_payment_reversal_event(event)?;
        if cursor.is_some_and(|previous| next <= previous) || !ids.insert(event.id) {
            return Err(event_proof_failed());
        }
        cursor = Some(next);
    }
    Ok(if events.is_empty() { None } else { cursor })
}

#[cfg(test)]
mod reversal_read_tests {
    use super::*;
    fn row(id: u128) -> PaymentProviderEventSnapshot {
        PaymentProviderEventSnapshot {
            id: Uuid::from_u128(id),
            tenant_id: Uuid::from_u128(99),
            provider_id: "manual".into(),
            delivery_id: format!("delivery-{id}"),
            idempotency_key: format!("replay-{id}"),
            signature_verified: true,
            status: PROVIDER_EVENT_PROCESSED.into(),
            event_type: Some(PAYMENT_REVERSAL_REFUND_COMPLETED.into()),
            external_reference: None,
            event_metadata: Some(serde_json::json!({})),
            processed_at: Some(DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z").unwrap()),
        }
    }

    #[test]
    fn processed_page_proves_equal_timestamp_order_and_scope() {
        let first = row(1);
        let second = row(2);
        let request = ProcessedPaymentReversalPageRequest {
            after: Some((first.processed_at.unwrap(), first.id)),
            limit: 1,
        };
        assert_eq!(
            validate_processed_payment_reversal_page(&request, &[second.clone()]).unwrap(),
            Some((second.processed_at.unwrap(), second.id))
        );
        assert!(validate_processed_payment_reversal_page(&request, &[first.clone()]).is_err());
        assert!(
            validate_processed_payment_reversal_page(&request, &[second.clone(), row(3)]).is_err()
        );
        let request = ProcessedPaymentReversalPageRequest {
            after: None,
            limit: 2,
        };
        assert!(
            validate_processed_payment_reversal_page(&request, &[second.clone(), first.clone()])
                .is_err()
        );
        assert!(
            validate_processed_payment_reversal_page(&request, &[second.clone(), second.clone()])
                .is_err()
        );
        assert!(
            validate_processed_payment_reversal_lookup(first.tenant_id, first.id, &second).is_err()
        );
        assert!(
            validate_processed_payment_reversal_lookup(Uuid::from_u128(98), first.id, &first)
                .is_err()
        );
        let mut wrong = row(3);
        wrong.signature_verified = false;
        assert!(validate_processed_payment_reversal_page(&request, &[wrong]).is_err());
        let mut wrong = row(3);
        wrong.processed_at = None;
        assert!(validate_processed_payment_reversal_page(&request, &[wrong]).is_err());
        let mut wrong = row(3);
        wrong.event_type = Some("payment.captured".into());
        assert!(validate_processed_payment_reversal_page(&request, &[wrong]).is_err());
    }
}
