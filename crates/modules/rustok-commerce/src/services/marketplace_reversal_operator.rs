use std::sync::Arc;

use chrono::{DateTime, FixedOffset, Utc};
use rustok_marketplace_ports::MarketplaceFinancialCommandPort;
use rustok_payment_ports::{
    PaymentProviderEventReadPort, validate_processed_payment_reversal_lookup,
};
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect,
    sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::entities::{marketplace_reversal_adaptation_failure, marketplace_reversal_event_inbox};

use super::{
    MarketplaceProviderReversalEventAdapter, MarketplaceProviderReversalEventAdapterError,
    MarketplaceReversalAdaptationFailureError, MarketplaceReversalAdaptationFailureJournal,
    MarketplaceReversalAdaptationFailureStatus, MarketplaceReversalEventInboxError,
    MarketplaceReversalEventInboxService, MarketplaceReversalEventStatus,
    MarketplaceReversalEventSweepFailure, MarketplaceReversalEventSweepReport,
    marketplace_provider_reversal_backfill::safe_reversal_adapter_message,
};

const MAX_OPERATOR_ITEMS: u64 = 100;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarketplaceReversalEventOperatorView {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub provider_event_id: Uuid,
    pub event_source: String,
    pub event_id: String,
    pub reversal_kind: String,
    pub source_id: Uuid,
    pub order_id: Uuid,
    pub payment_collection_id: Uuid,
    pub occurred_at: DateTime<FixedOffset>,
    pub currency_code: String,
    pub currency_exponent: i16,
    pub total_amount: i64,
    pub line_count: usize,
    pub status: String,
    pub attempt_count: i32,
    pub reversal_id: Option<Uuid>,
    pub ledger_transaction_id: Option<Uuid>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub created_at: DateTime<FixedOffset>,
    pub updated_at: DateTime<FixedOffset>,
    pub processed_at: Option<DateTime<FixedOffset>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarketplaceReversalAdaptationFailureOperatorView {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub provider_event_id: Uuid,
    pub event_source: String,
    pub event_id: String,
    pub event_type: String,
    pub status: String,
    pub retryable: bool,
    pub attempt_count: i32,
    pub last_error_code: String,
    pub last_error_message: String,
    pub next_retry_at: Option<DateTime<FixedOffset>>,
    pub created_at: DateTime<FixedOffset>,
    pub updated_at: DateTime<FixedOffset>,
    pub resolved_at: Option<DateTime<FixedOffset>>,
}

#[derive(Debug, Error)]
pub enum MarketplaceReversalOperatorError {
    #[error("marketplace reversal operator request is invalid: {0}")]
    Validation(String),
    #[error("marketplace reversal operator conflict: {0}")]
    Conflict(String),
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
    #[error(transparent)]
    Inbox(#[from] MarketplaceReversalEventInboxError),
    #[error(transparent)]
    AdaptationFailure(#[from] MarketplaceReversalAdaptationFailureError),
    #[error(transparent)]
    Adapter(#[from] MarketplaceProviderReversalEventAdapterError),
}

pub type MarketplaceReversalOperatorResult<T> = Result<T, MarketplaceReversalOperatorError>;

pub struct MarketplaceReversalOperatorService {
    db: DatabaseConnection,
    inbox: MarketplaceReversalEventInboxService,
    failures: MarketplaceReversalAdaptationFailureJournal,
    adapter: MarketplaceProviderReversalEventAdapter,
    event_read: Option<Arc<dyn PaymentProviderEventReadPort>>,
}

impl MarketplaceReversalOperatorService {
    pub fn new(
        db: DatabaseConnection,
        financial_port: Arc<dyn MarketplaceFinancialCommandPort>,
        payment_read: Option<Arc<dyn rustok_payment_ports::PaymentAdminReadPort>>,
        event_read: Option<Arc<dyn PaymentProviderEventReadPort>>,
    ) -> Self {
        Self {
            event_read,
            inbox: MarketplaceReversalEventInboxService::new(db.clone(), financial_port.clone()),
            failures: MarketplaceReversalAdaptationFailureJournal::new(db.clone()),
            adapter: MarketplaceProviderReversalEventAdapter::new(
                db.clone(),
                financial_port,
                payment_read,
            ),
            db,
        }
    }

    pub async fn get_event(
        &self,
        tenant_id: Uuid,
        inbox_id: Uuid,
    ) -> MarketplaceReversalOperatorResult<MarketplaceReversalEventOperatorView> {
        validate_identity(tenant_id, inbox_id)?;
        tracing::debug!(
            tenant_id = %tenant_id,
            inbox_id = %inbox_id,
            "MarketplaceReversalOperatorService::get_event entry"
        );
        self.get_model(tenant_id, inbox_id)
            .await
            .and_then(map_event)
    }

    pub async fn list_operator_review(
        &self,
        tenant_id: Uuid,
        limit: u64,
    ) -> MarketplaceReversalOperatorResult<Vec<MarketplaceReversalEventOperatorView>> {
        if tenant_id.is_nil() {
            return Err(MarketplaceReversalOperatorError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            limit = limit,
            "MarketplaceReversalOperatorService::list_operator_review entry"
        );
        let models = marketplace_reversal_event_inbox::Entity::find()
            .filter(marketplace_reversal_event_inbox::Column::TenantId.eq(tenant_id))
            .filter(
                marketplace_reversal_event_inbox::Column::Status
                    .eq(MarketplaceReversalEventStatus::OperatorReview.as_str()),
            )
            .order_by_asc(marketplace_reversal_event_inbox::Column::UpdatedAt)
            .order_by_asc(marketplace_reversal_event_inbox::Column::Id)
            .limit(limit.clamp(1, MAX_OPERATOR_ITEMS))
            .all(&self.db)
            .await?;
        models.into_iter().map(map_event).collect()
    }

    pub async fn retry_event(
        &self,
        tenant_id: Uuid,
        inbox_id: Uuid,
    ) -> MarketplaceReversalOperatorResult<MarketplaceReversalEventOperatorView> {
        validate_identity(tenant_id, inbox_id)?;
        tracing::debug!(
            tenant_id = %tenant_id,
            inbox_id = %inbox_id,
            "MarketplaceReversalOperatorService::retry_event entry"
        );
        let now = Utc::now().fixed_offset();
        let update = marketplace_reversal_event_inbox::Entity::update_many()
            .col_expr(
                marketplace_reversal_event_inbox::Column::Status,
                Expr::value(MarketplaceReversalEventStatus::RetryableError.as_str()),
            )
            .col_expr(
                marketplace_reversal_event_inbox::Column::LastErrorCode,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                marketplace_reversal_event_inbox::Column::LastErrorMessage,
                Expr::value(Option::<String>::None),
            )
            .col_expr(
                marketplace_reversal_event_inbox::Column::UpdatedAt,
                Expr::value(now),
            )
            .filter(marketplace_reversal_event_inbox::Column::TenantId.eq(tenant_id))
            .filter(marketplace_reversal_event_inbox::Column::Id.eq(inbox_id))
            .filter(
                marketplace_reversal_event_inbox::Column::Status
                    .eq(MarketplaceReversalEventStatus::OperatorReview.as_str()),
            )
            .filter(marketplace_reversal_event_inbox::Column::ReversalId.is_null())
            .filter(marketplace_reversal_event_inbox::Column::LedgerTransactionId.is_null())
            .exec(&self.db)
            .await?;
        if update.rows_affected == 0 {
            return Err(MarketplaceReversalOperatorError::Conflict(format!(
                "reversal inbox row {inbox_id} is not safely retryable from operator_review"
            )));
        }
        self.inbox.process(tenant_id, inbox_id).await?;
        self.get_event(tenant_id, inbox_id).await
    }

    pub async fn get_adaptation_failure(
        &self,
        tenant_id: Uuid,
        failure_id: Uuid,
    ) -> MarketplaceReversalOperatorResult<MarketplaceReversalAdaptationFailureOperatorView> {
        validate_identity(tenant_id, failure_id)?;
        tracing::debug!(
            tenant_id = %tenant_id,
            failure_id = %failure_id,
            "MarketplaceReversalOperatorService::get_adaptation_failure entry"
        );
        self.failures
            .get(tenant_id, failure_id)
            .await
            .map(map_adaptation_failure)
            .map_err(Into::into)
    }

    pub async fn list_adaptation_failures_operator_review(
        &self,
        tenant_id: Uuid,
        limit: u64,
    ) -> MarketplaceReversalOperatorResult<Vec<MarketplaceReversalAdaptationFailureOperatorView>>
    {
        if tenant_id.is_nil() {
            return Err(MarketplaceReversalOperatorError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            limit = limit,
            "MarketplaceReversalOperatorService::list_adaptation_failures_operator_review entry"
        );
        self.failures
            .list_operator_review(tenant_id, limit)
            .await
            .map(|items| items.into_iter().map(map_adaptation_failure).collect())
            .map_err(Into::into)
    }

    pub async fn retry_adaptation_failure(
        &self,
        tenant_id: Uuid,
        failure_id: Uuid,
    ) -> MarketplaceReversalOperatorResult<MarketplaceReversalAdaptationFailureOperatorView> {
        validate_identity(tenant_id, failure_id)?;
        tracing::debug!(
            tenant_id = %tenant_id,
            failure_id = %failure_id,
            "MarketplaceReversalOperatorService::retry_adaptation_failure entry"
        );
        let failure = self.failures.get(tenant_id, failure_id).await?;
        if failure.status == MarketplaceReversalAdaptationFailureStatus::Resolved.as_str() {
            return Err(MarketplaceReversalOperatorError::Conflict(format!(
                "adaptation failure {failure_id} is already resolved"
            )));
        }
        let reader = self.event_read.as_deref().ok_or(
            MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead { retryable: true },
        )?;
        let context = super::marketplace_payment_read::payment_read_context(
            tenant_id,
            format!("marketplace-reversal-retry:{failure_id}"),
            failure.provider_event_id,
            None,
            None,
        );
        let event = reader
            .find_processed_reversal_event(context, failure.provider_event_id)
            .await
            .map_err(
                |error| MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead {
                    retryable: error.retryable,
                },
            )?
            .ok_or_else(|| {
                MarketplaceReversalOperatorError::Conflict(
                    "Payment provider event was not found".to_string(),
                )
            })?;
        validate_processed_payment_reversal_lookup(tenant_id, failure.provider_event_id, &event)
            .map_err(
                |_| MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead {
                    retryable: false,
                },
            )?;
        if event.provider_id.trim() != failure.event_source
            || event.delivery_id.trim() != failure.event_id
            || event.event_type.as_deref() != Some(failure.event_type.as_str())
            || !event.event_metadata.as_ref().is_some_and(
                super::marketplace_provider_reversal_event_adapter::has_marketplace_reversal,
            )
        {
            return Err(MarketplaceReversalOperatorError::Conflict(
                "Payment provider event does not match saved reversal failure".to_string(),
            ));
        }
        self.failures.reset_for_retry(tenant_id, failure_id).await?;
        match self.adapter.ingest_provider_event(&event).await {
            Ok(_) => {
                self.failures
                    .mark_resolved(tenant_id, failure.provider_event_id)
                    .await?;
                self.get_adaptation_failure(tenant_id, failure_id).await
            }
            Err(error) => {
                let safe_message = safe_reversal_adapter_message(&error);
                self.failures
                    .record_failure(&event, error.code(), safe_message, error.retryable())
                    .await?;
                Err(error.into())
            }
        }
    }

    pub async fn sweep_tenant(
        &self,
        tenant_id: Uuid,
        limit: u64,
    ) -> MarketplaceReversalOperatorResult<MarketplaceReversalEventSweepReport> {
        if tenant_id.is_nil() {
            return Err(MarketplaceReversalOperatorError::Validation(
                "tenant_id must not be nil".to_string(),
            ));
        }
        tracing::debug!(
            tenant_id = %tenant_id,
            limit = limit,
            "MarketplaceReversalOperatorService::sweep_tenant entry"
        );
        let now = Utc::now().fixed_offset();
        let recoverable = Condition::any()
            .add(marketplace_reversal_event_inbox::Column::Status.is_in([
                MarketplaceReversalEventStatus::Received.as_str(),
                MarketplaceReversalEventStatus::RetryableError.as_str(),
            ]))
            .add(
                Condition::all()
                    .add(
                        marketplace_reversal_event_inbox::Column::Status
                            .eq(MarketplaceReversalEventStatus::Processing.as_str()),
                    )
                    .add(marketplace_reversal_event_inbox::Column::LeaseExpiresAt.lte(now)),
            );
        let events = marketplace_reversal_event_inbox::Entity::find()
            .filter(marketplace_reversal_event_inbox::Column::TenantId.eq(tenant_id))
            .filter(recoverable)
            .order_by_asc(marketplace_reversal_event_inbox::Column::UpdatedAt)
            .order_by_asc(marketplace_reversal_event_inbox::Column::Id)
            .limit(limit.clamp(1, MAX_OPERATOR_ITEMS))
            .all(&self.db)
            .await?;
        let mut report = MarketplaceReversalEventSweepReport {
            selected: events.len(),
            ..Default::default()
        };
        for event in events {
            match self.inbox.process(tenant_id, event.id).await {
                Ok(_) => report.processed += 1,
                Err(error) => {
                    let retryable = error.retryable();
                    if retryable {
                        report.retryable_failures += 1;
                    } else {
                        report.operator_review_failures += 1;
                    }
                    report.failures.push(MarketplaceReversalEventSweepFailure {
                        inbox_id: event.id,
                        retryable,
                        message: error.to_string(),
                    });
                }
            }
        }
        Ok(report)
    }

    async fn get_model(
        &self,
        tenant_id: Uuid,
        inbox_id: Uuid,
    ) -> MarketplaceReversalOperatorResult<marketplace_reversal_event_inbox::Model> {
        marketplace_reversal_event_inbox::Entity::find_by_id(inbox_id)
            .filter(marketplace_reversal_event_inbox::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or_else(|| {
                MarketplaceReversalOperatorError::Conflict(format!(
                    "reversal inbox row {inbox_id} was not found"
                ))
            })
    }
}

fn validate_identity(tenant_id: Uuid, inbox_id: Uuid) -> MarketplaceReversalOperatorResult<()> {
    if tenant_id.is_nil() || inbox_id.is_nil() {
        return Err(MarketplaceReversalOperatorError::Validation(
            "tenant_id and inbox_id must not be nil".to_string(),
        ));
    }
    Ok(())
}

fn map_event(
    model: marketplace_reversal_event_inbox::Model,
) -> MarketplaceReversalOperatorResult<MarketplaceReversalEventOperatorView> {
    let line_count = model.lines_json.as_array().map(Vec::len).ok_or_else(|| {
        MarketplaceReversalOperatorError::Conflict(format!(
            "reversal inbox row {} has corrupt line evidence",
            model.id
        ))
    })?;
    Ok(MarketplaceReversalEventOperatorView {
        id: model.id,
        tenant_id: model.tenant_id,
        provider_event_id: model.provider_event_id,
        event_source: model.event_source,
        event_id: model.event_id,
        reversal_kind: model.reversal_kind,
        source_id: model.source_id,
        order_id: model.order_id,
        payment_collection_id: model.payment_collection_id,
        occurred_at: model.occurred_at,
        currency_code: model.currency_code,
        currency_exponent: model.currency_exponent,
        total_amount: model.total_amount,
        line_count,
        status: model.status,
        attempt_count: model.attempt_count,
        reversal_id: model.reversal_id,
        ledger_transaction_id: model.ledger_transaction_id,
        last_error_code: model.last_error_code,
        last_error_message: model.last_error_message,
        created_at: model.created_at,
        updated_at: model.updated_at,
        processed_at: model.processed_at,
    })
}

fn map_adaptation_failure(
    model: marketplace_reversal_adaptation_failure::Model,
) -> MarketplaceReversalAdaptationFailureOperatorView {
    MarketplaceReversalAdaptationFailureOperatorView {
        id: model.id,
        tenant_id: model.tenant_id,
        provider_event_id: model.provider_event_id,
        event_source: model.event_source,
        event_id: model.event_id,
        event_type: model.event_type,
        status: model.status,
        retryable: model.retryable,
        attempt_count: model.attempt_count,
        last_error_code: model.last_error_code,
        last_error_message: model.last_error_message,
        next_retry_at: model.next_retry_at,
        created_at: model.created_at,
        updated_at: model.updated_at,
        resolved_at: model.resolved_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_identity_rejects_nil_uuids() {
        assert!(validate_identity(Uuid::nil(), Uuid::new_v4()).is_err());
        assert!(validate_identity(Uuid::new_v4(), Uuid::nil()).is_err());
        assert!(validate_identity(Uuid::nil(), Uuid::nil()).is_err());
        assert!(validate_identity(Uuid::new_v4(), Uuid::new_v4()).is_ok());
    }

    struct PointReader(Option<rustok_payment_ports::PaymentProviderEventSnapshot>);
    #[async_trait::async_trait]
    impl PaymentProviderEventReadPort for PointReader {
        async fn find_processed_reversal_event(
            &self,
            _: rustok_api::PortContext,
            _: Uuid,
        ) -> Result<Option<rustok_payment_ports::PaymentProviderEventSnapshot>, rustok_api::PortError>
        {
            Ok(self.0.clone())
        }
        async fn list_processed_reversal_page(
            &self,
            _: rustok_payment_ports::ProcessedPaymentReversalPageRequest,
        ) -> Result<Vec<rustok_payment_ports::PaymentProviderEventSnapshot>, rustok_api::PortError>
        {
            unreachable!("operator cannot read cross-tenant page")
        }
    }

    #[tokio::test]
    async fn operator_does_not_reset_saved_failure_without_exact_processed_proof() {
        use rustok_payment_ports::{
            PAYMENT_REVERSAL_REFUND_COMPLETED, PROVIDER_EVENT_PROCESSED,
            PaymentProviderEventSnapshot,
        };
        use sea_orm::{ConnectionTrait, DatabaseBackend, Schema};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let backend = DatabaseBackend::Sqlite;
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(
            &schema.create_table_from_entity(marketplace_reversal_adaptation_failure::Entity),
        ))
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        let event = PaymentProviderEventSnapshot {
            id: Uuid::new_v4(),
            tenant_id,
            provider_id: "manual".into(),
            delivery_id: "delivery".into(),
            idempotency_key: "replay".into(),
            signature_verified: true,
            status: PROVIDER_EVENT_PROCESSED.into(),
            event_type: Some(PAYMENT_REVERSAL_REFUND_COMPLETED.into()),
            external_reference: None,
            event_metadata: Some(serde_json::json!({"marketplace_reversal": {}})),
            processed_at: Some(Utc::now().fixed_offset()),
        };
        let failures = MarketplaceReversalAdaptationFailureJournal::new(db.clone());
        let before = failures
            .record_failure(&event, "test.error", "operator review", false)
            .await
            .unwrap();
        let runtime = super::super::MarketplaceFinancialRuntime::in_process(
            db.clone(),
            rustok_test_utils::mock_non_durable_event_bus(),
        );
        let wrong_tenant = PaymentProviderEventSnapshot {
            tenant_id: Uuid::new_v4(),
            ..event.clone()
        };
        let wrong_id = PaymentProviderEventSnapshot {
            id: Uuid::new_v4(),
            ..event.clone()
        };
        let wrong_delivery = PaymentProviderEventSnapshot {
            delivery_id: "different".into(),
            ..event.clone()
        };
        let not_processed = PaymentProviderEventSnapshot {
            status: rustok_payment_ports::PROVIDER_EVENT_PROCESSING.into(),
            ..event.clone()
        };
        for reader in [
            None,
            Some(PointReader(None)),
            Some(PointReader(Some(wrong_tenant))),
            Some(PointReader(Some(wrong_id))),
            Some(PointReader(Some(wrong_delivery))),
            Some(PointReader(Some(not_processed))),
        ] {
            let selected = reader.map(|r| Arc::new(r) as Arc<dyn PaymentProviderEventReadPort>);
            let operator = runtime
                .clone()
                .with_payment_event_read(selected)
                .reversal_operator_service(db.clone());
            assert!(
                operator
                    .retry_adaptation_failure(tenant_id, before.id)
                    .await
                    .is_err()
            );
            assert_eq!(failures.get(tenant_id, before.id).await.unwrap(), before);
        }
    }
}
