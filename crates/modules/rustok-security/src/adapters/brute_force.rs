/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use crate::domain::LockoutDecision;
use crate::error::SecurityResult;
use crate::ports::BruteForceTrackerPort;
use async_trait::async_trait;
use rustok_cache_embedded::{
    BoundedLocalAdmissionState, LocalAdmissionMutation, fixed_window_reset_seconds,
};
use std::net::IpAddr;
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default)]
struct AttemptRecord {
    failed_count: u32,
    max_attempts: u32,
    locked: bool,
}

/// Process-local brute-force tracker backed by Cache admission state.
/// Active lockout expiry is independent of the idle timeout and capacity.
#[derive(Clone)]
pub struct CacheBruteForceTracker {
    state: BoundedLocalAdmissionState<AttemptRecord>,
    idle_ttl: Duration,
}

/// Compatibility name; the implementation no longer uses Moka.
pub type MokaBruteForceTracker = CacheBruteForceTracker;

impl CacheBruteForceTracker {
    pub fn new(max_capacity: u64, ttl: Duration) -> Self {
        Self {
            state: BoundedLocalAdmissionState::new(
                usize::try_from(max_capacity).unwrap_or(usize::MAX),
            ),
            idle_ttl: ttl.max(Duration::from_secs(1)),
        }
    }

    fn key(tenant_id: Uuid, identity: &str, ip: &IpAddr) -> String {
        let identity = identity.trim().to_lowercase();
        // A length prefix disambiguates colons in identities and IPv6 addresses.
        format!("{}:{}:{}:{}", tenant_id, identity.len(), identity, ip)
    }
}

impl Default for CacheBruteForceTracker {
    fn default() -> Self {
        Self::new(100_000, Duration::from_secs(3600))
    }
}

fn decision(record: AttemptRecord, remaining_lockout_secs: Option<u64>) -> LockoutDecision {
    LockoutDecision {
        is_locked: record.locked,
        failed_attempts: record.failed_count,
        max_attempts: record.max_attempts,
        remaining_lockout_secs,
    }
}

#[async_trait]
impl BruteForceTrackerPort for CacheBruteForceTracker {
    async fn check_lockout(
        &self,
        tenant_id: Uuid,
        identity: &str,
        ip: &IpAddr,
    ) -> SecurityResult<LockoutDecision> {
        let key = Self::key(tenant_id, identity, ip);
        Ok(self
            .state
            .operate(&key, |entry, now| {
                match entry {
                    Some((record, deadline)) => {
                        let remaining = record.locked.then(|| {
                            fixed_window_reset_seconds(deadline.saturating_duration_since(now))
                        });
                        LocalAdmissionMutation::Keep(decision(*record, remaining))
                    }
                    None => {
                        // Reserve state before authenticating. A full registry
                        // must deny an untracked identity before its first attempt.
                        let record = AttemptRecord::default();
                        LocalAdmissionMutation::Set {
                            value: record,
                            retain_for: self.idle_ttl,
                            result: decision(record, None),
                        }
                    }
                }
            })
            .await?)
    }

    async fn record_failure(
        &self,
        tenant_id: Uuid,
        identity: &str,
        ip: &IpAddr,
        max_attempts: u32,
        lockout_duration_secs: u64,
    ) -> SecurityResult<LockoutDecision> {
        let key = Self::key(tenant_id, identity, ip);
        Ok(self
            .state
            .operate(&key, |entry, now| {
                if let Some((record, deadline)) = entry
                    && record.locked
                {
                    // A denied or late failed attempt must not shorten or extend
                    // the original lockout. The Cache owner expires it atomically.
                    let remaining =
                        fixed_window_reset_seconds(deadline.saturating_duration_since(now));
                    return LocalAdmissionMutation::Keep(decision(*record, Some(remaining)));
                }
                let count = entry
                    .map_or(0, |(record, _)| record.failed_count)
                    .saturating_add(1);
                let locked = count >= max_attempts;
                let record = AttemptRecord {
                    failed_count: count,
                    max_attempts,
                    locked,
                };
                LocalAdmissionMutation::Set {
                    value: record,
                    // An active lockout lives for the requested lock duration,
                    // even when it exceeds the ordinary failure-record TTL.
                    retain_for: if locked {
                        Duration::from_secs(lockout_duration_secs)
                    } else {
                        self.idle_ttl
                    },
                    result: decision(record, locked.then_some(lockout_duration_secs)),
                }
            })
            .await?)
    }

    async fn record_success(
        &self,
        tenant_id: Uuid,
        identity: &str,
        ip: &IpAddr,
    ) -> SecurityResult<()> {
        let key = Self::key(tenant_id, identity, ip);
        self.state
            .operate(&key, |_, _| LocalAdmissionMutation::Remove(()))
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_brute_force_lockout_flow() {
        let tracker = CacheBruteForceTracker::default();
        let tenant_id = Uuid::new_v4();
        let ip: IpAddr = "192.168.1.50".parse().unwrap();
        let user = "admin@example.com";

        // Initial check: not locked
        let d = tracker.check_lockout(tenant_id, user, &ip).await.unwrap();
        assert!(!d.is_locked);
        assert_eq!(d.failed_attempts, 0);

        // Attempt 1 fails (max 3)
        let d1 = tracker
            .record_failure(tenant_id, user, &ip, 3, 900)
            .await
            .unwrap();
        assert!(!d1.is_locked);
        assert_eq!(d1.failed_attempts, 1);

        // Attempt 2 fails
        let d2 = tracker
            .record_failure(tenant_id, user, &ip, 3, 900)
            .await
            .unwrap();
        assert!(!d2.is_locked);
        assert_eq!(d2.failed_attempts, 2);

        // Attempt 3 fails -> Lockout triggered!
        let d3 = tracker
            .record_failure(tenant_id, user, &ip, 3, 900)
            .await
            .unwrap();
        assert!(d3.is_locked);
        assert_eq!(d3.failed_attempts, 3);
        assert!(d3.remaining_lockout_secs.is_some());

        // Subsequent check verifies lockout is active
        let d_check = tracker.check_lockout(tenant_id, user, &ip).await.unwrap();
        assert!(d_check.is_locked);

        // Successful login clears the lockout
        tracker.record_success(tenant_id, user, &ip).await.unwrap();
        let d_after = tracker.check_lockout(tenant_id, user, &ip).await.unwrap();
        assert!(!d_after.is_locked);
        assert_eq!(d_after.failed_attempts, 0);
    }

    #[tokio::test]
    async fn test_brute_force_resets_after_expired_lockout() {
        let tracker = CacheBruteForceTracker::default();
        let tenant_id = Uuid::new_v4();
        let ip: IpAddr = "192.168.1.51".parse().unwrap();
        let user = "expired@example.com";

        let locked = tracker
            .record_failure(tenant_id, user, &ip, 1, 0)
            .await
            .unwrap();
        assert!(locked.is_locked);
        assert_eq!(locked.failed_attempts, 1);

        let checked = tracker.check_lockout(tenant_id, user, &ip).await.unwrap();
        assert!(!checked.is_locked);
        assert_eq!(checked.failed_attempts, 0);

        let fresh = tracker
            .record_failure(tenant_id, user, &ip, 3, 60)
            .await
            .unwrap();
        assert!(!fresh.is_locked);
        assert_eq!(fresh.failed_attempts, 1);
    }

    #[tokio::test]
    async fn cache_brute_force_saturation_denies_untracked_login_and_preserves_lockout() {
        let tracker: MokaBruteForceTracker = CacheBruteForceTracker::new(1, Duration::ZERO);
        let tenant = Uuid::new_v4();
        let ip = "192.0.2.10".parse::<IpAddr>().unwrap();
        assert!(
            !tracker
                .check_lockout(tenant, "first", &ip)
                .await
                .unwrap()
                .is_locked
        );
        let capacity = tracker
            .check_lockout(tenant, "other", &ip)
            .await
            .unwrap_err();
        assert!(matches!(
            capacity,
            crate::SecurityError::AdmissionUnavailable {
                retry_after_secs: Some(_)
            }
        ));
        assert!(
            tracker
                .record_failure(tenant, "first", &ip, 1, 600)
                .await
                .unwrap()
                .is_locked
        );
        let active = tracker.check_lockout(tenant, "first", &ip).await.unwrap();
        assert!(active.is_locked);
        assert_eq!(active.failed_attempts, 1);
        assert!(active.remaining_lockout_secs.unwrap() > 1);
        // Verify the actual retained deadline, not only the reported lock duration.
        let key = CacheBruteForceTracker::key(tenant, "first", &ip);
        let retention = tracker
            .state
            .operate(&key, |entry, now| {
                LocalAdmissionMutation::Keep(entry.unwrap().1.saturating_duration_since(now))
            })
            .await
            .unwrap();
        assert!(retention > tracker.idle_ttl);
        assert!(matches!(
            tracker.record_failure(tenant, "other", &ip, 1, 600).await,
            Err(crate::SecurityError::AdmissionUnavailable { .. })
        ));
        tracker.record_success(tenant, "first", &ip).await.unwrap();
        assert!(
            !tracker
                .check_lockout(tenant, "other", &ip)
                .await
                .unwrap()
                .is_locked
        );
    }

    #[tokio::test]
    async fn cache_brute_force_late_failure_does_not_shorten_an_active_lockout() {
        let tracker = CacheBruteForceTracker::default();
        let tenant = Uuid::new_v4();
        let ip = "192.0.2.11".parse::<IpAddr>().unwrap();
        tracker
            .record_failure(tenant, "user", &ip, 1, 600)
            .await
            .unwrap();
        let locked = tracker
            .record_failure(tenant, "user", &ip, 1, 0)
            .await
            .unwrap();
        assert!(locked.is_locked);
        assert_eq!(locked.failed_attempts, 1);
        assert!(locked.remaining_lockout_secs.unwrap() > 1);
    }

    #[test]
    fn cache_brute_force_identity_and_ipv6_delimiters_do_not_collide() {
        let tenant = Uuid::new_v4();
        let ip_a: IpAddr = "db8::1".parse().unwrap();
        let ip_b: IpAddr = "2001:db8::1".parse().unwrap();
        assert_ne!(
            CacheBruteForceTracker::key(tenant, "user:2001", &ip_a),
            CacheBruteForceTracker::key(tenant, "user", &ip_b),
        );
        assert_eq!(
            CacheBruteForceTracker::key(tenant, " USER ", &ip_a),
            CacheBruteForceTracker::key(tenant, "user", &ip_a),
        );
    }
}
