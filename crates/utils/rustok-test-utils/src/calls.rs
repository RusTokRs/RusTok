//! Exact, fixture-local expectations for owner-provided test port doubles.
//! No network clients are intercepted automatically.

use std::{
    cell::RefCell,
    fmt, ptr,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallError {
    operation: &'static str,
    remaining: usize,
    unexpected: usize,
    poisoned: bool,
    reentrant: bool,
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
    /// A comparison tried to enter the same recorder on this thread.
    pub fn is_reentrant(&self) -> bool {
        self.reentrant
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
        if self.reentrant {
            f.write_str("; recorder reentered during input comparison")?;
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
    reentries: AtomicUsize,
}

// A comparison runs arbitrary consumer code under the matching mutex.
// Detect same-thread reentry before trying to lock it again. The stack
// contains only recorder addresses and counts, never keys or responses.
// Nested comparisons of different recorders are permitted.
#[derive(Clone, Copy)]
struct Comparison {
    recorder: *const (),
    remaining: usize,
    unexpected: usize,
}

thread_local! {
    static COMPARISONS: RefCell<Vec<Comparison>> = const { RefCell::new(Vec::new()) };
}

struct ComparisonGuard;

impl ComparisonGuard {
    fn enter(comparison: Comparison) -> Option<Self> {
        COMPARISONS
            .try_with(|active| active.borrow_mut().push(comparison))
            .ok()
            .map(|()| Self)
    }
}

impl Drop for ComparisonGuard {
    fn drop(&mut self) {
        COMPARISONS.with(|active| {
            active.borrow_mut().pop().expect("active comparison");
        });
    }
}

impl<K, V> Shared<K, V> {
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn identity(&self) -> *const () {
        ptr::from_ref(self).cast()
    }

    fn comparison(&self, state: &State<K, V>) -> Comparison {
        Comparison {
            recorder: self.identity(),
            remaining: state.expected.len(),
            unexpected: state.unexpected,
        }
    }

    fn reject_reentry(&self, operation: &'static str) -> Option<CallError> {
        let comparison = COMPARISONS
            .try_with(|active| {
                active
                    .borrow()
                    .iter()
                    .rev()
                    .find(|comparison| comparison.recorder == self.identity())
                    .copied()
            })
            .ok()
            .flatten()?;
        self.close();
        let previous = self
            .reentries
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                Some(count.saturating_add(1))
            })
            .expect("saturating update cannot decline");
        Some(CallError {
            operation,
            remaining: comparison.remaining,
            unexpected: comparison
                .unexpected
                .saturating_add(previous.saturating_add(1)),
            poisoned: false,
            reentrant: true,
        })
    }

    fn error(&self, operation: &'static str, state: &State<K, V>, poisoned: bool) -> CallError {
        let reentries = self.reentries.load(Ordering::Relaxed);
        CallError {
            operation,
            remaining: state.expected.len(),
            unexpected: state.unexpected.saturating_add(reentries),
            poisoned,
            reentrant: reentries != 0,
        }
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
                reentries: AtomicUsize::new(0),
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
        if let Some(error) = self.state.reject_reentry(self.operation) {
            return Err(error);
        }
        let (state, poisoned) = self.state.lock();
        let error = self.state.error(self.operation, &state, poisoned);
        if !error.poisoned && !error.reentrant && error.remaining == 0 && error.unexpected == 0 {
            Ok(())
        } else {
            Err(error)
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
    /// Input equality runs under the expectation lock so concurrent callers
    /// cannot consume the same value. Same-thread reentry into this recorder
    /// (including through another recorder) fails it closed with a typed error.
    /// Equality must not wait for another thread that needs this recorder.
    pub fn take(&self, key: &K) -> Result<V, CallError> {
        if let Some(error) = self.state.reject_reentry(self.operation) {
            return Err(error);
        }
        let (mut state, poisoned) = self.state.lock();
        let index = if !poisoned && !self.state.is_closed() {
            // A thread-local stack can be unavailable during thread exit.
            // Never execute consumer comparison without its reentry guard.
            match ComparisonGuard::enter(self.state.comparison(&state)) {
                Some(_comparison) => state
                    .expected
                    .iter()
                    .position(|(expected, _)| self.state.is_closed() || expected == key),
                None => {
                    self.state.close();
                    None
                }
            }
        } else {
            None
        };
        if let Some(index) = index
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
        if let Some(error) = self.state.reject_reentry(self.operation) {
            return error;
        }
        let (mut state, poisoned) = self.state.lock();
        self.record_rejection(&mut state, poisoned)
    }

    fn record_rejection(&self, state: &mut State<K, V>, poisoned: bool) -> CallError {
        state.unexpected = state.unexpected.saturating_add(1);
        self.state.error(self.operation, state, poisoned)
    }
}
