use std::collections::HashSet;
use std::str::FromStr;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, Utc};
use rust_decimal::Decimal;
use rustok_marketplace_balance_ports::{
    MarketplaceLedgerReversalKind, MarketplaceLedgerReversalLineInput,
};
use rustok_payment_ports::{
    PAYMENT_REVERSAL_CHARGEBACK_COMPLETED as CHARGEBACK_COMPLETED_EVENT,
    PAYMENT_REVERSAL_EVENT_PAGE_LIMIT as MAX_ADAPT_ITEMS,
    PAYMENT_REVERSAL_REFUND_COMPLETED as REFUND_COMPLETED_EVENT, PaymentAdminReadPort,
    PaymentCollectionStatusKind, PaymentProviderEventApplyError, PaymentProviderEventContext,
    PaymentProviderEventReadPort, PaymentProviderEventSnapshot,
    PaymentProviderProcessedEventObserver, PaymentProviderWebhookResult,
    ProcessedPaymentReversalPageRequest, RefundStatusKind, is_payment_reversal_event_type,
    validate_payment_provider_observation, validate_processed_payment_reversal_event,
    validate_processed_payment_reversal_page,
};
use sea_orm::{ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;
use uuid::Uuid;

use super::{
    IngestMarketplaceReversalEvent, MarketplaceReversalEventInboxError,
    MarketplaceReversalEventInboxService,
};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarketplaceProviderReversalAdaptReport {
    pub selected: usize,
    pub adapted: usize,
    pub ignored: usize,
    pub failed: usize,
    pub failures: Vec<MarketplaceProviderReversalAdaptFailure>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarketplaceProviderReversalAdaptFailure {
    pub provider_event_id: Uuid,
    pub retryable: bool,
    pub message: String,
}

#[derive(Debug, Error)]
pub enum MarketplaceProviderReversalEventAdapterError {
    #[error("payment provider event is not eligible for marketplace reversal processing: {0}")]
    Ineligible(String),
    #[error("payment provider event normalized reversal facts are invalid: {0}")]
    Validation(String),
    #[error("marketplace reversal selected Payment read failed (retryable={retryable})")]
    PaymentOwnerRead { retryable: bool },
    #[error(transparent)]
    Inbox(#[from] MarketplaceReversalEventInboxError),
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
}

impl MarketplaceProviderReversalEventAdapterError {
    pub fn retryable(&self) -> bool {
        match self {
            Self::Database(_)
            | Self::Inbox(MarketplaceReversalEventInboxError::Database(_))
            | Self::Inbox(MarketplaceReversalEventInboxError::Busy(_)) => true,
            Self::Inbox(error) => error.retryable(),
            Self::PaymentOwnerRead { retryable } => *retryable,
            Self::Ineligible(_) | Self::Validation(_) => false,
        }
    }

    pub fn code(&self) -> String {
        match self {
            Self::Ineligible(_) => "marketplace_reversal_adapter.ineligible".to_string(),
            Self::Validation(_) => "marketplace_reversal_adapter.validation".to_string(),
            Self::Database(_) => "marketplace_reversal_adapter.storage_unavailable".to_string(),
            Self::PaymentOwnerRead { retryable: true } => {
                "marketplace_reversal_adapter.payment_owner_unavailable".to_string()
            }
            Self::PaymentOwnerRead { retryable: false } => {
                "marketplace_reversal_adapter.payment_owner_conflict".to_string()
            }
            Self::Inbox(error) => error.code(),
        }
    }
}

pub type MarketplaceProviderReversalEventAdapterResult<T> =
    Result<T, MarketplaceProviderReversalEventAdapterError>;

pub struct MarketplaceProviderReversalEventAdapter {
    payment_read: Option<Arc<dyn PaymentAdminReadPort>>,
    inbox: MarketplaceReversalEventInboxService,
}

impl MarketplaceProviderReversalEventAdapter {
    pub fn new(
        db: DatabaseConnection,
        financial_port: Arc<dyn rustok_marketplace_ports::MarketplaceFinancialCommandPort>,
        payment_read: Option<Arc<dyn PaymentAdminReadPort>>,
    ) -> Self {
        Self {
            payment_read,
            inbox: MarketplaceReversalEventInboxService::new(db.clone(), financial_port),
        }
    }

    pub fn inbox(&self) -> &MarketplaceReversalEventInboxService {
        &self.inbox
    }

    pub async fn ingest_provider_event(
        &self,
        event: &PaymentProviderEventSnapshot,
    ) -> MarketplaceProviderReversalEventAdapterResult<
        Option<crate::entities::marketplace_reversal_event_inbox::Model>,
    > {
        tracing::debug!(
            provider_event_id = %event.id,
            tenant_id = %event.tenant_id,
            provider_id = %event.provider_id,
            "MarketplaceProviderReversalEventAdapter::ingest_provider_event entry"
        );
        let Some(event_type) = event.event_type.as_deref() else {
            return Ok(None);
        };
        if !is_supported_event(event_type) {
            return Ok(None);
        }
        validate_processed_payment_reversal_event(event).map_err(|_| {
            MarketplaceProviderReversalEventAdapterError::Ineligible(
                "Payment event is not a verified processed reversal".to_string(),
            )
        })?;
        let metadata = event.event_metadata.clone().ok_or_else(|| {
            MarketplaceProviderReversalEventAdapterError::Validation(format!(
                "provider event {} has no normalized metadata",
                event.id
            ))
        })?;
        if !has_marketplace_reversal(&metadata) {
            return Ok(None);
        }
        let normalized = PaymentProviderWebhookResult {
            provider_id: event.provider_id.clone(),
            delivery_id: event.delivery_id.clone(),
            external_reference: event.external_reference.clone(),
            event_type: event_type.to_string(),
            replay_key: event.idempotency_key.clone(),
            metadata,
        };
        self.ingest_normalized(
            PaymentProviderEventContext {
                event_id: event.id,
                tenant_id: event.tenant_id,
                provider_id: event.provider_id.clone(),
                delivery_id: event.delivery_id.clone(),
                idempotency_key: event.idempotency_key.clone(),
            },
            normalized,
        )
        .await
        .map(Some)
    }

    async fn ingest_normalized(
        &self,
        context: PaymentProviderEventContext,
        event: PaymentProviderWebhookResult,
    ) -> MarketplaceProviderReversalEventAdapterResult<
        crate::entities::marketplace_reversal_event_inbox::Model,
    > {
        if !is_supported_event(event.event_type.as_str()) {
            return Err(MarketplaceProviderReversalEventAdapterError::Ineligible(
                format!("unsupported normalized event `{}`", event.event_type),
            ));
        }
        validate_payment_provider_observation(&context, &event).map_err(|_| {
            MarketplaceProviderReversalEventAdapterError::Validation(
                "normalized provider event does not match owner callback identity".to_string(),
            )
        })?;
        let metadata = event.metadata.as_object().ok_or_else(|| {
            MarketplaceProviderReversalEventAdapterError::Validation(
                "normalized provider event metadata must be an object".to_string(),
            )
        })?;
        let facts = parse_reversal_facts(metadata)?;
        let amount = parse_decimal(metadata, "amount")?;
        let normalized_currency = parse_currency_map(metadata, "currency_code")?;

        let read_context = super::marketplace_payment_read::payment_read_context(
            context.tenant_id,
            format!("marketplace-reversal:{}", context.event_id),
            context.event_id,
            None,
            None,
        );
        let read_failure = |error: rustok_api::PortError| {
            MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead {
                retryable: error.retryable,
            }
        };
        let (kind, source_id, collection_id) = match event.event_type.as_str() {
            REFUND_COMPLETED_EVENT => {
                let refund_id = parse_uuid_map(metadata, "refund_id")?;
                let refund = super::marketplace_payment_read::read_refund(
                    self.payment_read.as_deref(),
                    read_context.clone(),
                    context.tenant_id,
                    refund_id,
                )
                .await
                .map_err(read_failure)?;
                if refund.status_kind() != RefundStatusKind::Refunded
                    || refund.amount != amount
                    || !refund
                        .currency_code
                        .eq_ignore_ascii_case(normalized_currency.as_str())
                    || facts.source_id != refund.id
                {
                    return Err(MarketplaceProviderReversalEventAdapterError::Validation(
                        format!(
                            "provider event {} does not match authoritative refunded owner state",
                            context.event_id
                        ),
                    ));
                }
                (
                    MarketplaceLedgerReversalKind::Refund,
                    refund.id,
                    refund.payment_collection_id,
                )
            }
            CHARGEBACK_COMPLETED_EVENT => {
                let collection_id = parse_uuid_map(metadata, "collection_id")?;
                let chargeback_id = parse_uuid_map(metadata, "chargeback_id")?;
                if facts.source_id != chargeback_id {
                    return Err(MarketplaceProviderReversalEventAdapterError::Validation(
                        "chargeback source identity does not match marketplace reversal facts"
                            .to_string(),
                    ));
                }
                (
                    MarketplaceLedgerReversalKind::Chargeback,
                    chargeback_id,
                    collection_id,
                )
            }
            other => {
                return Err(MarketplaceProviderReversalEventAdapterError::Validation(
                    format!("unsupported reversal event: {other}"),
                ));
            }
        };

        let collection = super::marketplace_payment_read::read_collection(
            self.payment_read.as_deref(),
            read_context,
            context.tenant_id,
            collection_id,
        )
        .await
        .map_err(read_failure)?;
        let order_id = collection.order_id.ok_or_else(|| {
            MarketplaceProviderReversalEventAdapterError::Validation(format!(
                "payment collection {} has no order identity",
                collection.id
            ))
        })?;
        if collection.provider_id.as_deref() != Some(context.provider_id.as_str()) {
            return Err(MarketplaceProviderReversalEventAdapterError::Validation(
                format!(
                    "provider event {} belongs to another payment provider",
                    context.event_id
                ),
            ));
        }
        if order_id != facts.order_id
            || !collection
                .currency_code
                .eq_ignore_ascii_case(normalized_currency.as_str())
            || !facts
                .currency_code
                .eq_ignore_ascii_case(normalized_currency.as_str())
        {
            return Err(MarketplaceProviderReversalEventAdapterError::Validation(
                format!(
                    "provider event {} does not match authoritative order/currency identity",
                    context.event_id
                ),
            ));
        }
        if kind == MarketplaceLedgerReversalKind::Refund
            && !collection.refunds.iter().any(|refund| {
                refund.id == source_id
                    && refund.status_kind() == RefundStatusKind::Refunded
                    && refund.amount == amount
                    && refund
                        .currency_code
                        .eq_ignore_ascii_case(&normalized_currency)
            })
        {
            return Err(MarketplaceProviderReversalEventAdapterError::Validation(
                "selected collection does not attest the completed refund".into(),
            ));
        }
        if kind == MarketplaceLedgerReversalKind::Chargeback
            && (collection.status_kind() != PaymentCollectionStatusKind::Captured
                || amount > collection.captured_amount)
        {
            return Err(MarketplaceProviderReversalEventAdapterError::Validation(
                format!(
                    "provider event {} does not match authoritative captured payment state",
                    context.event_id
                ),
            ));
        }
        let expected_minor = decimal_to_minor_exact(amount, facts.currency_exponent)?;
        let line_total = reversal_line_total(&facts.lines)?;
        if expected_minor != line_total {
            return Err(MarketplaceProviderReversalEventAdapterError::Validation(
                format!(
                    "normalized provider amount {expected_minor} does not match marketplace reversal lines {line_total}"
                ),
            ));
        }

        self.inbox
            .ingest_and_process(IngestMarketplaceReversalEvent {
                tenant_id: context.tenant_id,
                provider_event_id: context.event_id,
                event_source: context.provider_id,
                event_id: context.delivery_id,
                kind,
                source_id,
                order_id,
                payment_collection_id: collection.id,
                occurred_at: facts.occurred_at,
                currency_code: facts.currency_code,
                currency_exponent: facts.currency_exponent,
                lines: facts.lines,
            })
            .await
            .map_err(Into::into)
    }
}

#[async_trait]
impl PaymentProviderProcessedEventObserver for MarketplaceProviderReversalEventAdapter {
    async fn observe(
        &self,
        context: PaymentProviderEventContext,
        event: PaymentProviderWebhookResult,
    ) -> Result<(), PaymentProviderEventApplyError> {
        if !is_supported_event(event.event_type.as_str())
            || !has_marketplace_reversal(&event.metadata)
        {
            return Ok(());
        }
        self.ingest_normalized(context, event)
            .await
            .map(|_| ())
            .map_err(|error| {
                PaymentProviderEventApplyError::new(
                    error.code(),
                    super::marketplace_provider_reversal_backfill::safe_reversal_adapter_message(
                        &error,
                    ),
                    error.retryable(),
                )
            })
    }
}

#[derive(Clone, Debug)]
struct NormalizedMarketplaceReversalFacts {
    source_id: Uuid,
    order_id: Uuid,
    occurred_at: DateTime<FixedOffset>,
    currency_code: String,
    currency_exponent: i16,
    lines: Vec<MarketplaceLedgerReversalLineInput>,
}

pub(super) fn has_marketplace_reversal(metadata: &Value) -> bool {
    metadata.as_object().is_some_and(|object| {
        object.contains_key("marketplace_reversal")
            || object
                .get("metadata")
                .and_then(Value::as_object)
                .is_some_and(|domain| domain.contains_key("marketplace_reversal"))
    })
}

fn parse_reversal_facts(
    metadata: &Map<String, Value>,
) -> MarketplaceProviderReversalEventAdapterResult<NormalizedMarketplaceReversalFacts> {
    let facts = metadata
        .get("marketplace_reversal")
        .or_else(|| {
            metadata
                .get("metadata")
                .and_then(Value::as_object)
                .and_then(|domain| domain.get("marketplace_reversal"))
        })
        .and_then(Value::as_object)
        .ok_or_else(|| {
            MarketplaceProviderReversalEventAdapterError::Validation(
                "normalized provider event requires marketplace_reversal facts".to_string(),
            )
        })?;
    let source_id = parse_uuid_map(facts, "source_id")?;
    let order_id = parse_uuid_map(facts, "order_id")?;
    let occurred_at = DateTime::parse_from_rfc3339(required_string(facts, "occurred_at")?.as_str())
        .map_err(|_| {
            MarketplaceProviderReversalEventAdapterError::Validation(
                "marketplace_reversal.occurred_at must be RFC3339".to_string(),
            )
        })?;
    let currency_code = parse_currency_map(facts, "currency_code")?;
    let currency_exponent = facts
        .get("currency_exponent")
        .and_then(Value::as_i64)
        .and_then(|value| i16::try_from(value).ok())
        .filter(|value| (0..=9).contains(value))
        .ok_or_else(|| {
            MarketplaceProviderReversalEventAdapterError::Validation(
                "marketplace_reversal.currency_exponent must be an integer from 0 to 9".to_string(),
            )
        })?;
    let lines = serde_json::from_value::<Vec<MarketplaceLedgerReversalLineInput>>(
        facts.get("lines").cloned().ok_or_else(|| {
            MarketplaceProviderReversalEventAdapterError::Validation(
                "marketplace_reversal.lines is required".to_string(),
            )
        })?,
    )
    .map_err(|_| {
        MarketplaceProviderReversalEventAdapterError::Validation(
            "marketplace_reversal.lines is invalid".to_string(),
        )
    })?;
    Ok(NormalizedMarketplaceReversalFacts {
        source_id,
        order_id,
        occurred_at,
        currency_code,
        currency_exponent,
        lines,
    })
}

pub(super) async fn select_pending_reversal_candidates(
    db: &DatabaseConnection,
    selected_reader: Option<&dyn PaymentProviderEventReadPort>,
    limit: u64,
) -> MarketplaceProviderReversalEventAdapterResult<Vec<PaymentProviderEventSnapshot>> {
    let target = limit.clamp(1, MAX_ADAPT_ITEMS) as usize;
    let reader = selected_reader.ok_or(
        MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead { retryable: true },
    )?;
    let mut cursor = None;
    let mut selected = Vec::with_capacity(target);
    let now = Utc::now().fixed_offset();

    while selected.len() < target {
        let request = ProcessedPaymentReversalPageRequest {
            after: cursor,
            limit: MAX_ADAPT_ITEMS,
        };
        let batch = reader
            .list_processed_reversal_page(request.clone())
            .await
            .map_err(
                |error| MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead {
                    retryable: error.retryable,
                },
            )?;
        cursor = validate_processed_payment_reversal_page(&request, &batch).map_err(|_| {
            MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead { retryable: false }
        })?;
        if batch.is_empty() {
            break;
        }
        let batch_len = batch.len() as u64;

        let matching: Vec<PaymentProviderEventSnapshot> = batch
            .into_iter()
            .filter(|event| {
                event
                    .event_metadata
                    .as_ref()
                    .is_some_and(has_marketplace_reversal)
            })
            .collect();
        if !matching.is_empty() {
            let candidate_ids: Vec<Uuid> = matching.iter().map(|event| event.id).collect();
            let existing_inbox: HashSet<(Uuid, Uuid)> =
                crate::entities::marketplace_reversal_event_inbox::Entity::find()
                    .select_only()
                    .column(crate::entities::marketplace_reversal_event_inbox::Column::TenantId)
                    .column(
                        crate::entities::marketplace_reversal_event_inbox::Column::ProviderEventId,
                    )
                    .filter(
                        crate::entities::marketplace_reversal_event_inbox::Column::ProviderEventId
                            .is_in(candidate_ids.iter().copied()),
                    )
                    .into_tuple::<(Uuid, Uuid)>()
                    .all(db)
                    .await?
                    .into_iter()
                    .collect();

            let blocked_failures: HashSet<(Uuid, Uuid)> = {
                let blocked_condition = Condition::any()
                    .add(
                        crate::entities::marketplace_reversal_adaptation_failure::Column::Status
                            .ne("retryable_error"),
                    )
                    .add(
                        crate::entities::marketplace_reversal_adaptation_failure::Column::NextRetryAt
                            .is_null(),
                    )
                    .add(
                        crate::entities::marketplace_reversal_adaptation_failure::Column::NextRetryAt
                            .gt(now),
                    );
                crate::entities::marketplace_reversal_adaptation_failure::Entity::find()
                    .select_only()
                    .column(
                        crate::entities::marketplace_reversal_adaptation_failure::Column::TenantId,
                    )
                    .column(
                        crate::entities::marketplace_reversal_adaptation_failure::Column::ProviderEventId,
                    )
                    .filter(
                        crate::entities::marketplace_reversal_adaptation_failure::Column::ProviderEventId
                            .is_in(candidate_ids),
                    )
                    .filter(blocked_condition)
                    .into_tuple::<(Uuid, Uuid)>()
                    .all(db)
                    .await?
                    .into_iter()
                    .collect()
            };

            for event in matching {
                let key = (event.tenant_id, event.id);
                if existing_inbox.contains(&key) || blocked_failures.contains(&key) {
                    continue;
                }
                selected.push(event);
                if selected.len() >= target {
                    break;
                }
            }
        }

        if batch_len < MAX_ADAPT_ITEMS || cursor.is_none() {
            break;
        }
    }

    Ok(selected)
}

fn is_supported_event(event_type: &str) -> bool {
    is_payment_reversal_event_type(event_type)
}

fn reversal_line_total(
    lines: &[MarketplaceLedgerReversalLineInput],
) -> MarketplaceProviderReversalEventAdapterResult<i64> {
    lines.iter().try_fold(0_i64, |total, line| {
        total
            .checked_add(line.commission_amount)
            .and_then(|value| value.checked_add(line.seller_amount))
            .ok_or_else(|| {
                MarketplaceProviderReversalEventAdapterError::Validation(
                    "marketplace reversal line total overflow".to_string(),
                )
            })
    })
}

fn decimal_to_minor_exact(
    amount: Decimal,
    exponent: i16,
) -> MarketplaceProviderReversalEventAdapterResult<i64> {
    if amount <= Decimal::ZERO {
        return Err(MarketplaceProviderReversalEventAdapterError::Validation(
            "normalized provider amount must be positive".to_string(),
        ));
    }
    let exponent = u8::try_from(exponent).map_err(|_| {
        MarketplaceProviderReversalEventAdapterError::Validation(
            "currency exponent is invalid".to_string(),
        )
    })?;
    // The conversion itself belongs to the canonical money owner (ECOM-MONEY-02); the inbox and the
    // persistence guards already restrict the stored exponent to 0..=9.
    rustok_core::money::to_fixed_point_units_exact(amount, exponent).map_err(|error| {
        MarketplaceProviderReversalEventAdapterError::Validation(error.to_string())
    })
}

fn parse_uuid_map(
    metadata: &Map<String, Value>,
    field: &str,
) -> MarketplaceProviderReversalEventAdapterResult<Uuid> {
    let id = Uuid::parse_str(required_string(metadata, field)?.as_str()).map_err(|_| {
        MarketplaceProviderReversalEventAdapterError::Validation(format!(
            "normalized provider event field `{field}` must be a UUID string"
        ))
    })?;
    if id.is_nil() {
        return Err(MarketplaceProviderReversalEventAdapterError::Validation(
            format!("normalized provider event field `{field}` must not be nil UUID"),
        ));
    }
    Ok(id)
}

fn parse_decimal(
    metadata: &Map<String, Value>,
    field: &str,
) -> MarketplaceProviderReversalEventAdapterResult<Decimal> {
    Decimal::from_str(required_string(metadata, field)?.as_str()).map_err(|_| {
        MarketplaceProviderReversalEventAdapterError::Validation(format!(
            "normalized provider event field `{field}` must be a decimal string"
        ))
    })
}

fn parse_currency_map(
    metadata: &Map<String, Value>,
    field: &str,
) -> MarketplaceProviderReversalEventAdapterResult<String> {
    let value = required_string(metadata, field)?.to_ascii_uppercase();
    if value.len() != 3 || !value.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return Err(MarketplaceProviderReversalEventAdapterError::Validation(
            format!("normalized provider event field `{field}` must be a three-letter code"),
        ));
    }
    Ok(value)
}

fn required_string(
    metadata: &Map<String, Value>,
    field: &str,
) -> MarketplaceProviderReversalEventAdapterResult<String> {
    metadata
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            MarketplaceProviderReversalEventAdapterError::Validation(format!(
                "normalized provider event field `{field}` is required"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uuid_map_rejects_nil() {
        let mut map = Map::new();
        map.insert(
            "reversal_id".to_string(),
            Value::String(Uuid::nil().to_string()),
        );
        assert!(parse_uuid_map(&map, "reversal_id").is_err());

        let mut valid_map = Map::new();
        valid_map.insert(
            "reversal_id".to_string(),
            Value::String(Uuid::new_v4().to_string()),
        );
        assert!(parse_uuid_map(&valid_map, "reversal_id").is_ok());
    }

    struct PagedEventReader {
        calls: std::sync::Mutex<Vec<ProcessedPaymentReversalPageRequest>>,
        pages: std::sync::Mutex<std::collections::VecDeque<Vec<PaymentProviderEventSnapshot>>>,
    }

    #[async_trait]
    impl PaymentProviderEventReadPort for PagedEventReader {
        async fn find_processed_reversal_event(
            &self,
            _: rustok_api::PortContext,
            _: Uuid,
        ) -> Result<Option<PaymentProviderEventSnapshot>, rustok_api::PortError> {
            unreachable!("worker scan cannot use point lookup")
        }
        async fn list_processed_reversal_page(
            &self,
            request: ProcessedPaymentReversalPageRequest,
        ) -> Result<Vec<PaymentProviderEventSnapshot>, rustok_api::PortError> {
            self.calls.lock().unwrap().push(request);
            Ok(self.pages.lock().unwrap().pop_front().unwrap())
        }
    }

    fn event_row(id: u128, tenant: Uuid, marketplace: bool) -> PaymentProviderEventSnapshot {
        PaymentProviderEventSnapshot {
            id: Uuid::from_u128(id),
            tenant_id: tenant,
            provider_id: "manual".into(),
            delivery_id: format!("delivery-{id}"),
            idempotency_key: format!("replay-{id}"),
            signature_verified: true,
            status: rustok_payment_ports::PROVIDER_EVENT_PROCESSED.into(),
            event_type: Some(REFUND_COMPLETED_EVENT.into()),
            external_reference: None,
            event_metadata: Some(if marketplace {
                serde_json::json!({"marketplace_reversal": {}})
            } else {
                serde_json::json!({})
            }),
            processed_at: Some(DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z").unwrap()),
        }
    }

    #[tokio::test]
    async fn selected_worker_advances_full_filtered_page_and_rejects_bad_proof() {
        use sea_orm::{ConnectionTrait, DatabaseBackend, Schema};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let backend = DatabaseBackend::Sqlite;
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(
            &schema.create_table_from_entity(
                crate::entities::marketplace_reversal_event_inbox::Entity,
            ),
        ))
        .await
        .unwrap();
        db.execute_raw(backend.build(&schema.create_table_from_entity(
            crate::entities::marketplace_reversal_adaptation_failure::Entity,
        )))
        .await
        .unwrap();
        let tenant = Uuid::new_v4();
        let first: Vec<_> = (1..=MAX_ADAPT_ITEMS)
            .map(|id| event_row(id as u128, tenant, false))
            .collect();
        let expected_cursor = (
            first.last().unwrap().processed_at.unwrap(),
            first.last().unwrap().id,
        );
        let second = event_row(MAX_ADAPT_ITEMS as u128 + 1, tenant, true);
        let reader = PagedEventReader {
            calls: Default::default(),
            pages: std::sync::Mutex::new([first, vec![second.clone()]].into()),
        };
        assert_eq!(
            select_pending_reversal_candidates(&db, Some(&reader), 1)
                .await
                .unwrap(),
            vec![second.clone()]
        );
        let calls = reader.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].after, Some(expected_cursor));
        drop(calls);
        let malformed = PagedEventReader {
            calls: Default::default(),
            pages: std::sync::Mutex::new([vec![second.clone(), second]].into()),
        };
        let disconnected = DatabaseConnection::default();
        assert!(matches!(
            select_pending_reversal_candidates(&disconnected, Some(&malformed), 1).await,
            Err(
                MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead { retryable: false }
            )
        ));
        assert!(matches!(
            select_pending_reversal_candidates(&disconnected, None, 1).await,
            Err(MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead { retryable: true })
        ));
    }
}
