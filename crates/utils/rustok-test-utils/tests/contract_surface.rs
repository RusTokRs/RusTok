#[test]
fn implementation_plan_tracks_contract_test_coverage() {
    let plan = include_str!("../docs/implementation-plan.md");
    assert!(
        plan.contains("Lock the public mock and fixture contract"),
        "implementation plan must include contract test checklist item"
    );
}

#[test]
fn recorder_history_does_not_hide_subscriber_capacity_loss() {
    use rustok_events::DomainEvent;
    use rustok_test_utils::MockEventBus;
    use tokio::sync::broadcast::error::TryRecvError;
    use uuid::Uuid;

    // Capacity belongs to the real broadcast channel, not recorder history.
    let bus = MockEventBus::with_capacity(1);
    let mut receiver = bus.subscribe();
    let tenant = Uuid::new_v4();
    for _ in 0..3 {
        bus.publish(
            tenant,
            None,
            DomainEvent::NodeCreated {
                node_id: Uuid::new_v4(),
                kind: "post".into(),
                author_id: None,
            },
        )
        .unwrap();
    }
    let history = bus.accepted_envelopes();
    assert_eq!(history.len(), 3);
    assert!(matches!(receiver.try_recv(), Err(TryRecvError::Lagged(2))));
    assert_eq!(receiver.try_recv().unwrap().id, history[2].id);
    assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    bus.clear();
    assert!(bus.is_empty());
}

#[tokio::test]
async fn failed_batch_records_only_its_admitted_prefix() {
    use rustok_core::{Error, EventTransport};
    use rustok_events::{DomainEvent, EventEnvelope};
    use rustok_test_utils::MockEventTransport;
    use uuid::Uuid;

    let make_envelope = || {
        EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::NodeCreated {
                node_id: Uuid::new_v4(),
                kind: "post".into(),
                author_id: None,
            },
        )
    };
    let first = make_envelope();
    let mut rejected = make_envelope();
    rejected.schema_version = 0;
    let last = make_envelope();
    let transport = MockEventTransport::new();
    let result = transport
        .publish_batch(vec![first.clone(), rejected, last.clone()])
        .await;
    assert!(matches!(result, Err(Error::Validation(_))));
    let history = transport.recorded_domain_events();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, first.id);
    transport.publish(last.clone()).await.unwrap();
    assert_eq!(transport.recorded_domain_events()[1].id, last.id);
}
