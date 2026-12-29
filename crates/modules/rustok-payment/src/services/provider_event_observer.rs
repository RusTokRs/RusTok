use async_trait::async_trait;

use crate::providers::PaymentProviderWebhookResult;

use super::{
    PaymentDomainEventApplier, PaymentProviderEventApplier, PaymentProviderEventApplyError,
    PaymentProviderEventContext,
};

pub use rustok_payment_ports::{
    PaymentProviderEventObservers, PaymentProviderProcessedEventObserver,
};

#[derive(Clone)]
pub struct PaymentObservedDomainEventApplier {
    domain: PaymentDomainEventApplier,
    observers: PaymentProviderEventObservers,
}

impl PaymentObservedDomainEventApplier {
    pub fn new(db: sea_orm::DatabaseConnection, observers: PaymentProviderEventObservers) -> Self {
        Self {
            domain: PaymentDomainEventApplier::new(db),
            observers,
        }
    }
}

#[async_trait]
impl PaymentProviderEventApplier for PaymentObservedDomainEventApplier {
    async fn apply(
        &self,
        context: PaymentProviderEventContext,
        event: PaymentProviderWebhookResult,
    ) -> Result<(), PaymentProviderEventApplyError> {
        self.domain.apply(context.clone(), event.clone()).await?;
        self.observers.observe(context, event).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use uuid::Uuid;

    struct RecordingObserver {
        calls: Arc<Mutex<Vec<PaymentProviderEventContext>>>,
        fail_once: AtomicBool,
    }

    #[async_trait]
    impl PaymentProviderProcessedEventObserver for RecordingObserver {
        async fn observe(
            &self,
            context: PaymentProviderEventContext,
            _event: PaymentProviderWebhookResult,
        ) -> Result<(), PaymentProviderEventApplyError> {
            self.calls.lock().unwrap().push(context);
            if self.fail_once.swap(false, Ordering::SeqCst) {
                return Err(PaymentProviderEventApplyError::new(
                    "test.retry",
                    "Retry owner event",
                    true,
                ));
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn selected_observers_refuse_foreign_callback_and_preserve_exact_retry() {
        let context = PaymentProviderEventContext {
            event_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            provider_id: "manual".into(),
            delivery_id: "delivery".into(),
            idempotency_key: "replay".into(),
        };
        let event = PaymentProviderWebhookResult {
            provider_id: context.provider_id.clone(),
            delivery_id: context.delivery_id.clone(),
            external_reference: None,
            event_type: "refund.completed".into(),
            replay_key: context.idempotency_key.clone(),
            metadata: serde_json::json!({}),
        };
        let first = Arc::new(Mutex::new(Vec::new()));
        let second = Arc::new(Mutex::new(Vec::new()));
        let observers = PaymentProviderEventObservers::default()
            .with_observer(Arc::new(RecordingObserver {
                calls: first.clone(),
                fail_once: AtomicBool::new(true),
            }))
            .with_observer(Arc::new(RecordingObserver {
                calls: second.clone(),
                fail_once: AtomicBool::new(false),
            }));
        for foreign in [
            PaymentProviderWebhookResult {
                provider_id: "other".into(),
                ..event.clone()
            },
            PaymentProviderWebhookResult {
                delivery_id: "other".into(),
                ..event.clone()
            },
            PaymentProviderWebhookResult {
                replay_key: "other".into(),
                ..event.clone()
            },
        ] {
            let failure = observers
                .observe(context.clone(), foreign)
                .await
                .unwrap_err();
            assert!(!failure.retryable);
        }
        assert!(first.lock().unwrap().is_empty());
        assert!(second.lock().unwrap().is_empty());
        let failure = observers
            .observe(context.clone(), event.clone())
            .await
            .unwrap_err();
        assert!(failure.retryable);
        assert!(second.lock().unwrap().is_empty());
        observers.observe(context.clone(), event).await.unwrap();
        assert_eq!(
            *first.lock().unwrap(),
            vec![context.clone(), context.clone()]
        );
        assert_eq!(*second.lock().unwrap(), vec![context]);
    }
}
