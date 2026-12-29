use std::sync::Arc;
use std::time::Duration;

use crate::{PaymentError, PaymentProviderEventJournal};
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_payment_ports::{
    PAYMENT_REVERSAL_CHARGEBACK_COMPLETED, PAYMENT_REVERSAL_REFUND_COMPLETED,
    PaymentProviderEventReadPort, PaymentProviderEventSnapshot,
    ProcessedPaymentReversalPageRequest, validate_payment_reversal_lookup_context,
    validate_processed_payment_reversal_lookup, validate_processed_payment_reversal_page,
    validate_processed_payment_reversal_page_request,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

struct InProcessPaymentProviderEventReadPort {
    journal: PaymentProviderEventJournal,
}

pub fn in_process_payment_provider_event_read_port(
    db: DatabaseConnection,
) -> Arc<dyn PaymentProviderEventReadPort> {
    Arc::new(InProcessPaymentProviderEventReadPort {
        journal: PaymentProviderEventJournal::new(db),
    })
}

fn bounded_error(error: PaymentError) -> PortError {
    match error {
        PaymentError::Database(_) => PortError::unavailable(
            "payment.reversal_event_storage_unavailable",
            "Payment recovery read unavailable",
        ),
        _ => PortError::conflict(
            "payment.reversal_event_read_conflict",
            "Payment recovery read could not confirm the event",
        ),
    }
}

fn read_timeout() -> PortError {
    PortError::timeout(
        "payment.reversal_event_read_timeout",
        "Payment reversal recovery read exceeded its deadline",
    )
}

#[async_trait]
impl PaymentProviderEventReadPort for InProcessPaymentProviderEventReadPort {
    async fn find_processed_reversal_event(
        &self,
        context: PortContext,
        event_id: Uuid,
    ) -> Result<Option<PaymentProviderEventSnapshot>, PortError> {
        let tenant_id = validate_payment_reversal_lookup_context(&context, event_id)?;
        let deadline = context
            .deadline_ms
            .filter(|ms| *ms > 0)
            .ok_or_else(read_timeout)?;
        let event = tokio::time::timeout(
            Duration::from_millis(deadline.min(30_000)),
            self.journal.find_snapshot(tenant_id, event_id),
        )
        .await
        .map_err(|_| read_timeout())?
        .map_err(bounded_error)?;
        if let Some(event) = &event {
            validate_processed_payment_reversal_lookup(tenant_id, event_id, event)?;
        }
        Ok(event)
    }

    async fn list_processed_reversal_page(
        &self,
        request: ProcessedPaymentReversalPageRequest,
    ) -> Result<Vec<PaymentProviderEventSnapshot>, PortError> {
        validate_processed_payment_reversal_page_request(&request)?;
        let events = tokio::time::timeout(
            Duration::from_secs(5),
            self.journal.list_processed_events_by_types(
                &[
                    PAYMENT_REVERSAL_REFUND_COMPLETED,
                    PAYMENT_REVERSAL_CHARGEBACK_COMPLETED,
                ],
                request.after,
                request.limit,
            ),
        )
        .await
        .map_err(|_| read_timeout())?
        .map_err(bounded_error)?;
        validate_processed_payment_reversal_page(&request, &events)?;
        Ok(events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::provider_event;
    use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor};
    use rustok_payment_ports::{
        PAYMENT_REVERSAL_EVENT_READER_ACTOR, PROVIDER_EVENT_PROCESSED, PROVIDER_EVENT_PROCESSING,
    };
    use sea_orm::{ActiveModelTrait, ConnectionTrait, DatabaseBackend, Schema};

    #[tokio::test]
    async fn owner_native_reader_proves_exact_tenant_and_keyset_page() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let backend = DatabaseBackend::Sqlite;
        db.execute_raw(
            backend.build(&Schema::new(backend).create_table_from_entity(provider_event::Entity)),
        )
        .await
        .unwrap();
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z").unwrap();
        for (id, tenant_id, status, event_type, verified) in [
            (
                1,
                tenant,
                PROVIDER_EVENT_PROCESSED,
                PAYMENT_REVERSAL_REFUND_COMPLETED,
                true,
            ),
            (
                2,
                other,
                PROVIDER_EVENT_PROCESSED,
                PAYMENT_REVERSAL_CHARGEBACK_COMPLETED,
                true,
            ),
            (
                3,
                tenant,
                PROVIDER_EVENT_PROCESSING,
                PAYMENT_REVERSAL_REFUND_COMPLETED,
                true,
            ),
            (
                4,
                tenant,
                PROVIDER_EVENT_PROCESSED,
                "payment.captured",
                true,
            ),
            (
                5,
                tenant,
                PROVIDER_EVENT_PROCESSED,
                PAYMENT_REVERSAL_REFUND_COMPLETED,
                false,
            ),
        ] {
            let row = provider_event::Model {
                id: Uuid::from_u128(id),
                tenant_id,
                provider_id: "manual".into(),
                delivery_id: format!("delivery-{id}"),
                idempotency_key: format!("replay-{id}"),
                payload_hash: "fixture".into(),
                signature_verified: verified,
                status: status.into(),
                event_type: Some(event_type.into()),
                external_reference: None,
                event_metadata: Some(serde_json::json!({})),
                attempt_count: 1,
                lease_owner: None,
                lease_expires_at: None,
                error_code: None,
                error_message: None,
                received_at: at,
                updated_at: at,
                processed_at: Some(at),
            };
            provider_event::ActiveModel::from(row)
                .insert(&db)
                .await
                .unwrap();
        }
        let selected = in_process_payment_provider_event_read_port(db);
        let context = |tenant_id: Uuid| {
            PortContext::new(
                tenant_id.to_string(),
                PortActor::service(PAYMENT_REVERSAL_EVENT_READER_ACTOR),
                PLATFORM_FALLBACK_LOCALE,
                "test-event-read",
            )
            .with_deadline(Duration::from_secs(2))
        };
        let first = selected
            .list_processed_reversal_page(ProcessedPaymentReversalPageRequest {
                after: None,
                limit: 1,
            })
            .await
            .unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].id, Uuid::from_u128(1));
        let second = selected
            .list_processed_reversal_page(ProcessedPaymentReversalPageRequest {
                after: Some((at, first[0].id)),
                limit: 10,
            })
            .await
            .unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].id, Uuid::from_u128(2));
        assert_eq!(
            selected
                .find_processed_reversal_event(context(tenant), first[0].id)
                .await
                .unwrap(),
            Some(first[0].clone())
        );
        assert!(
            selected
                .find_processed_reversal_event(context(other), first[0].id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            selected
                .find_processed_reversal_event(context(tenant), Uuid::from_u128(3))
                .await
                .is_err()
        );
    }
}
