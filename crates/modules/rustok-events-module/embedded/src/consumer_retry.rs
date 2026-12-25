//! Shared retry settings for acknowledged Iggy contract consumers.
//!
//! Effect owners decide which failures may be retried and when to choose
//! a terminal DLQ result. Events only owns the attempt and timing budget.

use std::time::Duration;

use rustok_core::{Error, Result};

use crate::{DlqSettings, RelayRetryPolicy};

pub const DEFAULT_CONSUMER_IDLE_POLL_MS: u64 = 500;
const MAX_IDLE_POLL_MS: u64 = 60_000;
// Preserve the existing consumer backoff exponent ceiling, including for
// configurations whose maximum delay is larger than base * 2^20.
const MAX_BACKOFF_SHIFT: u32 = 20;

#[derive(Debug, Clone, Copy)]
pub struct ConsumerRetryPolicy {
    max_attempts: u32,
    base_backoff_ms: u64,
    max_backoff_ms: u64,
}

impl ConsumerRetryPolicy {
    /// Product Index supplies no DLQ policy. Consumers that support DLQ
    /// supply their configured policy; only an enabled DLQ overrides the
    /// relay attempt limit.
    pub fn new(retry: &RelayRetryPolicy, dlq: Option<&DlqSettings>) -> Result<Self> {
        let configured_attempts = dlq
            .filter(|dlq| dlq.enabled)
            .map_or(retry.max_attempts, |dlq| dlq.max_attempts);
        let max_attempts = u32::try_from(configured_attempts)
            .ok()
            .filter(|attempts| *attempts > 0)
            .ok_or_else(|| Error::Validation("consumer max attempts must be positive".into()))?;
        if retry.base_backoff_ms == 0 || retry.max_backoff_ms < retry.base_backoff_ms {
            return Err(Error::Validation(
                "consumer retry backoff must be positive and bounded".into(),
            ));
        }

        Ok(Self {
            max_attempts,
            base_backoff_ms: retry.base_backoff_ms,
            max_backoff_ms: retry.max_backoff_ms,
        })
    }

    pub fn max_attempts(&self) -> u32 {
        self.max_attempts
    }

    /// Attempt numbers start at one. Exhausting the budget never authorizes
    /// another attempt; retryability itself remains an owner decision.
    pub fn can_retry(&self, attempt: u32) -> bool {
        attempt > 0 && attempt < self.max_attempts
    }

    /// Delay after a failed attempt, in milliseconds, with saturating
    /// multiplication before applying the configured cap.
    pub fn retry_delay_ms(&self, attempt: u32) -> u64 {
        let shift = attempt.saturating_sub(1).min(MAX_BACKOFF_SHIFT);
        self.base_backoff_ms
            .saturating_mul(1_u64 << shift)
            .min(self.max_backoff_ms)
    }
}

/// The host resolves its existing environment variable; Events validates
/// the shared timing bound without changing environment parsing rules.
pub fn consumer_idle_poll(name: &str, millis: u64) -> Result<Duration> {
    if !(1..=MAX_IDLE_POLL_MS).contains(&millis) {
        return Err(Error::Validation(format!(
            "{name} must be between 1 and {MAX_IDLE_POLL_MS}"
        )));
    }
    Ok(Duration::from_millis(millis))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consumer_retry_policy_selects_only_enabled_dlq_attempts() {
        let retry = RelayRetryPolicy {
            max_attempts: 5,
            ..Default::default()
        };
        let mut dlq = DlqSettings {
            enabled: true,
            max_attempts: 10,
        };
        let relay_only = ConsumerRetryPolicy::new(&retry, None).unwrap();
        assert_eq!(relay_only.max_attempts(), 5);
        assert!(!relay_only.can_retry(0));
        assert!(relay_only.can_retry(4));
        assert!(!relay_only.can_retry(5));
        assert!(!relay_only.can_retry(u32::MAX));

        let enabled = ConsumerRetryPolicy::new(&retry, Some(&dlq)).unwrap();
        assert_eq!(enabled.max_attempts(), 10);
        assert!(enabled.can_retry(9));
        assert!(!enabled.can_retry(10));

        dlq.enabled = false;
        dlq.max_attempts = 0;
        assert_eq!(
            ConsumerRetryPolicy::new(&retry, Some(&dlq))
                .unwrap()
                .max_attempts(),
            5
        );
        dlq.enabled = true;
        assert!(ConsumerRetryPolicy::new(&retry, Some(&dlq)).is_err());
    }

    #[test]
    fn consumer_retry_policy_rejects_invalid_selected_settings() {
        for max_attempts in [-1, 0] {
            let retry = RelayRetryPolicy {
                max_attempts,
                ..Default::default()
            };
            assert!(ConsumerRetryPolicy::new(&retry, None).is_err());
        }
        for (base_backoff_ms, max_backoff_ms) in [(0, 100), (100, 99)] {
            let retry = RelayRetryPolicy {
                base_backoff_ms,
                max_backoff_ms,
                ..Default::default()
            };
            assert!(ConsumerRetryPolicy::new(&retry, None).is_err());
        }
        let retry = RelayRetryPolicy {
            max_attempts: 1,
            base_backoff_ms: 100,
            max_backoff_ms: 100,
        };
        let policy = ConsumerRetryPolicy::new(&retry, None).unwrap();
        assert!(!policy.can_retry(1));
        assert_eq!(policy.retry_delay_ms(1), 100);
    }

    #[test]
    fn consumer_retry_delay_is_exponential_capped_and_overflow_safe() {
        let retry = RelayRetryPolicy {
            max_attempts: 10,
            base_backoff_ms: 100,
            max_backoff_ms: 450,
        };
        let policy = ConsumerRetryPolicy::new(&retry, None).unwrap();
        assert_eq!(policy.retry_delay_ms(1), 100);
        assert_eq!(policy.retry_delay_ms(2), 200);
        assert_eq!(policy.retry_delay_ms(3), 400);
        assert_eq!(policy.retry_delay_ms(4), 450);
        assert_eq!(policy.retry_delay_ms(u32::MAX), 450);

        let huge = RelayRetryPolicy {
            base_backoff_ms: u64::MAX / 2 + 1,
            max_backoff_ms: u64::MAX,
            ..retry.clone()
        };
        let policy = ConsumerRetryPolicy::new(&huge, None).unwrap();
        assert_eq!(policy.retry_delay_ms(2), u64::MAX);

        let shift_cap = RelayRetryPolicy {
            base_backoff_ms: 1,
            max_backoff_ms: u64::MAX,
            ..retry
        };
        let policy = ConsumerRetryPolicy::new(&shift_cap, None).unwrap();
        assert_eq!(policy.retry_delay_ms(u32::MAX), 1 << 20);
    }

    #[test]
    fn consumer_idle_poll_checks_both_boundaries() {
        assert!(consumer_idle_poll("POLL", 0).is_err());
        assert_eq!(
            consumer_idle_poll("POLL", 1).unwrap(),
            Duration::from_millis(1)
        );
        assert_eq!(
            consumer_idle_poll("POLL", MAX_IDLE_POLL_MS).unwrap(),
            Duration::from_secs(60)
        );
        assert!(consumer_idle_poll("POLL", MAX_IDLE_POLL_MS + 1).is_err());
    }
}
