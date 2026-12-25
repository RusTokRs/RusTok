//! Exact, fixture-local expectations for owner-provided test port doubles.
//! No network clients are intercepted automatically.

use std::{
    fmt,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    operation: &'static str,
    remaining: usize,
    unexpected: usize,
    poisoned: bool,
}

impl CallError {
    pub fn remaining(&self) -> usize {
        self.remaining
    }
    pub fn unexpected(&self) -> usize {
        self.unexpected
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} unused required call(s), {} unexpected call(s)",
            self.operation, self.remaining, self.unexpected
        )?;
        if self.poisoned {
            f.write_str("; recorder state poisoned")?;
        }
        Ok(())
    }
}

impl std::error::Error for CallError {}

struct State<K, V> {
    expected: Vec<(K, V)>,
    unexpected: usize,
}

struct Shared<K, V> {
    state: Mutex<State<K, V>>,
    closed: AtomicBool,
}

impl<K, V> Shared<K, V> {
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn lock(&self) -> (MutexGuard<'_, State<K, V>>, bool) {
        match self.state.lock() {
            Ok(state) => (state, false),
            Err(error) => {
                self.close();
                (error.into_inner(), true)
            }
        }
    }
}

/// Owns one test's expectations. Verify after joining all users of the handle.
/// Dropping an unverified owner with outstanding or unexpected calls fails the
/// test unless it is already unwinding. Either way, escaped recorders close.
/// Inputs and outputs never appear in failure diagnostics.
#[must_use]
pub struct ExpectedCalls<K, V> {
    operation: &'static str,
    state: Arc<Shared<K, V>>,
    finished: bool,
}

/// Cloneable port adapter handle. Only calls routed through this handle are
/// matched; it does not intercept arbitrary network traffic.
pub struct CallRecorder<K, V> {
    operation: &'static str,
    state: Arc<Shared<K, V>>,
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
            state: Arc::new(Shared {
                state: Mutex::new(State {
                    expected: expected.into_iter().collect(),
                    unexpected: 0,
                }),
                closed: AtomicBool::new(false),
            }),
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
        self.state.close();
        self.result()
    }

    fn result(&self) -> Result<(), CallError> {
        let (state, poisoned) = self.state.lock();
        if !poisoned && state.expected.is_empty() && state.unexpected == 0 {
            Ok(())
        } else {
            Err(CallError {
                operation: self.operation,
                remaining: state.expected.len(),
                unexpected: state.unexpected,
                poisoned,
            })
        }
    }
}

impl<K, V> Drop for ExpectedCalls<K, V> {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        // Close even during unwind, without blocking on a user comparison.
        self.state.close();
        if std::thread::panicking() {
            return;
        }
        // result() releases the mutex before a teardown assertion panics.
        if let Err(error) = self.result() {
            panic!("{error}");
        }
    }
}

impl<K: PartialEq, V> CallRecorder<K, V> {
    /// Matches the exact input. Repeated identical keys consume their matching
    /// expectations in order, useful for controlled retries with a stable ID.
    /// An unmatched operation fails before returning any configured result.
    /// Input equality must be a non-reentrant comparison: it runs under the
    /// expectation lock so concurrent callers cannot consume the same value.
    /// Do not call this recorder or wait for its owner from PartialEq.
    pub fn take(&self, key: &K) -> Result<V, CallError> {
        let (mut state, poisoned) = self.state.lock();
        if !poisoned
            && !self.state.is_closed()
            && let Some(index) = state
                .expected
                .iter()
                .position(|(expected, _)| expected == key)
            && !self.state.is_closed()
        {
            let (matched_key, response) = state.expected.remove(index);
            drop(state);
            // Consumer-owned destructors must not run under the recorder lock.
            drop(matched_key);
            return Ok(response);
        }
        Err(self.record_rejection(&mut state, poisoned))
    }
}

impl<K, V> CallRecorder<K, V> {
    /// Marks an unsupported or unexpected port method as rejected.
    pub fn reject(&self) -> CallError {
        let (mut state, poisoned) = self.state.lock();
        self.record_rejection(&mut state, poisoned)
    }

    fn record_rejection(&self, state: &mut State<K, V>, poisoned: bool) -> CallError {
        state.unexpected = state.unexpected.saturating_add(1);
        CallError {
            operation: self.operation,
            remaining: state.expected.len(),
            unexpected: state.unexpected,
            poisoned,
        }
    }
}
