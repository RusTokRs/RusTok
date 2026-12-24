use rustok_core::EventTransport;
use rustok_events::{ContractEventEnvelope, DomainEvent, EventEnvelope};
use rustok_test_utils::{MockEventBus, MockEventTransport};
use uuid::Uuid;

fn created(node_id: Uuid) -> DomainEvent {
    DomainEvent::NodeCreated {
        node_id,
        kind: "post".into(),
        author_id: None,
    }
}

#[tokio::test]
async fn attempts_acceptance_and_receipt_are_distinct() {
    let bus = MockEventBus::new();
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let node = Uuid::new_v4();

    assert!(bus.publish(tenant, Some(actor), created(node)).is_err());
    assert_eq!(bus.event_count(), 1);
    assert!(bus.accepted_envelopes().is_empty());

    let mut receiver = bus.subscribe();
    bus.clone()
        .publish(tenant, Some(actor), created(node))
        .unwrap();
    let received = receiver.recv().await.unwrap();
    let accepted = bus.accepted_envelopes();
    assert_eq!(accepted.len(), 1);
    assert_eq!(received.id, accepted[0].id);
    assert_eq!(received.tenant_id, tenant);
    assert_eq!(received.actor_id, Some(actor));
    assert_ne!(bus.attempted_envelopes()[0].id, received.id);
    assert_eq!(bus.events_for_tenant(tenant).len(), 2);
    assert!(MockEventBus::new().is_empty());
    bus.clone().clear();
    assert!(bus.is_empty());
    assert!(bus.accepted_envelopes().is_empty());
}

#[tokio::test]
async fn domain_and_contract_streams_keep_order_identity_and_tenant_isolation() {
    let transport = MockEventTransport::new();
    let clone = transport.clone();
    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let first = EventEnvelope::new(tenant_a, Some(actor), created(Uuid::new_v4()));
    let second = EventEnvelope::new(tenant_b, None, created(Uuid::new_v4()));
    let third = EventEnvelope::new(tenant_a, None, created(Uuid::new_v4()));
    let contract_a =
        ContractEventEnvelope::new(tenant_a, Some(actor), created(Uuid::new_v4())).unwrap();
    let contract_b = ContractEventEnvelope::new(tenant_b, None, created(Uuid::new_v4())).unwrap();
    clone.publish(first.clone()).await.unwrap();
    clone.publish_contract(contract_a.clone()).await.unwrap();
    transport.publish(second.clone()).await.unwrap();
    transport
        .publish_contract(contract_b.clone())
        .await
        .unwrap();
    transport.publish(third.clone()).await.unwrap();

    assert_eq!(transport.event_count(), 5);
    assert_eq!(transport.events_of_type("NodeCreated").len(), 3);
    assert_eq!(transport.events_of_type(first.event_type.as_str()).len(), 3);
    assert_eq!(
        transport.contract_events_of_type(contract_a.event_type()),
        vec![contract_a.clone(), contract_b]
    );
    let roots = transport.domain_events_for_tenant(tenant_a);
    assert_eq!(
        roots.iter().map(|e| e.id).collect::<Vec<_>>(),
        vec![first.id, third.id]
    );
    assert_eq!(roots[0].actor_id, Some(actor));
    assert_eq!(roots[0].tenant_id, tenant_a);
    assert_eq!(
        transport.contract_events_for_tenant(tenant_a),
        vec![contract_a]
    );
    assert_eq!(
        transport.domain_events_for_tenant(tenant_b)[0].id,
        second.id
    );
    assert!(MockEventTransport::new().is_empty());
    clone.clear();
    assert!(transport.is_empty());
    assert!(transport.recorded_contract_events().is_empty());
    assert!(transport.recorded_domain_events().is_empty());
}

// Database/process-only consumers can disable the compatibility fallback
// without changing the shared event recorder or any production transport.
#[tokio::test]
async fn mock_transactional_fallback_matches_requested_feature() {
    use rustok_core::Error;
    use rustok_test_utils::{mock_transactional_event_bus, setup_test_db};
    use sea_orm::TransactionTrait;

    let db = setup_test_db().await;
    let txn = db.begin().await.unwrap();
    let result = mock_transactional_event_bus()
        .publish_in_tx(&txn, Uuid::new_v4(), None, created(Uuid::new_v4()))
        .await;
    if cfg!(feature = "test-transport-fallback") {
        assert!(
            result.is_ok(),
            "the explicit test compatibility mode accepts a mock publication"
        );
    } else {
        assert!(
            matches!(result, Err(Error::Validation(message)) if message.starts_with("event transport does not support owner-transaction writes"))
        );
    }
    txn.rollback().await.unwrap();
}
