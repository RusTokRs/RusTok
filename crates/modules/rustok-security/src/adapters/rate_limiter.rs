/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use crate::domain::RateLimitDecision;
use crate::error::SecurityResult;
use crate::ports::RateLimiterPort;
use async_trait::async_trait;
use chrono::Utc;
use rustok_cache_embedded::{
    BoundedLocalAdmissionState, LocalAdmissionMutation, LocalAdmissionStateError,
    fixed_window_reset_seconds,
};
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
struct RateLimitEntry {
    window_secs: u64,
    count: u32,
}

/// Process-local rate limiter backed by Cache's non-evictable admission state.
/// Existing live quotas survive capacity pressure and wall-clock adjustments.
#[derive(Clone)]
pub struct CacheRateLimiter {
    state: BoundedLocalAdmissionState<RateLimitEntry>,
}

/// Compatibility name; the implementation no longer uses Moka.
pub type MokaRateLimiter = CacheRateLimiter;

impl CacheRateLimiter {
    /// The historical `ttl` argument is retained for source compatibility.
    /// An eviction TTL may no longer shorten the actual quota window.
    pub fn new(max_capacity: u64, _ttl: Duration) -> Self {
        Self {
            state: BoundedLocalAdmissionState::new(
                usize::try_from(max_capacity).unwrap_or(usize::MAX),
            ),
        }
    }
}

impl Default for CacheRateLimiter {
    fn default() -> Self {
        Self::new(50_000, Duration::from_secs(300))
    }
}

fn open_window(window_secs: u64) -> Duration {
    // Keep the historical UTC bucket boundary for a newly admitted window.
    // Once opened, it expires by monotonic time, even if UTC jumps.
    let now = Utc::now();
    let now_secs = now.timestamp().max(0) as u64;
    Duration::from_secs(window_secs - now_secs % window_secs)
        .saturating_sub(Duration::from_nanos(u64::from(
            now.timestamp_subsec_nanos(),
        )))
        .max(Duration::from_millis(1))
}

fn denied(limit: u32, current_count: u32, retry_after_secs: Option<u64>) -> RateLimitDecision {
    RateLimitDecision {
        allowed: false,
        current_count,
        limit,
        retry_after_secs,
    }
}

#[async_trait]
impl RateLimiterPort for CacheRateLimiter {
    async fn check_rate_limit(
        &self,
        key: &str,
        limit: u32,
        window_secs: u64,
    ) -> SecurityResult<RateLimitDecision> {
        let safe_window = window_secs.max(1);
        let result = self
            .state
            .operate(key, |entry, now| {
                // Policy changes must not erase a live quota. A larger window
                // can extend retention; a smaller one takes effect after expiry/reset.
                let (count, remaining, effective_window, extended) = match entry {
                    Some((value, deadline)) => {
                        let remaining = deadline.saturating_duration_since(now);
                        if safe_window > value.window_secs {
                            (
                                value.count,
                                remaining.max(open_window(safe_window)),
                                safe_window,
                                true,
                            )
                        } else {
                            (value.count, remaining, value.window_secs, false)
                        }
                    }
                    None => (0, open_window(safe_window), safe_window, false),
                };
                if count >= limit {
                    let result = denied(limit, count, Some(fixed_window_reset_seconds(remaining)));
                    return if extended {
                        LocalAdmissionMutation::Set {
                            value: RateLimitEntry {
                                window_secs: effective_window,
                                count,
                            },
                            retain_for: remaining,
                            result,
                        }
                    } else {
                        LocalAdmissionMutation::Keep(result)
                    };
                }

                let count = count.saturating_add(1);
                LocalAdmissionMutation::Set {
                    value: RateLimitEntry {
                        window_secs: effective_window,
                        count,
                    },
                    // Retain the monotonic deadline unless a longer policy
                    // explicitly extends it, never refresh on every request.
                    retain_for: remaining,
                    result: RateLimitDecision {
                        allowed: true,
                        current_count: count,
                        limit,
                        retry_after_secs: None,
                    },
                }
            })
            .await;

        match result {
            Ok(decision) => Ok(decision),
            // Capacity exhaustion is not a fresh quota. Keep active identities
            // protected and deny new ones until a deadline releases capacity.
            Err(LocalAdmissionStateError::CapacityExhausted { retry_after_secs }) => {
                Ok(denied(limit, 0, retry_after_secs))
            }
            Err(error) => Err(error.into()),
        }
    }

    async fn reset(&self, key: &str) -> SecurityResult<()> {
        self.state
            .operate(key, |_, _| LocalAdmissionMutation::Remove(()))
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_moka_rate_limiter_allows_under_limit() {
        let limiter = CacheRateLimiter::default();
        let key = "test:ip:127.0.0.1";

        let d1 = limiter.check_rate_limit(key, 2, 60).await.unwrap();
        assert!(d1.allowed);
        assert_eq!(d1.current_count, 1);

        let d2 = limiter.check_rate_limit(key, 2, 60).await.unwrap();
        assert!(d2.allowed);
        assert_eq!(d2.current_count, 2);

        // Third attempt exceeds limit of 2
        let d3 = limiter.check_rate_limit(key, 2, 60).await.unwrap();
        assert!(!d3.allowed);
        assert_eq!(d3.current_count, 2);
        assert!(d3.retry_after_secs.is_some());
    }

    #[tokio::test]
    async fn test_moka_rate_limiter_different_keys_isolated() {
        let limiter = CacheRateLimiter::default();
        let key1 = "ip:10.0.0.1";
        let key2 = "ip:10.0.0.2";

        let _ = limiter.check_rate_limit(key1, 1, 60).await.unwrap();
        let d1_block = limiter.check_rate_limit(key1, 1, 60).await.unwrap();
        assert!(!d1_block.allowed);

        // key2 is unaffected
        let d2_allow = limiter.check_rate_limit(key2, 1, 60).await.unwrap();
        assert!(d2_allow.allowed);
    }

    #[tokio::test]
    async fn test_moka_rate_limiter_reset_clears_active_bucket() {
        let limiter = CacheRateLimiter::default();
        let key = "test:ip:10.0.0.99";

        assert!(limiter.check_rate_limit(key, 1, 60).await.unwrap().allowed);
        assert!(!limiter.check_rate_limit(key, 1, 60).await.unwrap().allowed);

        limiter.reset(key).await.unwrap();
        assert!(limiter.check_rate_limit(key, 1, 60).await.unwrap().allowed);
    }

    #[tokio::test]
    async fn cache_rate_limiter_capacity_and_short_legacy_ttl_cannot_reset_an_active_quota() {
        let limiter: MokaRateLimiter = CacheRateLimiter::new(1, Duration::ZERO);
        assert!(
            limiter
                .check_rate_limit("first", 1, 1_000_000_000)
                .await
                .unwrap()
                .allowed
        );
        let saturated = limiter
            .check_rate_limit("new", 1, 1_000_000_000)
            .await
            .unwrap();
        assert!(!saturated.allowed);
        assert!(saturated.retry_after_secs.is_some());
        for _ in 0..4 {
            let denial = limiter
                .check_rate_limit("first", 1, 1_000_000_000)
                .await
                .unwrap();
            assert!(!denial.allowed);
            assert_eq!(denial.current_count, 1);
        }
        limiter.reset("first").await.unwrap();
        assert!(
            limiter
                .check_rate_limit("new", 1, 1_000_000_000)
                .await
                .unwrap()
                .allowed
        );
    }

    #[tokio::test]
    async fn cache_rate_limiter_zero_policy_denies_without_reserving_capacity() {
        let limiter = CacheRateLimiter::new(1, Duration::ZERO);
        assert!(
            !limiter
                .check_rate_limit("denied", 0, 60)
                .await
                .unwrap()
                .allowed
        );
        assert!(
            limiter
                .check_rate_limit("other", 1, 60)
                .await
                .unwrap()
                .allowed
        );
    }

    #[tokio::test]
    async fn cache_rate_limiter_policy_changes_cannot_reset_live_count() {
        let limiter = CacheRateLimiter::new(2, Duration::ZERO);
        let window = 1_000_000_000;
        assert!(
            limiter
                .check_rate_limit("key", 1, window)
                .await
                .unwrap()
                .allowed
        );
        let shorter = limiter.check_rate_limit("key", 1, 60).await.unwrap();
        assert!(!shorter.allowed);
        assert_eq!(shorter.current_count, 1);
        let longer = limiter
            .check_rate_limit("key", 1, window * 2)
            .await
            .unwrap();
        assert!(!longer.allowed);
        assert_eq!(longer.current_count, 1);
    }
}
