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
    bus: MockEventBus,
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
        if fields
            .0
            .iter()
            .any(|field| field.contains("Event publication has no subscribers"))
        {
            assert_eq!(self.bus.event_count(), 1);
            assert!(self.bus.accepted_envelopes().is_empty());
        }
        if fields
            .0
            .iter()
            .any(|field| field.contains("Event published successfully"))
        {
            // A synchronous subscriber is caller code. It may inspect or
            // clear the recorder while Core is between send and return.
            assert_eq!(self.bus.event_count(), 2);
            assert!(self.bus.accepted_envelopes().is_empty());
            self.bus.clear();
        }
        self.events.lock().unwrap().push(fields.0);
    }

    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[test]
fn rejected_publication_trace_does_not_format_payload() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let bus = MockEventBus::new();
    // Only this integration binary changes the process-wide dispatcher. The
    // parallel library suite is deliberately not sharing its callsite cache.
    tracing::subscriber::set_global_default(Capture {
        events: Arc::clone(&events),
        next_span: AtomicU64::new(1),
        bus: bus.clone(),
    })
    .expect("dedicated trace test must own the global dispatcher");

    let secret = "private-observation-fixture";
    let failure = publish_with_deadline(bus.clone(), secret).unwrap_err();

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
    drop(captured);

    let mut receiver = bus.subscribe();
    publish_with_deadline(bus.clone(), secret).unwrap();
    // Clearing during the synchronous success trace cannot resurrect the
    // old attempt when publish returns, and it cannot undo actual delivery.
    assert!(bus.is_empty());
    assert!(bus.accepted_envelopes().is_empty());
    let received = receiver.try_recv().unwrap();
    assert_eq!(received.event.event_type(), "node.created");
    assert!(matches!(
        receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}

fn publish_with_deadline(bus: MockEventBus, secret: &'static str) -> rustok_core::Result<()> {
    use std::{sync::mpsc, thread, time::Duration};
    let (finished, result) = mpsc::channel();
    let worker = thread::spawn(move || {
        finished
            .send(bus.publish(
                Uuid::new_v4(),
                None,
                DomainEvent::NodeCreated {
                    node_id: Uuid::new_v4(),
                    kind: secret.into(),
                    author_id: None,
                },
            ))
            .unwrap();
    });
    // Fail rather than hang the suite if a recorder lock crosses a trace callback.
    let outcome = result
        .recv_timeout(Duration::from_secs(5))
        .expect("trace callback must not deadlock the recorder");
    worker.join().unwrap();
    outcome
}
