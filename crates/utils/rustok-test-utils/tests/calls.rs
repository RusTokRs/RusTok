use rustok_test_utils::calls::ExpectedCalls;
use std::time::Duration;
use uuid::Uuid;

#[test]
fn unexpected_and_unused_calls_cannot_be_hidden_by_a_successful_status() {
    let expectations = ExpectedCalls::new("fixture port", [("SYNTHETIC_SECRET", true)]);
    let error = expectations.recorder().take(&"unmatched").unwrap_err();
    assert!(!error.to_string().contains("SYNTHETIC_SECRET"));
    let error = expectations.finish().unwrap_err();
    assert!(error.to_string().contains("1 unused required call"));
    assert!(error.to_string().contains("1 unexpected call"));
}

#[test]
#[should_panic(expected = "1 unused required call")]
fn dropping_owner_detects_unconsumed_expectations() {
    let _expectations = ExpectedCalls::new("fixture port", [(1, true)]);
}

#[tokio::test(start_paused = true)]
async fn isolated_recorders_model_timeout_cancellation_and_stable_retry_identity() {
    let operation_id = Uuid::new_v4();
    let first = ExpectedCalls::new(
        "first client",
        [
            (operation_id, Duration::from_secs(5)),
            (operation_id, Duration::ZERO),
        ],
    );
    let second = ExpectedCalls::new("second client", [(operation_id, 7)]);
    let first_recorder = first.recorder();
    let second_recorder = second.recorder();
    let (timed_out, independent) = tokio::join!(
        tokio::time::timeout(Duration::from_secs(1), async {
            let delay = first_recorder.take(&operation_id).unwrap();
            tokio::time::sleep(delay).await;
        }),
        async { second_recorder.take(&operation_id).unwrap() },
    );
    assert!(timed_out.is_err());
    assert_eq!(independent, 7);
    let retry = first_recorder.clone().take(&operation_id).unwrap();
    assert!(retry.is_zero());
    first.finish().unwrap();
    second.finish().unwrap();
}

#[test]
fn escaped_recorder_is_closed_when_owner_unwinds() {
    let mut escaped = None;
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let owner = ExpectedCalls::new("fixture", [(1, 42)]);
        escaped = Some(owner.recorder());
        panic!("synthetic owner failure");
    }));
    assert!(unwind.is_err());
    let rejection = escaped.unwrap().take(&1).unwrap_err();
    assert_eq!(rejection.remaining(), 1);
    assert_eq!(rejection.unexpected(), 1);
    assert!(!rejection.is_poisoned());
}

#[test]
fn failed_teardown_does_not_poison_escaped_handles() {
    let owner = ExpectedCalls::new("fixture", [(1, 42)]);
    let recorder = owner.recorder();
    assert!(std::panic::catch_unwind(|| drop(owner)).is_err());
    let rejection = recorder.take(&1).unwrap_err();
    assert_eq!(rejection.remaining(), 1);
    assert!(!rejection.is_poisoned());
}

#[test]
fn poisoned_comparison_fails_closed_with_typed_diagnostics() {
    #[derive(Debug)]
    struct PanickingKey;
    impl PartialEq for PanickingKey {
        fn eq(&self, _: &Self) -> bool {
            panic!("synthetic comparison panic");
        }
    }
    let owner = ExpectedCalls::new("fixture", [(PanickingKey, 42)]);
    let recorder = owner.recorder();
    assert!(std::panic::catch_unwind(|| recorder.take(&PanickingKey)).is_err());
    let rejected = recorder.take(&PanickingKey).unwrap_err();
    assert!(rejected.is_poisoned());
    assert_eq!(rejected.remaining(), 1);
    let finish = owner.finish().unwrap_err();
    assert!(finish.is_poisoned());
    assert_eq!(finish.unexpected(), 1);
    assert!(finish.to_string().contains("recorder state poisoned"));
}

#[test]
fn concurrent_handles_consume_each_required_response_only_once() {
    use std::sync::{Arc, Barrier};
    let owner = ExpectedCalls::new("fixture", [(1, 42)]);
    let barrier = Arc::new(Barrier::new(8));
    let workers = (0..8)
        .map(|_| {
            let recorder = owner.recorder();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                recorder.take(&1)
            })
        })
        .collect::<Vec<_>>();
    let results = workers
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Ok(42)))
            .count(),
        1
    );
    let error = owner.finish().unwrap_err();
    assert_eq!(error.remaining(), 0);
    assert_eq!(error.unexpected(), 7);
    assert!(!error.is_poisoned());
}

#[test]
fn owner_unwind_closes_in_flight_comparison_without_waiting() {
    use std::{
        sync::{Arc, Mutex, mpsc},
        thread,
    };

    struct Key {
        entered: Option<mpsc::Sender<()>>,
        release: Arc<Mutex<mpsc::Receiver<()>>>,
    }
    impl PartialEq for Key {
        fn eq(&self, _: &Self) -> bool {
            self.entered.as_ref().unwrap().send(()).unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            true
        }
    }

    let (entered, comparing) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let blocked = Arc::new(Mutex::new(blocked));
    let owner = ExpectedCalls::new(
        "fixture",
        [(
            Key {
                entered: Some(entered),
                release: blocked.clone(),
            },
            42,
        )],
    );
    let recorder = owner.recorder();
    let caller = thread::spawn(move || {
        recorder.take(&Key {
            entered: None,
            release: blocked,
        })
    });
    comparing.recv_timeout(Duration::from_secs(5)).unwrap();
    let (closed, closure) = mpsc::channel();
    let owner_thread = thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let _owner = owner;
            panic!("synthetic owner unwind");
        }));
        closed.send(result.is_err()).unwrap();
    });
    // Unwind must close before the blocked caller is released.
    let closed_before_release = closure.recv_timeout(Duration::from_secs(2));
    release.send(()).unwrap();
    owner_thread.join().unwrap();
    let rejection = caller.join().unwrap().unwrap_err();
    assert!(closed_before_release.unwrap());
    assert_eq!(rejection.remaining(), 1);
    assert_eq!(rejection.unexpected(), 1);
    assert!(!rejection.is_poisoned());
}

#[test]
fn finished_owner_rejects_stale_handles() {
    let owner = ExpectedCalls::new("fixture", [(1, 42)]);
    let recorder = owner.recorder();
    assert_eq!(recorder.take(&1).unwrap(), 42);
    owner.finish().unwrap();
    let rejected = recorder.take(&1).unwrap_err();
    assert_eq!(rejected.remaining(), 0);
    assert_eq!(rejected.unexpected(), 1);
    assert!(!rejected.is_poisoned());
}

#[test]
fn matched_key_destructor_can_reenter_without_deadlocking() {
    use rustok_test_utils::calls::CallRecorder;
    use std::{cell::RefCell, rc::Rc, sync::mpsc, thread};

    struct Key(Option<Box<dyn FnOnce()>>);
    impl PartialEq for Key {
        fn eq(&self, _: &Self) -> bool {
            true
        }
    }
    impl Drop for Key {
        fn drop(&mut self) {
            if let Some(drop_hook) = self.0.take() {
                drop_hook();
            }
        }
    }

    let (finished, result) = mpsc::channel();
    let worker = thread::spawn(move || {
        let handle = Rc::new(RefCell::new(None::<CallRecorder<Key, i32>>));
        let hook_handle = handle.clone();
        let owner = ExpectedCalls::new(
            "fixture",
            [(
                Key(Some(Box::new(move || {
                    let error = hook_handle.borrow().as_ref().unwrap().reject();
                    assert_eq!(error.unexpected(), 1);
                    assert_eq!(error.remaining(), 0);
                }))),
                42,
            )],
        );
        let recorder = owner.recorder();
        *handle.borrow_mut() = Some(recorder.clone());
        assert_eq!(recorder.take(&Key(None)).unwrap(), 42);
        let error = owner.finish().unwrap_err();
        assert_eq!(error.unexpected(), 1);
        assert_eq!(error.remaining(), 0);
        finished.send(()).unwrap();
    });
    result
        .recv_timeout(Duration::from_secs(5))
        .expect("key destructor must not hold the recorder lock");
    worker.join().unwrap();
}

// Hooks deliberately violate ordinary equality purity. All fixtures are
// constructed in the worker: no Send/Sync bounds are added to public keys.
struct CallbackKey(Option<Box<dyn Fn()>>);

impl PartialEq for CallbackKey {
    fn eq(&self, _: &Self) -> bool {
        if let Some(compare) = &self.0 {
            compare();
        }
        true
    }
}

fn bounded_comparison_test(test: impl FnOnce() + Send + 'static) {
    use std::{sync::mpsc, thread};
    let (sent, done) = mpsc::channel();
    let worker = thread::spawn(move || {
        test();
        sent.send(()).unwrap();
    });
    done.recv_timeout(Duration::from_secs(5))
        .expect("comparison must return or reject before deadline");
    worker.join().unwrap();
}

#[test]
fn comparison_reentry_rejects_without_consuming_any_response() {
    use rustok_test_utils::calls::CallRecorder;
    use std::{cell::RefCell, rc::Rc};

    bounded_comparison_test(|| {
        let handle = Rc::new(RefCell::new(None::<CallRecorder<CallbackKey, i32>>));
        let callback_handle = handle.clone();
        let owner = ExpectedCalls::new(
            "fixture",
            [
                (
                    CallbackKey(Some(Box::new(move || {
                        let recorder = callback_handle.borrow().as_ref().unwrap().clone();
                        let first = recorder.reject();
                        assert!(first.is_reentrant());
                        assert!(!first.is_poisoned());
                        assert_eq!(first.remaining(), 2);
                        assert_eq!(first.unexpected(), 1);
                        let second = recorder.take(&CallbackKey(None)).unwrap_err();
                        assert!(second.is_reentrant());
                        assert_eq!(second.remaining(), 2);
                        assert_eq!(second.unexpected(), 2);
                    }))),
                    42,
                ),
                (
                    CallbackKey(Some(Box::new(|| {
                        panic!("closed recorder must not compare subsequent keys")
                    }))),
                    99,
                ),
            ],
        );
        let recorder = owner.recorder();
        *handle.borrow_mut() = Some(recorder.clone());
        let outer = recorder.take(&CallbackKey(None)).unwrap_err();
        assert!(outer.is_reentrant());
        assert!(!outer.is_poisoned());
        assert_eq!(outer.remaining(), 2);
        assert_eq!(outer.unexpected(), 3);
        let finish = owner.finish().unwrap_err();
        assert_eq!(finish, outer);
        assert!(
            finish
                .to_string()
                .contains("reentered during input comparison")
        );
        *handle.borrow_mut() = None;
    });
}

#[test]
fn comparison_can_finish_its_owner_only_as_typed_rejection() {
    use std::{cell::RefCell, rc::Rc};

    bounded_comparison_test(|| {
        let handle = Rc::new(RefCell::new(None::<ExpectedCalls<CallbackKey, i32>>));
        let callback_handle = handle.clone();
        let owner = ExpectedCalls::new(
            "fixture",
            [(
                CallbackKey(Some(Box::new(move || {
                    let owner = callback_handle.borrow_mut().take().unwrap();
                    let error = owner.finish().unwrap_err();
                    assert!(error.is_reentrant());
                    assert_eq!(error.remaining(), 1);
                    assert_eq!(error.unexpected(), 1);
                }))),
                42,
            )],
        );
        let recorder = owner.recorder();
        *handle.borrow_mut() = Some(owner);
        let error = recorder.take(&CallbackKey(None)).unwrap_err();
        assert!(error.is_reentrant());
        assert_eq!(error.remaining(), 1);
        assert_eq!(error.unexpected(), 2);
        assert!(handle.borrow().is_none());
        assert_eq!(
            recorder.take(&CallbackKey(None)).unwrap_err().unexpected(),
            3
        );
    });
}

#[test]
fn comparison_guard_distinguishes_independent_and_cyclic_recorders() {
    use rustok_test_utils::calls::CallRecorder;
    use std::{cell::RefCell, rc::Rc};

    bounded_comparison_test(|| {
        let independent = ExpectedCalls::new("independent", [(CallbackKey(None), 7)]);
        let independent_recorder = independent.recorder();
        let first = ExpectedCalls::new(
            "first",
            [(
                CallbackKey(Some(Box::new(move || {
                    assert_eq!(independent_recorder.take(&CallbackKey(None)).unwrap(), 7);
                }))),
                42,
            )],
        );
        assert_eq!(first.recorder().take(&CallbackKey(None)).unwrap(), 42);
        first.finish().unwrap();
        independent.finish().unwrap();

        let first_handle = Rc::new(RefCell::new(None::<CallRecorder<CallbackKey, i32>>));
        let nested_handle = first_handle.clone();
        let second = ExpectedCalls::new(
            "second",
            [(
                CallbackKey(Some(Box::new(move || {
                    let error = nested_handle.borrow().as_ref().unwrap().reject();
                    assert!(error.is_reentrant());
                }))),
                7,
            )],
        );
        let second_recorder = second.recorder();
        let first = ExpectedCalls::new(
            "first",
            [(
                CallbackKey(Some(Box::new(move || {
                    assert_eq!(second_recorder.take(&CallbackKey(None)).unwrap(), 7);
                }))),
                42,
            )],
        );
        let recorder = first.recorder();
        *first_handle.borrow_mut() = Some(recorder.clone());
        let error = recorder.take(&CallbackKey(None)).unwrap_err();
        assert!(error.is_reentrant());
        assert_eq!(error.remaining(), 1);
        assert_eq!(error.unexpected(), 2);
        assert_eq!(first.finish().unwrap_err(), error);
        second.finish().unwrap();
        *first_handle.borrow_mut() = None;
    });
}
