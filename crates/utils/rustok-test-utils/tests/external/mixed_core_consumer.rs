// This independent consumer enables the compatibility feature on Core,
// but not on rustok-test-utils. The utility's default must remain strict.
use rustok_core::{Error, events::TransactionalEventBus};
use rustok_events::DomainEvent;
use rustok_test_utils::{
    MockEventTransport, mock_transactional_event_bus, setup_test_db,
    strict_mock_transactional_event_bus,
};
use sea_orm::TransactionTrait;
use std::sync::Arc;
use uuid::Uuid;

#[tokio::test]
async fn core_only_fallback_does_not_opt_default_utility_into_nondurable_writes() {
    let db = setup_test_db().await;
    let txn = db.begin().await.unwrap();
    let tenant = Uuid::new_v4();
    let event = || DomainEvent::NodeCreated {
        node_id: Uuid::new_v4(),
        kind: "observation-fixture".into(),
        author_id: None,
    };
    let recorder = Arc::new(MockEventTransport::new());
    let compatibility = TransactionalEventBus::new_with_test_fallback(recorder.clone());
    let strict = TransactionalEventBus::new_strict(recorder.clone());

    // A real positive witness that Core fallback is enabled in this graph.
    compatibility
        .publish_in_tx(&txn, tenant, None, event())
        .await
        .unwrap();
    assert_eq!(recorder.event_count(), 1);
    for bus in [
        strict,
        strict_mock_transactional_event_bus(),
        mock_transactional_event_bus(),
    ] {
        for result in [
            bus.publish_in_tx(&txn, tenant, None, event()).await,
            bus.publish_contract_in_tx(&txn, tenant, None, event())
                .await,
            bus.publish_contract_in_tx_with_causation(&txn, tenant, None, Uuid::new_v4(), event())
                .await,
        ] {
            assert!(matches!(result, Err(Error::Validation(message))
                if message.starts_with("event transport does not support owner-transaction writes")));
        }
    }
    txn.rollback().await.unwrap();
    // The explicit compatibility record survives rollback; none of the
    // strict writes added an event to the shared recorder.
    assert_eq!(recorder.event_count(), 1);
}
