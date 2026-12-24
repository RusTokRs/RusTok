//! Exact, fixture-local expectations for owner-provided test port doubles.
//! No network clients are intercepted automatically.

use std::{
    fmt,
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    operation: &'static str,
    remaining: usize,
    unexpected: usize,
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} unused required call(s), {} unexpected call(s)",
            self.operation, self.remaining, self.unexpected
        )
    }
}

impl std::error::Error for CallError {}

struct State<K, V> {
    expected: Vec<(K, V)>,
    unexpected: usize,
    closed: bool,
}

/// Owns one test's expectations. Verify after joining all users of the handle.
/// Dropping an unverified owner with outstanding or unexpected calls fails the
/// test unless it is already unwinding. Inputs and outputs never appear in
/// failure diagnostics.
#[must_use]
pub struct ExpectedCalls<K, V> {
    operation: &'static str,
    state: Arc<Mutex<State<K, V>>>,
    finished: bool,
}

/// Cloneable port adapter handle. Only calls routed through this handle are
/// matched; it does not intercept arbitrary network traffic.
pub struct CallRecorder<K, V> {
    operation: &'static str,
    state: Arc<Mutex<State<K, V>>>,
}

impl<K, V> Clone for CallRecorder<K, V> {
    fn clone(&self) -> Self {
        Self {
            operation: self.operation,
            state: Arc::clone(&self.state),
        }
    }
}

impl<K, V> ExpectedCalls<K, V> {
    pub fn new(operation: &'static str, expected: impl IntoIterator<Item = (K, V)>) -> Self {
        Self {
            operation,
            state: Arc::new(Mutex::new(State {
                expected: expected.into_iter().collect(),
                unexpected: 0,
                closed: false,
            })),
            finished: false,
        }
    }

    pub fn recorder(&self) -> CallRecorder<K, V> {
        CallRecorder {
            operation: self.operation,
            state: Arc::clone(&self.state),
        }
    }

    pub fn finish(mut self) -> Result<(), CallError> {
        self.finished = true;
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        self.result(&state)
    }

    fn result(&self, state: &State<K, V>) -> Result<(), CallError> {
        if state.expected.is_empty() && state.unexpected == 0 {
            Ok(())
        } else {
            Err(CallError {
                operation: self.operation,
                remaining: state.expected.len(),
                unexpected: state.unexpected,
            })
        }
    }
}

impl<K, V> Drop for ExpectedCalls<K, V> {
    fn drop(&mut self) {
        if self.finished || std::thread::panicking() {
            return;
        }
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        if let Err(error) = self.result(&state) {
            panic!("{error}");
        }
    }
}

impl<K: PartialEq, V> CallRecorder<K, V> {
    /// Matches the exact input. Repeated identical keys consume their matching
    /// expectations in order, useful for controlled retries with a stable ID.
    /// An unmatched operation fails before returning any configured result.
    pub fn take(&self, key: &K) -> Result<V, CallError> {
        let mut state = self.state.lock().unwrap();
        if !state.closed
            && let Some(index) = state
                .expected
                .iter()
                .position(|(expected, _)| expected == key)
        {
            return Ok(state.expected.remove(index).1);
        }
        Err(self.record_rejection(&mut state))
    }
}

impl<K, V> CallRecorder<K, V> {
    /// Marks an unsupported or unexpected port method as rejected.
    pub fn reject(&self) -> CallError {
        self.record_rejection(&mut self.state.lock().unwrap())
    }

    fn record_rejection(&self, state: &mut State<K, V>) -> CallError {
        state.unexpected = state.unexpected.saturating_add(1);
        CallError {
            operation: self.operation,
            remaining: state.expected.len(),
            unexpected: state.unexpected,
        }
    }
}
