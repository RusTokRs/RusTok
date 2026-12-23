//! Backend-neutral, bounded fixed-window admission counters.
//! Counters are coordination authority rather than evictable value cache
//! entries. A distributed admission counter never falls back to local memory.
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use crate::CacheService;
#[cfg(feature = "redis-cache")]
use crate::RedisFixedWindowCounter;

pub const MIN_FIXED_WINDOW: Duration = Duration::from_secs(1);
pub const MAX_FIXED_WINDOW: Duration = Duration::from_secs(365 * 24 * 60 * 60);
const MEMORY_BACKEND_MAX_ENTRIES: usize = 100_000;

pub fn normalize_fixed_window(window: Duration) -> Duration {
    let bounded = window.clamp(MIN_FIXED_WINDOW, MAX_FIXED_WINDOW);
    // Millisecond expiry, rounded up once for both storage implementations.
    let millis =
        bounded.as_millis() + u128::from(!bounded.subsec_nanos().is_multiple_of(1_000_000));
    Duration::from_millis(millis as u64)
}

pub fn fixed_window_millis(window: Duration) -> i64 {
    window.as_millis().clamp(1, i64::MAX as u128) as i64
}

pub fn fixed_window_reset_seconds(remaining: Duration) -> u64 {
    remaining
        .as_secs()
        .saturating_add(u64::from(remaining.subsec_nanos() > 0))
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, Default, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum FixedWindowBackend {
    #[default]
    Memory,
    Redis,
}

#[derive(Debug, thiserror::Error)]
pub enum AdmissionCounterError {
    #[error("memory rate-limit counter capacity exhausted")]
    CapacityExhausted,
    #[cfg(feature = "redis-cache")]
    #[error(transparent)]
    Distributed(#[from] crate::FixedWindowCounterError),
    #[cfg(not(feature = "redis-cache"))]
    #[error("distributed rate-limit counters are unavailable in this build")]
    DistributedUnavailable,
}

#[derive(Clone, Debug)]
struct RequestCounter {
    count: usize,
    window_start: Instant,
}

fn advance_request_counter(
    previous: Option<RequestCounter>,
    now: Instant,
    window: Duration,
) -> RequestCounter {
    let mut counter = previous.unwrap_or(RequestCounter {
        count: 0,
        window_start: now,
    });
    if now.duration_since(counter.window_start) >= window {
        counter.count = 0;
        counter.window_start = now;
    }
    counter.count = counter.count.saturating_add(1);
    counter
}

type MemoryRateLimitKey = [u8; 32];

/// Live counters cannot be evicted. Every key has exactly one deadline,
/// ordered under the same mutex with the same fixed window.
struct MemoryRateLimitState {
    requests: HashMap<MemoryRateLimitKey, RequestCounter>,
    deadlines: VecDeque<(Instant, MemoryRateLimitKey)>,
    max_entries: usize,
}

impl MemoryRateLimitState {
    fn new(max_entries: usize) -> Self {
        Self {
            requests: HashMap::new(),
            deadlines: VecDeque::new(),
            max_entries,
        }
    }

    fn expire(&mut self, now: Instant) {
        while self
            .deadlines
            .front()
            .is_some_and(|(deadline, _)| *deadline <= now)
        {
            if let Some((_, key)) = self.deadlines.pop_front() {
                self.requests.remove(&key);
            }
        }
    }

    fn charge(
        &mut self,
        key: MemoryRateLimitKey,
        now: Instant,
        window: Duration,
    ) -> Result<RequestCounter, AdmissionCounterError> {
        self.expire(now);
        if let Some(counter) = self.requests.get_mut(&key) {
            *counter = advance_request_counter(Some(counter.clone()), now, window);
            return Ok(counter.clone());
        }
        if self.requests.len() >= self.max_entries {
            return Err(AdmissionCounterError::CapacityExhausted);
        }
        let counter = advance_request_counter(None, now, window);
        self.requests.insert(key, counter.clone());
        self.deadlines.push_back((now + window, key));
        Ok(counter)
    }
}

#[derive(Clone)]
enum CounterBackend {
    Memory(Arc<Mutex<MemoryRateLimitState>>),
    #[cfg(feature = "redis-cache")]
    Redis(RedisFixedWindowCounter),
}

/// One fixed window and one owner-selected counter backend for its lifetime.
#[derive(Clone)]
pub struct FixedWindowCounter {
    backend: CounterBackend,
    window: Duration,
}

impl FixedWindowCounter {
    pub fn memory(window: Duration) -> Self {
        Self::memory_with_capacity(window, MEMORY_BACKEND_MAX_ENTRIES)
    }

    pub fn memory_with_capacity(window: Duration, max_entries: usize) -> Self {
        Self {
            backend: CounterBackend::Memory(Arc::new(Mutex::new(MemoryRateLimitState::new(
                max_entries,
            )))),
            window: normalize_fixed_window(window),
        }
    }

    pub fn backend_kind(&self) -> &'static str {
        match &self.backend {
            CounterBackend::Memory(_) => "memory",
            #[cfg(feature = "redis-cache")]
            CounterBackend::Redis(_) => "redis",
        }
    }

    pub fn is_distributed(&self) -> bool {
        self.backend_kind() != "memory"
    }

    /// Atomically charge one request; return count and rounded-up seconds
    /// until expiry. Never change the backend on failure or unknown outcome.
    pub async fn charge(&self, identity: &str) -> Result<(usize, u64), AdmissionCounterError> {
        match &self.backend {
            CounterBackend::Memory(requests) => {
                let digest: MemoryRateLimitKey = Sha256::digest(identity.as_bytes()).into();
                let (counter, now) = {
                    let mut state = requests.lock().await;
                    // Time is sampled when the serialized mutation executes.
                    let now = Instant::now();
                    (state.charge(digest, now, self.window)?, now)
                };
                let reset = (counter.window_start + self.window).saturating_duration_since(now);
                Ok((counter.count, fixed_window_reset_seconds(reset)))
            }
            #[cfg(feature = "redis-cache")]
            CounterBackend::Redis(counter) => Ok(counter
                .charge(identity, fixed_window_millis(self.window))
                .await?),
        }
    }

    /// Return local live counter count after expiry; distributed count is not
    /// enumerable here and must not be fabricated as a remote scan.
    pub async fn cleanup_expired(&self) -> Option<usize> {
        match &self.backend {
            CounterBackend::Memory(requests) => {
                let mut state = requests.lock().await;
                state.expire(Instant::now());
                Some(state.requests.len())
            }
            #[cfg(feature = "redis-cache")]
            CounterBackend::Redis(_) => None,
        }
    }

    pub async fn check_health(&self) -> Result<(), AdmissionCounterError> {
        match &self.backend {
            CounterBackend::Memory(_) => Ok(()),
            #[cfg(feature = "redis-cache")]
            CounterBackend::Redis(counter) => Ok(counter.check_health().await?),
        }
    }
}

impl CacheService {
    /// Construct a coordination counter using the owner-held backend. Redis
    /// is explicit because replica quota is a security policy, not ordinary
    /// cache fallback. An unavailable Redis target always rejects admission.
    pub fn fixed_window_counter(
        &self,
        backend: FixedWindowBackend,
        key_prefix: impl Into<String>,
        window: Duration,
    ) -> Result<FixedWindowCounter, AdmissionCounterError> {
        match backend {
            FixedWindowBackend::Memory => Ok(FixedWindowCounter::memory(window)),
            FixedWindowBackend::Redis => {
                #[cfg(feature = "redis-cache")]
                {
                    Ok(FixedWindowCounter {
                        backend: CounterBackend::Redis(
                            self.redis_fixed_window_counter(key_prefix)?,
                        ),
                        window: normalize_fixed_window(window),
                    })
                }
                #[cfg(not(feature = "redis-cache"))]
                {
                    let _ = key_prefix;
                    Err(AdmissionCounterError::DistributedUnavailable)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_capacity_never_evicts_live_counters_and_reclaims_at_fixed_deadline() {
        let mut state = MemoryRateLimitState::new(2);
        let start = Instant::now();
        let window = Duration::from_secs(60);
        let a = [1; 32];
        let b = [2; 32];
        let c = [3; 32];
        assert_eq!(state.charge(a, start, window).unwrap().count, 1);
        assert_eq!(
            state
                .charge(b, start + Duration::from_secs(1), window)
                .unwrap()
                .count,
            1
        );
        let before_deadline = start + window - Duration::from_nanos(1);
        assert!(matches!(
            state.charge(c, before_deadline, window),
            Err(AdmissionCounterError::CapacityExhausted)
        ));
        assert_eq!(state.charge(a, before_deadline, window).unwrap().count, 2);
        assert_eq!(state.requests.len(), 2);
        assert_eq!(state.deadlines.len(), 2);
        assert_eq!(state.charge(c, start + window, window).unwrap().count, 1);
        assert!(!state.requests.contains_key(&a));
        assert_eq!(state.charge(b, start + window, window).unwrap().count, 2);
        assert!(matches!(
            state.charge(a, start + window, window),
            Err(AdmissionCounterError::CapacityExhausted)
        ));
        assert_eq!(
            state
                .charge(a, start + window + Duration::from_secs(1), window)
                .unwrap()
                .count,
            1
        );
        assert_eq!(state.deadlines.len(), 2);
    }

    #[test]
    fn fixed_window_uses_serialized_update_time_and_exact_deadline() {
        let start = Instant::now();
        let window = Duration::from_secs(60);
        let first = advance_request_counter(None, start, window);
        let previous = advance_request_counter(
            Some(first),
            start + window - Duration::from_nanos(1),
            window,
        );
        assert_eq!(previous.count, 2);
        assert_eq!(previous.window_start, start);
        let new_window = advance_request_counter(Some(previous), start + window, window);
        assert_eq!(new_window.count, 1);
        assert_eq!(new_window.window_start, start + window);
        let previous = RequestCounter {
            count: 7,
            window_start: start,
        };
        let later = advance_request_counter(
            Some(previous),
            start + window + Duration::from_secs(1),
            window,
        );
        assert_eq!(later.count, 1);
        assert_eq!(later.window_start, start + window + Duration::from_secs(1));
    }

    #[tokio::test]
    async fn distributed_counter_is_never_silently_replaced_by_memory() {
        let cache = CacheService::from_mode(crate::CacheDeploymentMode::Memory, None);
        assert!(
            cache
                .fixed_window_counter(FixedWindowBackend::Redis, "test", Duration::from_secs(1))
                .is_err()
        );
        let local = cache
            .fixed_window_counter(FixedWindowBackend::Memory, "test", Duration::from_secs(60))
            .unwrap();
        assert!(!local.is_distributed());
        assert_eq!(local.charge("identity").await.unwrap().0, 1);
        assert_eq!(local.clone().charge("identity").await.unwrap().0, 2);
    }

    #[cfg(feature = "redis-cache")]
    #[tokio::test]
    #[ignore = "requires an isolated Redis instance via RUSTOK_CACHE_REAL_REDIS_URL"]
    async fn real_redis_counter_contract_shares_quota_across_cache_services() {
        let url = std::env::var("RUSTOK_CACHE_REAL_REDIS_URL").expect("isolated Redis URL");
        let prefix = format!("cache-counter-contract:{}", uuid::Uuid::new_v4());
        let cache_a = CacheService::from_mode(crate::CacheDeploymentMode::Redis, Some(&url));
        let cache_b = CacheService::from_mode(crate::CacheDeploymentMode::Redis, Some(&url));
        let first = cache_a
            .fixed_window_counter(
                FixedWindowBackend::Redis,
                prefix.clone(),
                Duration::from_secs(30),
            )
            .unwrap();
        let second = cache_b
            .fixed_window_counter(FixedWindowBackend::Redis, prefix, Duration::from_secs(30))
            .unwrap();
        assert!(first.is_distributed() && second.is_distributed());
        assert_eq!(first.charge("same").await.unwrap().0, 1);
        assert_eq!(second.charge("same").await.unwrap().0, 2);
        assert_eq!(first.charge("same").await.unwrap().0, 3);
        assert_eq!(second.charge("different").await.unwrap().0, 1);
        assert!(first.cleanup_expired().await.is_none());
    }
}
