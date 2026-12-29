use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, PortError};
use rustok_payment_ports::{
    PaymentAdminReadPort, PaymentCollectionResponse, ReadPaymentCollectionProjectionRequest,
    ReadRefundProjectionRequest, RefundResponse, validate_payment_collection_projection_response,
    validate_refund_projection_response,
};
use std::time::Duration;
use uuid::Uuid;

pub(super) fn payment_read_context(
    tenant_id: Uuid,
    correlation_id: impl Into<String>,
    causation_id: Uuid,
    locale: Option<&str>,
    channel: Option<&str>,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service(rustok_payment_ports::PAYMENT_REVERSAL_EVENT_READER_ACTOR),
        locale.unwrap_or(PLATFORM_FALLBACK_LOCALE),
        correlation_id.into(),
    )
    .with_causation_id(causation_id.to_string())
    .with_deadline(Duration::from_secs(5));
    match channel {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

fn owner_unavailable() -> PortError {
    PortError::unavailable(
        "payment.marketplace_read_unavailable",
        "Selected Payment read capability is unavailable",
    )
}

fn bounded_owner_failure(error: PortError) -> PortError {
    PortError::new(
        error.kind,
        "payment.marketplace_read_failed",
        "Selected Payment owner could not confirm marketplace financial facts",
        error.retryable,
    )
}

pub(super) async fn read_collection(
    owner: Option<&dyn PaymentAdminReadPort>,
    context: PortContext,
    tenant_id: Uuid,
    collection_id: Uuid,
) -> Result<PaymentCollectionResponse, PortError> {
    if tenant_id.is_nil() || collection_id.is_nil() || context.tenant_id != tenant_id.to_string() {
        return Err(PortError::validation(
            "payment.marketplace_scope_invalid",
            "Payment read scope is invalid",
        ));
    }
    let request = ReadPaymentCollectionProjectionRequest { collection_id };
    let response = owner
        .ok_or_else(owner_unavailable)?
        .read_payment_collection_projection(context, request.clone())
        .await
        .map_err(bounded_owner_failure)?;
    validate_payment_collection_projection_response(tenant_id, &request, &response)?;
    Ok(response)
}

pub(super) async fn read_refund(
    owner: Option<&dyn PaymentAdminReadPort>,
    context: PortContext,
    tenant_id: Uuid,
    refund_id: Uuid,
) -> Result<RefundResponse, PortError> {
    if tenant_id.is_nil() || refund_id.is_nil() || context.tenant_id != tenant_id.to_string() {
        return Err(PortError::validation(
            "payment.marketplace_scope_invalid",
            "Payment read scope is invalid",
        ));
    }
    let request = ReadRefundProjectionRequest { refund_id };
    let response = owner
        .ok_or_else(owner_unavailable)?
        .read_refund_projection(context, request.clone())
        .await
        .map_err(bounded_owner_failure)?;
    validate_refund_projection_response(tenant_id, &request, &response)?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use rust_decimal::Decimal;
    use rustok_payment_ports::{
        ListPaymentCollectionProjectionsRequest, ListRefundProjectionsRequest,
        PaymentCollectionProjectionPage, RefundProjectionPage,
    };
    use std::sync::Mutex;

    struct SelectedReader {
        collection: Result<PaymentCollectionResponse, PortError>,
        refund: Result<RefundResponse, PortError>,
        seen: Mutex<Vec<(PortContext, Uuid)>>,
    }

    #[async_trait::async_trait]
    impl PaymentAdminReadPort for SelectedReader {
        async fn list_payment_collection_projections(
            &self,
            _: PortContext,
            _: ListPaymentCollectionProjectionsRequest,
        ) -> Result<PaymentCollectionProjectionPage, PortError> {
            panic!("financial workflow must use an exact collection ID")
        }
        async fn read_payment_collection_projection(
            &self,
            context: PortContext,
            request: ReadPaymentCollectionProjectionRequest,
        ) -> Result<PaymentCollectionResponse, PortError> {
            self.seen
                .lock()
                .unwrap()
                .push((context, request.collection_id));
            self.collection.clone()
        }
        async fn list_refund_projections(
            &self,
            _: PortContext,
            _: ListRefundProjectionsRequest,
        ) -> Result<RefundProjectionPage, PortError> {
            panic!("financial workflow must use an exact refund ID")
        }
        async fn read_refund_projection(
            &self,
            context: PortContext,
            request: ReadRefundProjectionRequest,
        ) -> Result<RefundResponse, PortError> {
            self.seen.lock().unwrap().push((context, request.refund_id));
            self.refund.clone()
        }
    }

    fn fixtures() -> (PaymentCollectionResponse, RefundResponse) {
        let now = Utc::now();
        let tenant = Uuid::new_v4();
        let collection_id = Uuid::new_v4();
        let refund = RefundResponse {
            id: Uuid::new_v4(),
            tenant_id: tenant,
            payment_collection_id: collection_id,
            status: "refunded".into(),
            currency_code: "USD".into(),
            amount: Decimal::ONE,
            reason: None,
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
            refunded_at: Some(now),
            cancelled_at: None,
        };
        let collection = PaymentCollectionResponse {
            id: collection_id,
            tenant_id: tenant,
            cart_id: Some(Uuid::new_v4()),
            order_id: Some(Uuid::new_v4()),
            customer_id: None,
            status: "captured".into(),
            currency_code: "USD".into(),
            amount: Decimal::new(2, 0),
            authorized_amount: Decimal::new(2, 0),
            captured_amount: Decimal::new(2, 0),
            refunded_amount: Decimal::ONE,
            provider_id: Some("manual".into()),
            cancellation_reason: None,
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
            authorized_at: Some(now),
            captured_at: Some(now),
            cancelled_at: None,
            payments: vec![],
            refunds: vec![refund.clone()],
        };
        (collection, refund)
    }

    #[tokio::test]
    async fn marketplace_reads_exact_selected_collection_and_refund() {
        let (collection, refund) = fixtures();
        let tenant = collection.tenant_id;
        let event = Uuid::new_v4();
        let context =
            payment_read_context(tenant, "marketplace-test", event, Some("ru"), Some("web"));
        let selected = SelectedReader {
            collection: Ok(collection.clone()),
            refund: Ok(refund.clone()),
            seen: Default::default(),
        };
        assert_eq!(
            read_collection(Some(&selected), context.clone(), tenant, collection.id)
                .await
                .unwrap()
                .id,
            collection.id
        );
        assert_eq!(
            read_refund(Some(&selected), context.clone(), tenant, refund.id)
                .await
                .unwrap()
                .id,
            refund.id
        );
        let seen = selected.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        for ((actual, id), expected_id) in seen.iter().zip([collection.id, refund.id]) {
            assert_eq!(*id, expected_id);
            assert_eq!(actual.tenant_id, tenant.to_string());
            assert_eq!(
                actual.actor,
                PortActor::service(rustok_payment_ports::PAYMENT_REVERSAL_EVENT_READER_ACTOR)
            );
            assert_eq!(actual.locale, "ru");
            assert_eq!(actual.channel.as_deref(), Some("web"));
            assert_eq!(
                actual.causation_id.as_deref(),
                Some(event.to_string().as_str())
            );
            assert_eq!(actual.deadline_ms, Some(5000));
        }
    }

    #[tokio::test]
    async fn marketplace_reads_refuse_withdrawal_substitution_and_private_owner_errors() {
        let (collection, refund) = fixtures();
        let tenant = collection.tenant_id;
        let context = payment_read_context(tenant, "marketplace-test", Uuid::new_v4(), None, None);
        assert!(
            read_collection(None, context.clone(), tenant, collection.id)
                .await
                .unwrap_err()
                .retryable
        );
        assert!(
            read_refund(None, context.clone(), tenant, refund.id)
                .await
                .unwrap_err()
                .retryable
        );
        for forged in [
            PaymentCollectionResponse {
                tenant_id: Uuid::new_v4(),
                ..collection.clone()
            },
            PaymentCollectionResponse {
                id: Uuid::new_v4(),
                ..collection.clone()
            },
            PaymentCollectionResponse {
                refunds: vec![RefundResponse {
                    payment_collection_id: Uuid::new_v4(),
                    ..refund.clone()
                }],
                ..collection.clone()
            },
        ] {
            let selected = SelectedReader {
                collection: Ok(forged),
                refund: Ok(refund.clone()),
                seen: Default::default(),
            };
            let error = read_collection(Some(&selected), context.clone(), tenant, collection.id)
                .await
                .unwrap_err();
            assert!(!error.retryable);
            assert_eq!(error.code, "payment.projection_unverified");
        }
        for forged in [
            RefundResponse {
                tenant_id: Uuid::new_v4(),
                ..refund.clone()
            },
            RefundResponse {
                id: Uuid::new_v4(),
                ..refund.clone()
            },
            RefundResponse {
                payment_collection_id: Uuid::nil(),
                ..refund.clone()
            },
        ] {
            let selected = SelectedReader {
                collection: Ok(collection.clone()),
                refund: Ok(forged),
                seen: Default::default(),
            };
            assert!(
                !read_refund(Some(&selected), context.clone(), tenant, refund.id)
                    .await
                    .unwrap_err()
                    .retryable
            );
        }
        let selected = SelectedReader {
            collection: Err(PortError::unavailable(
                "private.endpoint",
                "private storage detail",
            )),
            refund: Err(PortError::conflict(
                "private.refund",
                "private storage detail",
            )),
            seen: Default::default(),
        };
        let error = read_collection(Some(&selected), context.clone(), tenant, collection.id)
            .await
            .unwrap_err();
        assert!(error.retryable);
        assert_eq!(error.code, "payment.marketplace_read_failed");
        assert!(!error.message.contains("private"));
        let error = read_refund(Some(&selected), context, tenant, refund.id)
            .await
            .unwrap_err();
        assert!(!error.retryable);
        assert!(!error.message.contains("private"));
    }
    fn event_snapshot(
        tenant: Uuid,
        event_type: &str,
        metadata: serde_json::Value,
    ) -> rustok_payment_ports::PaymentProviderEventSnapshot {
        rustok_payment_ports::PaymentProviderEventSnapshot {
            id: Uuid::new_v4(),
            tenant_id: tenant,
            provider_id: "manual".into(),
            delivery_id: "test-delivery".into(),
            idempotency_key: "test-replay".into(),
            signature_verified: true,
            status: rustok_payment_ports::PROVIDER_EVENT_PROCESSED.into(),
            event_type: Some(event_type.into()),
            external_reference: Some("test-reference".into()),
            event_metadata: Some(metadata),
            processed_at: Some(Utc::now().fixed_offset()),
        }
    }

    #[tokio::test]
    async fn paid_provider_event_cannot_create_inbox_from_foreign_selected_collection() {
        use super::super::{
            MarketplaceFinancialRuntime, MarketplacePaidEventInboxError,
            MarketplaceProviderPaidEventAdapter, MarketplaceProviderPaidEventAdapterError,
        };
        let (mut collection, refund) = fixtures();
        let tenant = collection.tenant_id;
        let collection_id = collection.id;
        collection.tenant_id = Uuid::new_v4();
        let event = event_snapshot(
            tenant,
            "payment.captured",
            serde_json::json!({
                "collection_id": collection_id, "amount": "2", "currency_code": "USD",
            }),
        );
        // A disconnected DB makes any native fallback or inbox write fail.
        let db = sea_orm::DatabaseConnection::default();
        let bus = rustok_test_utils::mock_non_durable_event_bus();
        let runtime = MarketplaceFinancialRuntime::in_process(db.clone(), bus.clone());
        let selected = MarketplaceProviderPaidEventAdapter::new(
            db,
            bus,
            runtime.ledger_port(),
            None,
            Some(std::sync::Arc::new(SelectedReader {
                collection: Ok(collection),
                refund: Ok(refund),
                seen: Default::default(),
            })),
        );
        assert!(matches!(
            selected.ingest_provider_event(&event).await,
            Err(MarketplaceProviderPaidEventAdapterError::Inbox(
                MarketplacePaidEventInboxError::PaymentOwnerRead { retryable: false }
            ))
        ));
    }

    #[tokio::test]
    async fn reversal_refund_requires_same_selected_collection_receipt_before_inbox() {
        use super::super::{
            MarketplaceFinancialRuntime, MarketplaceProviderReversalEventAdapterError,
        };
        let (mut collection, refund) = fixtures();
        let tenant = collection.tenant_id;
        // The refund read says it completed; the selected collection fails to
        // attest that same receipt. No reversal inbox or ledger may be written.
        collection.refunds.clear();
        let event = event_snapshot(
            tenant,
            "refund.completed",
            serde_json::json!({
                "refund_id": refund.id, "amount": "1", "currency_code": "USD",
                "marketplace_reversal": {
                    "source_id": refund.id, "order_id": collection.order_id.unwrap(),
                    "occurred_at": Utc::now().to_rfc3339(), "currency_code": "USD",
                    "currency_exponent": 2, "lines": []
                }
            }),
        );
        let db = sea_orm::DatabaseConnection::default();
        let runtime = MarketplaceFinancialRuntime::in_process(
            db.clone(),
            rustok_test_utils::mock_non_durable_event_bus(),
        )
        .with_payment_read(Some(std::sync::Arc::new(SelectedReader {
            collection: Ok(collection),
            refund: Ok(refund),
            seen: Default::default(),
        })));
        let adapter = runtime.provider_reversal_event_adapter(db);
        assert!(matches!(adapter.ingest_provider_event(&event).await,
            Err(MarketplaceProviderReversalEventAdapterError::Validation(message))
                if message == "selected collection does not attest the completed refund"
        ));
    }

    #[tokio::test]
    async fn selected_reversal_observer_rejects_mismatched_callback_before_owner_read() {
        use super::super::MarketplaceFinancialRuntime;
        use rustok_payment_ports::{
            PaymentProviderEventContext, PaymentProviderProcessedEventObserver,
            PaymentProviderWebhookResult,
        };
        let db = sea_orm::DatabaseConnection::default();
        let adapter = MarketplaceFinancialRuntime::in_process(
            db.clone(),
            rustok_test_utils::mock_non_durable_event_bus(),
        )
        .with_payment_read(None)
        .provider_reversal_event_adapter(db);
        let context = PaymentProviderEventContext {
            event_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            provider_id: "manual".into(),
            delivery_id: "delivery".into(),
            idempotency_key: "replay".into(),
        };
        let event = PaymentProviderWebhookResult {
            provider_id: "foreign-provider-sensitive-value".into(),
            delivery_id: context.delivery_id.clone(),
            replay_key: context.idempotency_key.clone(),
            event_type: "refund.completed".into(),
            external_reference: None,
            metadata: serde_json::json!({"marketplace_reversal": {}}),
        };
        let failure = adapter.observe(context, event).await.unwrap_err();
        assert_eq!(failure.code, "marketplace_reversal_adapter.validation");
        assert!(!failure.retryable);
        assert!(!failure.message.contains("foreign-provider-sensitive-value"));
    }
}
