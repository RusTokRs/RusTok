//! Bounded process-local version admission for typed tenant caches.
//! Independent cache instances never share a token by accident. This is not
//! the shared namespace-generation authority held by a backend.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

/// Process-local admission fence for tenant-scoped typed caches.
///
/// Each cache instance owns its own fence; unrelated owner mutations must
/// not share a token. Tokens are not Redis namespace generations and must
/// never be used as shared backend keys. The bounded registry rotates the
/// default token before forgetting a tenant and fails closed on exhaustion.
#[derive(Clone)]
pub struct TenantCacheVersions {
    state: Arc<Mutex<TenantCacheVersionState>>,
    max_tenants: usize,
}

struct TenantCacheVersionState {
    next: u64,
    default: u64,
    tenants: HashMap<Uuid, u64>,
    exhausted: bool,
}

/// A tenant invalidation publishes its new token synchronously. The caller
/// can then discard the previous entry or clear all physical local entries.
pub struct TenantCacheInvalidation {
    pub old_version: Option<u64>,
    pub clear_all: bool,
}

impl TenantCacheVersions {
    pub fn new(max_tenants: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(TenantCacheVersionState {
                next: 1,
                default: 1,
                tenants: HashMap::new(),
                exhausted: false,
            })),
            max_tenants: max_tenants.max(1),
        }
    }

    pub fn token(&self, tenant_id: Uuid) -> Option<u64> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .token(tenant_id)
    }

    pub fn invalidate(&self, tenant_id: Uuid) -> TenantCacheInvalidation {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old_version = state.token(tenant_id);
        let Some(next) = state.advance() else {
            return TenantCacheInvalidation {
                old_version,
                clear_all: true,
            };
        };
        let clear_all =
            !state.tenants.contains_key(&tenant_id) && state.tenants.len() >= self.max_tenants;
        if clear_all {
            state.default = next;
            state.tenants.clear();
        }
        state.tenants.insert(tenant_id, next);
        TenantCacheInvalidation {
            old_version,
            clear_all,
        }
    }

    pub fn invalidate_all(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(next) = state.advance() {
            state.default = next;
        }
        state.tenants.clear();
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn tracked_tenants(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tenants
            .len()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn exhaust_versions(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next = u64::MAX;
    }
}

impl TenantCacheVersionState {
    fn token(&self, tenant_id: Uuid) -> Option<u64> {
        if self.exhausted {
            return None;
        }
        Some(
            self.tenants
                .get(&tenant_id)
                .copied()
                .unwrap_or(self.default),
        )
    }

    fn advance(&mut self) -> Option<u64> {
        if self.exhausted {
            return None;
        }
        match self.next.checked_add(1) {
            Some(next) => {
                self.next = next;
                Some(next)
            }
            None => {
                self.exhausted = true;
                self.tenants.clear();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_tenant_fences_share_clones_but_not_independent_caches() {
        let locale = TenantCacheVersions::new(1);
        let channel = TenantCacheVersions::new(1);
        let clone = locale.clone();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let initial = locale.token(first);
        let receipt = clone.invalidate(first);
        assert_eq!(receipt.old_version, initial);
        assert!(!receipt.clear_all);
        let first_changed = locale.token(first);
        assert_ne!(first_changed, initial);
        assert_eq!(channel.token(first), initial);

        let receipt = locale.invalidate(second);
        assert!(receipt.clear_all);
        assert_eq!(locale.tracked_tenants(), 1);
        assert_ne!(locale.token(first), first_changed);
        assert_ne!(locale.token(first), initial);

        locale.exhaust_versions();
        assert!(clone.invalidate(first).clear_all);
        assert_eq!(locale.token(first), None);
        locale.invalidate_all();
        assert_eq!(clone.token(second), None);
        assert_eq!(channel.token(first), initial);
    }
    #[test]
    fn invalidate_all_rotates_tracked_and_default_tokens_before_reuse() {
        let versions = TenantCacheVersions::new(4);
        let first = Uuid::new_v4();
        let unseen = Uuid::new_v4();
        versions.invalidate(first);
        let old_first = versions.token(first);
        let old_unseen = versions.token(unseen);
        versions.invalidate_all();
        assert_ne!(versions.token(first), old_first);
        assert_ne!(versions.token(unseen), old_unseen);
        assert_eq!(versions.tracked_tenants(), 0);
    }
}
