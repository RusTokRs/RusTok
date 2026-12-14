use std::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
    time::Duration,
};

use rustok_api::{PortActor, PortContext, PortError};
use rustok_email_ports::{
    EmailDeliveryPort, EmailDeliveryReceipt, EmailDeliveryRequest, EmailProviderMode,
    require_email_delivery_policy,
};

struct LocalDelivery;

#[async_trait::async_trait]
impl EmailDeliveryPort for LocalDelivery {
    async fn send_transactional_email(
        &self,
        context: PortContext,
        request: EmailDeliveryRequest,
    ) -> Result<EmailDeliveryReceipt, PortError> {
        require_email_delivery_policy(&context)?;
        assert_eq!(request.template_id, "partner/receipt");
        Ok(EmailDeliveryReceipt {
            accepted: true,
            provider_mode: EmailProviderMode::DisabledNoop,
        })
    }
}

fn immediate<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the in-memory adapter does not schedule work"),
    }
}

#[test]
fn a_consumer_can_supply_a_provider_without_linking_the_email_engine() {
    let provider: &dyn EmailDeliveryPort = &LocalDelivery;
    let context = PortContext::new("tenant-a", PortActor::service("partner"), "en", "receipt")
        .with_idempotency_key("receipt-123");
    let request = EmailDeliveryRequest {
        template_id: "partner/receipt".to_owned(),
        locale: "en".to_owned(),
        to: "buyer@example.test".to_owned(),
        vars: serde_json::json!({"private": "order-123"}),
    };
    let error = immediate(provider.send_transactional_email(context.clone(), request.clone()))
        .expect_err("a write without a deadline is rejected");
    assert_eq!(error.code, "email.deadline_required");

    let debug = format!("{request:?}");
    assert!(!debug.contains("buyer@example.test"));
    assert!(!debug.contains("order-123"));
    let receipt = immediate(
        provider.send_transactional_email(context.with_deadline(Duration::from_secs(1)), request),
    )
    .expect("the provider accepts a bounded write");
    assert!(receipt.accepted);
    assert_eq!(receipt.provider_mode, EmailProviderMode::DisabledNoop);
}
