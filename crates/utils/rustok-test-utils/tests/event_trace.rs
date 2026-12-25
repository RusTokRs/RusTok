//! Dedicated process for assertions about the process-global tracing callsite cache.
//! Do not add unrelated tests using a different global subscriber here.

use rustok_events::DomainEvent;
use rustok_test_utils::MockEventBus;
use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
    span::{Attributes, Id, Record},
};
use uuid::Uuid;

#[derive(Default)]
struct Fields(Vec<String>);

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.0.push(format!("{}={value:?}", field.name()));
    }
}

struct Capture {
    events: Arc<Mutex<Vec<Vec<String>>>>,
    next_span: AtomicU64,
}

impl Subscriber for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(self.next_span.fetch_add(1, Ordering::Relaxed))
    }

    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        self.events.lock().unwrap().push(fields.0);
    }

    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[test]
fn rejected_publication_trace_does_not_format_payload() {
    let events = Arc::new(Mutex::new(Vec::new()));
    // Only this integration binary changes the process-wide dispatcher. The
    // parallel library suite is deliberately not sharing its callsite cache.
    tracing::subscriber::set_global_default(Capture {
        events: Arc::clone(&events),
        next_span: AtomicU64::new(1),
    })
    .expect("dedicated trace test must own the global dispatcher");

    let secret = "private-observation-fixture";
    let bus = MockEventBus::new();
    let failure = bus
        .publish(
            Uuid::new_v4(),
            None,
            DomainEvent::NodeCreated {
                node_id: Uuid::new_v4(),
                kind: secret.into(),
                author_id: None,
            },
        )
        .unwrap_err();

    let captured = events.lock().unwrap();
    let rejected = captured
        .iter()
        .filter(|fields| {
            fields
                .iter()
                .any(|field| field.contains("Event publication has no subscribers"))
        })
        .collect::<Vec<_>>();
    assert_eq!(rejected.len(), 1, "must capture the actual rejection trace");
    assert!(
        rejected[0]
            .iter()
            .any(|field| field.contains("event_type") && field.contains("node.created"))
    );
    assert!(
        captured
            .iter()
            .flatten()
            .all(|field| !field.contains(secret)),
        "trace exposed fixture payload"
    );
    assert!(!format!("{failure:?} {failure}").contains(secret));
    assert_eq!(bus.event_count(), 1);
    assert!(bus.accepted_envelopes().is_empty());
}
