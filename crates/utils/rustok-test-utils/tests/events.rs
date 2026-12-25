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

#[tokio::test]
async fn public_event_recorder_debug_redacts_payloads_and_identities() {
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let node = Uuid::new_v4();
    let secret = "private-observation-fixture";
    let rejected_secret = "private-rejected-fixture";
    let event = DomainEvent::NodeCreated {
        node_id: node,
        kind: secret.into(),
        author_id: Some(actor),
    };
    let transport = MockEventTransport::new();
    let root = EventEnvelope::new(tenant, Some(actor), event.clone());
    let contract = ContractEventEnvelope::new(tenant, Some(actor), event.clone()).unwrap();
    transport.publish(root.clone()).await.unwrap();
    transport.publish_contract(contract.clone()).await.unwrap();

    let bus = MockEventBus::new();
    let rejected = DomainEvent::NodeCreated {
        node_id: node,
        kind: rejected_secret.into(),
        author_id: Some(actor),
    };
    assert!(bus.publish(tenant, Some(actor), rejected).is_err());
    let _receiver = bus.subscribe();
    bus.publish(tenant, Some(actor), event.clone()).unwrap();

    for diagnostic in [format!("{transport:?}"), format!("{transport:#?}")] {
        assert!(diagnostic.contains("domain_count: 1"));
        assert!(diagnostic.contains("contract_count: 1"));
        for sensitive in [
            secret.to_owned(),
            tenant.to_string(),
            actor.to_string(),
            node.to_string(),
            root.id.to_string(),
            contract.id().to_string(),
        ] {
            assert!(
                !diagnostic.contains(&sensitive),
                "transport Debug disclosed sensitive data"
            );
        }
    }
    for diagnostic in [format!("{bus:?}"), format!("{bus:#?}")] {
        assert!(diagnostic.contains("attempted_count: 2"));
        assert!(diagnostic.contains("accepted_count: 1"));
        for sensitive in [
            secret.to_owned(),
            rejected_secret.to_owned(),
            tenant.to_string(),
            actor.to_string(),
            node.to_string(),
            bus.attempted_envelopes()[0].id.to_string(),
            bus.accepted_envelopes()[0].id.to_string(),
        ] {
            assert!(
                !diagnostic.contains(&sensitive),
                "bus Debug disclosed sensitive data"
            );
        }
    }

    // Redacting diagnostics does not alter the actual evidence or prevent
    // deliberate, typed payload inspection.
    assert_eq!(transport.recorded_domain_events()[0].event, event);
    assert_eq!(transport.recorded_contract_events()[0], contract);
    assert_eq!(bus.accepted_envelopes()[0].event, event);
    assert_eq!(bus.attempted_envelopes().len(), 2);
}

// The compatibility path requires an explicitly named constructor and
// selected feature. The public default never falls back.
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
    #[cfg(feature = "test-transport-fallback")]
    let bus = TransactionalEventBus::new_with_test_fallback(transport.clone());
    #[cfg(not(feature = "test-transport-fallback"))]
    let bus = TransactionalEventBus::new_strict(transport.clone());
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
    assert!(matches!(helper_result, Err(Error::Validation(message))
        if message.starts_with("event transport does not support owner-transaction writes")));

    #[cfg(feature = "test-transport-fallback")]
    {
        let compatibility = rustok_test_utils::mock_non_durable_event_bus();
        assert_eq!(
            compatibility.reliability_level(),
            Some(ReliabilityLevel::InMemory)
        );
        compatibility
            .publish_in_tx(&txn, tenant, Some(actor), created(Uuid::new_v4()))
            .await
            .unwrap();
        compatibility
            .publish_contract_in_tx(&txn, tenant, Some(actor), created(Uuid::new_v4()))
            .await
            .unwrap();
    }
    let expected_count = if cfg!(feature = "test-transport-fallback") {
        let root_id = root.expect("explicit fallback accepts only a mock publication");
        let contract_id = contract.expect("explicit fallback accepts only a mock publication");
        assert_eq!(transport.recorded_domain_events()[0].id, root_id);
        assert_eq!(transport.recorded_contract_events()[0].id(), contract_id);
        2
    } else {
        for result in [root.map(|_| ()), contract.map(|_| ())] {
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

#[tokio::test]
async fn strict_fixture_rejects_transaction_fallback_even_when_enabled() {
    use rustok_core::{
        Error,
        events::{ContractEventWriteOnceError, TransactionalEventBus, TransactionalEventWriter},
    };
    use rustok_test_utils::{
        mock_transactional_event_bus, setup_test_db, strict_mock_transactional_event_bus,
    };
    use sea_orm::TransactionTrait;
    use std::sync::Arc;

    let db = setup_test_db().await;
    let txn = db.begin().await.unwrap();
    let transport = Arc::new(MockEventTransport::new());
    let strict = TransactionalEventBus::new_strict(transport.clone());
    let tenant = Uuid::new_v4();
    let actor = Some(Uuid::new_v4());
    let cause = Uuid::new_v4();
    for bus in [
        strict.clone(),
        strict_mock_transactional_event_bus(),
        mock_transactional_event_bus(),
    ] {
        for result in [
            bus.publish_in_tx(&txn, tenant, actor, created(Uuid::new_v4()))
                .await,
            bus.publish_in_tx_with_envelope_id(&txn, tenant, actor, created(Uuid::new_v4()))
                .await
                .map(|_| ()),
            bus.publish_contract_in_tx(&txn, tenant, actor, created(Uuid::new_v4()))
                .await,
            bus.publish_contract_in_tx_with_envelope_id(
                &txn,
                tenant,
                actor,
                created(Uuid::new_v4()),
            )
            .await
            .map(|_| ()),
            bus.publish_contract_in_tx_with_causation(
                &txn,
                tenant,
                actor,
                cause,
                created(Uuid::new_v4()),
            )
            .await,
            bus.publish_contract_in_tx_with_causation_and_envelope_id(
                &txn,
                tenant,
                actor,
                cause,
                created(Uuid::new_v4()),
            )
            .await
            .map(|_| ()),
            bus.append_contract_in_tx(&txn, tenant, actor, created(Uuid::new_v4()))
                .await,
            bus.write_event(
                &txn,
                EventEnvelope::new(tenant, actor, created(Uuid::new_v4())),
            )
            .await,
        ] {
            assert!(matches!(result, Err(Error::Validation(message))
                if message.starts_with("event transport does not support owner-transaction writes")));
        }
        let envelope = ContractEventEnvelope::new(tenant, actor, created(Uuid::new_v4())).unwrap();
        assert_eq!(
            bus.publish_contract_once_in_tx(&txn, envelope).await,
            Err(ContractEventWriteOnceError::Unavailable)
        );
    }
    assert!(transport.is_empty());
    txn.rollback().await.unwrap();
    assert!(transport.is_empty());

    // Strictness applies to in-transaction writes, not deliberate
    // non-transactional publication.
    let accepted = strict
        .publish_with_envelope_id(tenant, actor, created(Uuid::new_v4()))
        .await
        .unwrap();
    assert_eq!(transport.event_count(), 1);
    assert_eq!(transport.recorded_domain_events()[0].id, accepted);
}

#[tokio::test]
async fn malformed_envelopes_cannot_be_recorded_as_accepted() {
    use rustok_core::Error;

    let transport = MockEventTransport::new();
    let tenant = Uuid::new_v4();
    let valid = EventEnvelope::new(tenant, None, created(Uuid::new_v4()));
    let secret = "synthetic-unregistered-event-name";
    let mut invalid_name = valid.clone();
    invalid_name.event_type = secret.into();
    let mut invalid_version = valid.clone();
    invalid_version.schema_version = 0;
    let mut invalid_identity = valid.clone();
    invalid_identity.tenant_id = Uuid::nil();
    let invalid_payload = EventEnvelope::new(tenant, None, created(Uuid::nil()));
    for envelope in [
        invalid_name,
        invalid_version,
        invalid_identity,
        invalid_payload,
    ] {
        let error = transport.publish(envelope).await.unwrap_err();
        assert!(matches!(&error, Error::Validation(_)));
        assert!(!format!("{error:?} {error}").contains(secret));
        assert!(transport.is_empty());
    }

    let valid_contract = ContractEventEnvelope::new(tenant, None, created(Uuid::new_v4())).unwrap();
    let original = serde_json::to_value(&valid_contract).unwrap();
    for (field, value) in [
        ("event_type", serde_json::json!(secret)),
        ("schema_version", serde_json::json!(0)),
        ("correlation_id", serde_json::json!(Uuid::nil())),
    ] {
        let mut wire = original.clone();
        wire[field] = value;
        let envelope: ContractEventEnvelope = serde_json::from_value(wire).unwrap();
        let error = transport.publish_contract(envelope).await.unwrap_err();
        assert!(matches!(&error, Error::Validation(_)));
        assert!(!format!("{error:?} {error}").contains(secret));
        assert!(transport.is_empty());
    }

    transport.publish(valid.clone()).await.unwrap();
    transport
        .publish_contract(valid_contract.clone())
        .await
        .unwrap();
    assert_eq!(transport.recorded_domain_events()[0].id, valid.id);
    assert_eq!(transport.recorded_contract_events(), vec![valid_contract]);
}

#[tokio::test]
async fn dispatch_fence_rejection_and_cancellation_leave_no_record() {
    use rustok_core::{
        Error,
        events::{EventDispatchFence, with_event_dispatch_fence},
    };
    use std::sync::{Arc, Mutex};
    use tokio::sync::Notify;

    struct Fence {
        checked: Mutex<Vec<String>>,
        allow: bool,
        pending: Option<Arc<Notify>>,
    }

    #[async_trait::async_trait]
    impl EventDispatchFence for Fence {
        async fn check(&self, id: &str) -> rustok_core::Result<()> {
            self.checked.lock().unwrap().push(id.to_owned());
            if let Some(entered) = &self.pending {
                entered.notify_one();
                std::future::pending::<()>().await;
            }
            if self.allow {
                Ok(())
            } else {
                Err(Error::Validation("synthetic revoked admission".into()))
            }
        }
    }

    let transport = MockEventTransport::new();
    let tenant = Uuid::new_v4();
    let root = EventEnvelope::new(tenant, None, created(Uuid::new_v4()));
    let contract = ContractEventEnvelope::new(tenant, None, created(Uuid::new_v4())).unwrap();
    let denied = Arc::new(Fence {
        checked: Mutex::new(Vec::new()),
        allow: false,
        pending: None,
    });
    for result in [
        with_event_dispatch_fence(denied.clone(), transport.publish(root.clone())).await,
        with_event_dispatch_fence(denied.clone(), transport.publish_contract(contract.clone()))
            .await,
    ] {
        assert!(
            matches!(result, Err(Error::Validation(message)) if message == "synthetic revoked admission")
        );
    }
    assert_eq!(
        *denied.checked.lock().unwrap(),
        vec![root.id.to_string(), contract.id().to_string()]
    );
    assert!(transport.is_empty());

    let entered = Arc::new(Notify::new());
    let waiting = Arc::new(Fence {
        checked: Mutex::new(Vec::new()),
        allow: true,
        pending: Some(entered.clone()),
    });
    let worker_transport = transport.clone();
    let worker_root = root.clone();
    let worker = tokio::spawn(async move {
        with_event_dispatch_fence(waiting, worker_transport.publish(worker_root)).await
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
        .await
        .expect("fence was actually reached");
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    assert!(transport.is_empty());

    let allowed = Arc::new(Fence {
        checked: Mutex::new(Vec::new()),
        allow: true,
        pending: None,
    });
    with_event_dispatch_fence(allowed.clone(), transport.publish(root.clone()))
        .await
        .unwrap();
    with_event_dispatch_fence(
        allowed.clone(),
        transport.publish_contract(contract.clone()),
    )
    .await
    .unwrap();
    assert_eq!(
        *allowed.checked.lock().unwrap(),
        vec![root.id.to_string(), contract.id().to_string()]
    );
    assert_eq!(transport.event_count(), 2);
}

#[tokio::test]
async fn compound_canonical_names_have_compatible_fixture_aliases() {
    let event = DomainEvent::UserLoggedIn {
        user_id: Uuid::new_v4(),
    };
    let tenant = Uuid::new_v4();
    let transport = MockEventTransport::new();
    transport
        .publish(EventEnvelope::new(tenant, None, event.clone()))
        .await
        .unwrap();
    let bus = MockEventBus::new();
    let _receiver = bus.subscribe();
    bus.publish(tenant, None, event.clone()).unwrap();
    for selector in ["user.logged_in", "UserLoggedIn", "UserLogged_in"] {
        assert!(transport.has_event_of_type(selector));
        assert!(bus.has_event_of_type(selector));
        assert_eq!(transport.events_of_type(selector), vec![event.clone()]);
        assert_eq!(bus.events_of_type(selector), vec![event.clone()]);
    }
    assert!(!transport.has_event_of_type("UserLoggedOut"));
    assert!(!bus.has_event_of_type("UserLoggedOut"));
}

#[test]
fn concurrent_bus_acceptance_preserves_attempt_identity_and_real_receipts() {
    use std::{
        sync::{Arc, Barrier},
        thread,
    };
    let bus = MockEventBus::with_capacity(16);
    let mut receiver = bus.subscribe();
    let tenant = Uuid::new_v4();
    let barrier = Arc::new(Barrier::new(8));
    let workers = (0..8)
        .map(|_| {
            let bus = bus.clone();
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                bus.publish(tenant, None, created(Uuid::new_v4())).unwrap();
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        worker.join().unwrap();
    }
    let attempted = bus
        .attempted_envelopes()
        .iter()
        .map(|e| e.id)
        .collect::<Vec<_>>();
    let accepted = bus
        .accepted_envelopes()
        .iter()
        .map(|e| e.id)
        .collect::<Vec<_>>();
    assert_eq!(attempted.len(), 8);
    // Recorder order is attempt admission, not the subscriber's wire order.
    assert_eq!(attempted, accepted);
    let receipts = (0..8)
        .map(|_| receiver.try_recv().unwrap().id)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(receipts.len(), 8);
    assert!(attempted.iter().all(|id| receipts.contains(id)));
    assert!(matches!(
        receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}
