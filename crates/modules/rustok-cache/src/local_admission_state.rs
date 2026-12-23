//! Bounded non-evictable process-local admission state.
//!
//! Live quotas and lockouts are authority, not value-cache entries. A full
//! registry rejects new state; it never evicts another identity's protection.
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::fixed_window_reset_seconds;

type AdmissionKey = [u8; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LocalAdmissionStateError {
    #[error("local admission state capacity exhausted")]
    CapacityExhausted { retry_after_secs: Option<u64> },
    #[error("local admission state deadline is outside the supported range")]
    DeadlineOverflow,
}

/// One atomic owner-defined mutation. Retention is based on monotonic time,
/// never on a wall-clock change or the capacity pressure of another identity.
pub enum LocalAdmissionMutation<V, R> {
    Keep(R),
    Set {
        value: V,
        retain_for: Duration,
        result: R,
    },
    Remove(R),
}

struct Entry<V> {
    value: V,
    expires_at: Instant,
}

struct State<V> {
    entries: HashMap<AdmissionKey, Entry<V>>,
    deadlines: BTreeSet<(Instant, AdmissionKey)>,
    max_entries: usize,
}

impl<V> State<V> {
    fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            deadlines: BTreeSet::new(),
            max_entries,
        }
    }

    fn expire(&mut self, now: Instant) {
        while self
            .deadlines
            .first()
            .is_some_and(|(deadline, _)| *deadline <= now)
        {
            if let Some((_, key)) = self.deadlines.pop_first() {
                drop(self.entries.remove(&key));
            }
        }
    }

    fn remove(&mut self, key: AdmissionKey) {
        if let Some(entry) = self.entries.remove(&key) {
            let removed = self.deadlines.remove(&(entry.expires_at, key));
            debug_assert!(removed, "admission entry has one expiry index");
        }
    }

    fn operate<R>(
        &mut self,
        key: AdmissionKey,
        now: Instant,
        operation: impl FnOnce(Option<(&V, Instant)>, Instant) -> LocalAdmissionMutation<V, R>,
    ) -> Result<R, LocalAdmissionStateError> {
        self.expire(now);
        let existing = self
            .entries
            .get(&key)
            .map(|entry| (&entry.value, entry.expires_at));
        match operation(existing, now) {
            LocalAdmissionMutation::Keep(result) => Ok(result),
            LocalAdmissionMutation::Remove(result) => {
                self.remove(key);
                Ok(result)
            }
            LocalAdmissionMutation::Set {
                value,
                retain_for,
                result,
            } => {
                if retain_for.is_zero() {
                    self.remove(key);
                    return Ok(result);
                }
                let expires_at = now
                    .checked_add(retain_for)
                    .ok_or(LocalAdmissionStateError::DeadlineOverflow)?;
                if !self.entries.contains_key(&key) && self.entries.len() >= self.max_entries {
                    return Err(LocalAdmissionStateError::CapacityExhausted {
                        retry_after_secs: self.deadlines.first().map(|(deadline, _)| {
                            fixed_window_reset_seconds(deadline.saturating_duration_since(now))
                        }),
                    });
                }
                // Replace the previous deadline rather than appending stale
                // expiry records on every write. Both indexes stay bounded.
                self.remove(key);
                drop(self.entries.insert(key, Entry { value, expires_at }));
                let inserted = self.deadlines.insert((expires_at, key));
                debug_assert!(inserted, "new admission deadline must be unique");
                Ok(result)
            }
        }
    }
}

/// Process-local atomic admission state with a strict entry cap. Clones share
/// state; new instances do not. Identity strings are digested before storage.
/// The synchronous callback runs under one short lock, without awaiting I/O.
pub struct BoundedLocalAdmissionState<V> {
    state: Arc<Mutex<State<V>>>,
}

impl<V> Clone for BoundedLocalAdmissionState<V> {
    fn clone(&self) -> Self {
        Self {
            state: Arc::clone(&self.state),
        }
    }
}

impl<V> BoundedLocalAdmissionState<V> {
    pub fn new(max_entries: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::new(max_entries))),
        }
    }

    /// Inspect and atomically mutate one identity. Sample time only after
    /// serialized admission; callers cannot use an outdated queued timestamp.
    pub async fn operate<R>(
        &self,
        identity: &str,
        operation: impl FnOnce(Option<(&V, Instant)>, Instant) -> LocalAdmissionMutation<V, R>,
    ) -> Result<R, LocalAdmissionStateError> {
        let key = Sha256::digest(identity.as_bytes()).into();
        let mut state = self.state.lock().await;
        state.operate(key, Instant::now(), operation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(value: u64, ttl: Duration) -> LocalAdmissionMutation<u64, u64> {
        LocalAdmissionMutation::Set {
            value,
            retain_for: ttl,
            result: value,
        }
    }

    #[test]
    fn saturation_never_evicts_live_state_and_only_expiry_reclaims_capacity() {
        let now = Instant::now();
        let mut state = State::new(1);
        let a = [1; 32];
        let b = [2; 32];
        let ttl = Duration::from_secs(60);
        assert_eq!(state.operate(a, now, |_, _| store(3, ttl)), Ok(3));
        assert_eq!(
            state.operate(b, now, |_, _| store(1, ttl)),
            Err(LocalAdmissionStateError::CapacityExhausted {
                retry_after_secs: Some(60)
            })
        );
        assert_eq!(
            state.operate(a, now, |entry, _| LocalAdmissionMutation::Keep(
                *entry.unwrap().0
            )),
            Ok(3)
        );
        assert_eq!(state.operate(b, now + ttl, |_, _| store(1, ttl)), Ok(1));
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.deadlines.len(), 1);
    }

    #[test]
    fn replacing_and_removing_never_accumulates_old_deadlines() {
        let now = Instant::now();
        let mut state = State::new(1);
        let a = [1; 32];
        for i in 1..=1000 {
            assert_eq!(
                state.operate(a, now, |_, _| store(i, Duration::from_secs(i))),
                Ok(i)
            );
            assert_eq!(state.entries.len(), 1);
            assert_eq!(state.deadlines.len(), 1);
        }
        assert_eq!(
            state.operate(a, now + Duration::from_secs(1), |entry, _| {
                LocalAdmissionMutation::Keep(*entry.unwrap().0)
            }),
            Ok(1000)
        );
        state
            .operate(a, now, |_, _| LocalAdmissionMutation::Remove(()))
            .unwrap();
        assert!(state.entries.is_empty());
        assert!(state.deadlines.is_empty());
    }

    #[test]
    fn unrepresentable_deadline_preserves_previous_live_protection() {
        let now = Instant::now();
        let mut state = State::new(1);
        let a = [1; 32];
        state
            .operate(a, now, |_, _| store(1, Duration::from_secs(60)))
            .unwrap();
        assert_eq!(
            state.operate(a, now, |_, _| store(2, Duration::MAX)),
            Err(LocalAdmissionStateError::DeadlineOverflow)
        );
        assert_eq!(
            state.operate(a, now, |entry, _| LocalAdmissionMutation::Keep(
                *entry.unwrap().0
            )),
            Ok(1)
        );
    }

    #[tokio::test]
    async fn concurrent_clones_serialize_updates_for_one_identity() {
        let state = BoundedLocalAdmissionState::new(1);
        let mut tasks = Vec::new();
        for _ in 0..32 {
            let state = state.clone();
            tasks.push(tokio::spawn(async move {
                state
                    .operate("same", |entry, _| {
                        store(
                            entry.map_or(1, |(value, _)| *value + 1),
                            Duration::from_secs(60),
                        )
                    })
                    .await
                    .unwrap()
            }));
        }
        let mut counts = Vec::new();
        for task in tasks {
            counts.push(task.await.unwrap());
        }
        counts.sort_unstable();
        assert_eq!(counts, (1..=32).collect::<Vec<_>>());
    }
}
