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

// The selected Core graph, not the recorder, controls the old non-durable
// publish-in-transaction profile. Strict append/write-once never fall back.
#[tokio::test]
async fn mock_transactional_fallback_matches_requested_feature() {
    use rustok_core::{
        Error,
        events::{
            ContractEventWriteOnceError, ReliabilityLevel, TransactionalEventBus,
            TransactionalEventWriter,
        },
    };
    use rustok_test_utils::{mock_transactional_event_bus, setup_test_db};
    use sea_orm::TransactionTrait;
    use std::sync::Arc;

    let db = setup_test_db().await;
    let txn = db.begin().await.unwrap();
    let transport = Arc::new(MockEventTransport::new());
    let bus = TransactionalEventBus::new(transport.clone());
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    assert!(!transport.supports_transactional_writes());
    assert_eq!(bus.reliability_level(), Some(ReliabilityLevel::InMemory));

    let root = bus
        .publish_in_tx_with_envelope_id(&txn, tenant, Some(actor), created(Uuid::new_v4()))
        .await;
    let contract = bus
        .publish_contract_in_tx_with_envelope_id(&txn, tenant, Some(actor), created(Uuid::new_v4()))
        .await;
    let helper = mock_transactional_event_bus();
    assert_eq!(helper.reliability_level(), Some(ReliabilityLevel::InMemory));
    let helper_result = helper
        .publish_in_tx(&txn, tenant, Some(actor), created(Uuid::new_v4()))
        .await;
    let expected_count = if cfg!(feature = "test-transport-fallback") {
        let root_id = root.expect("explicit fallback accepts only a mock publication");
        let contract_id = contract.expect("explicit fallback accepts only a mock publication");
        helper_result.unwrap();
        assert_eq!(transport.recorded_domain_events()[0].id, root_id);
        assert_eq!(transport.recorded_contract_events()[0].id(), contract_id);
        2
    } else {
        for result in [root.map(|_| ()), contract.map(|_| ()), helper_result] {
            assert!(
                matches!(result, Err(Error::Validation(message)) if message.starts_with("event transport does not support owner-transaction writes"))
            );
        }
        0
    };
    assert_eq!(transport.event_count(), expected_count);

    // Even an explicitly fallback-enabled test must not fake a strict write.
    let strict_root = EventEnvelope::new(tenant, Some(actor), created(Uuid::new_v4()));
    let strict_contract =
        ContractEventEnvelope::new(tenant, Some(actor), created(Uuid::new_v4())).unwrap();
    for result in [
        bus.write_event(&txn, strict_root).await,
        bus.append_contract_in_tx(&txn, tenant, Some(actor), created(Uuid::new_v4()))
            .await,
    ] {
        assert!(
            matches!(result, Err(Error::Validation(message)) if message.starts_with("event transport does not support owner-transaction writes"))
        );
    }
    assert_eq!(
        bus.publish_contract_once_in_tx(&txn, strict_contract).await,
        Err(ContractEventWriteOnceError::Unavailable)
    );
    assert_eq!(transport.event_count(), expected_count);
    txn.rollback().await.unwrap();
    // Explicit fallback accepts in-memory data *before* commit and cannot
    // undo it on rollback. The default strict profile records nothing.
    assert_eq!(transport.event_count(), expected_count);
    for record in transport.recorded_domain_events() {
        assert_eq!(record.tenant_id, tenant);
        assert_eq!(record.actor_id, Some(actor));
    }
    for record in transport.recorded_contract_events() {
        assert_eq!(record.tenant_id(), tenant);
        assert_eq!(record.actor_id(), Some(actor));
    }
}
