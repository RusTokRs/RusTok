use std::sync::Arc;

use sea_orm::DatabaseConnection;
use thiserror::Error;

use super::marketplace_provider_reversal_event_adapter::select_pending_reversal_candidates;
use super::{
    MarketplaceProviderReversalAdaptFailure, MarketplaceProviderReversalAdaptReport,
    MarketplaceProviderReversalEventAdapter, MarketplaceProviderReversalEventAdapterError,
    MarketplaceReversalAdaptationFailureError, MarketplaceReversalAdaptationFailureJournal,
};

use rustok_payment_ports::{PAYMENT_REVERSAL_EVENT_PAGE_LIMIT, PaymentProviderEventReadPort};

#[derive(Debug, Error)]
pub enum MarketplaceProviderReversalBackfillError {
    #[error(transparent)]
    Adapter(#[from] MarketplaceProviderReversalEventAdapterError),
    #[error(transparent)]
    FailureJournal(#[from] MarketplaceReversalAdaptationFailureError),
    #[error(transparent)]
    Database(#[from] sea_orm::DbErr),
}

pub type MarketplaceProviderReversalBackfillResult<T> =
    Result<T, MarketplaceProviderReversalBackfillError>;

pub struct MarketplaceProviderReversalBackfillService {
    db: DatabaseConnection,
    adapter: MarketplaceProviderReversalEventAdapter,
    event_read: Option<Arc<dyn PaymentProviderEventReadPort>>,
    failures: MarketplaceReversalAdaptationFailureJournal,
}

impl MarketplaceProviderReversalBackfillService {
    pub fn new(
        db: DatabaseConnection,
        financial_port: Arc<dyn rustok_marketplace_ports::MarketplaceFinancialCommandPort>,
        payment_read: Option<Arc<dyn rustok_payment_ports::PaymentAdminReadPort>>,
        event_read: Option<Arc<dyn PaymentProviderEventReadPort>>,
    ) -> Self {
        Self {
            event_read,
            adapter: MarketplaceProviderReversalEventAdapter::new(
                db.clone(),
                financial_port,
                payment_read,
            ),
            failures: MarketplaceReversalAdaptationFailureJournal::new(db.clone()),
            db,
        }
    }

    pub fn failure_journal(&self) -> &MarketplaceReversalAdaptationFailureJournal {
        &self.failures
    }

    pub async fn adapt_pending(
        &self,
        limit: u64,
    ) -> MarketplaceProviderReversalBackfillResult<MarketplaceProviderReversalAdaptReport> {
        let candidates = select_pending_reversal_candidates(
            &self.db,
            self.event_read.as_deref(),
            limit.clamp(1, PAYMENT_REVERSAL_EVENT_PAGE_LIMIT),
        )
        .await?;

        let mut report = MarketplaceProviderReversalAdaptReport {
            selected: candidates.len(),
            ..Default::default()
        };
        for event in candidates {
            match self.adapter.ingest_provider_event(&event).await {
                Ok(Some(_)) => {
                    self.failures
                        .mark_resolved(event.tenant_id, event.id)
                        .await?;
                    report.adapted += 1;
                }
                Ok(None) => {
                    self.failures
                        .mark_resolved(event.tenant_id, event.id)
                        .await?;
                    report.ignored += 1;
                }
                Err(error) => {
                    let retryable = error.retryable();
                    let safe_message = safe_reversal_adapter_message(&error);
                    self.failures
                        .record_failure(&event, error.code(), safe_message, retryable)
                        .await?;
                    report.failed += 1;
                    report
                        .failures
                        .push(MarketplaceProviderReversalAdaptFailure {
                            provider_event_id: event.id,
                            retryable,
                            message: safe_message.to_string(),
                        });
                }
            }
        }
        Ok(report)
    }
}

pub(super) fn safe_reversal_adapter_message(
    error: &MarketplaceProviderReversalEventAdapterError,
) -> &'static str {
    match error {
        MarketplaceProviderReversalEventAdapterError::Ineligible(_) => {
            "Payment provider event is not eligible for marketplace reversal adaptation"
        }
        MarketplaceProviderReversalEventAdapterError::Validation(_) => {
            "Normalized marketplace reversal facts require operator review"
        }
        MarketplaceProviderReversalEventAdapterError::PaymentOwnerRead { .. } => {
            "Payment owner could not confirm marketplace reversal facts"
        }
        MarketplaceProviderReversalEventAdapterError::Inbox(_) => {
            "Marketplace reversal inbox could not accept the normalized event"
        }
        MarketplaceProviderReversalEventAdapterError::Database(_) => {
            "Marketplace reversal adaptation storage is unavailable"
        }
    }
}
