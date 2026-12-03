use crate::error::Error;
use crate::error::Result;
use async_trait::async_trait;
use moka::future::Cache;
use once_cell::sync::Lazy;
use sea_orm::DatabaseConnection;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[cfg(test)]
use rustok_core::UserRole;

use rustok_api::Permission;
use rustok_rbac::{
    AuthorizationDecision, DeniedReasonKind, PermissionCache, PermissionCacheLookup,
    PermissionResolution, PermissionResolver, RuntimePermissionResolver,
    SeaOrmRelationPermissionStore, authorize_all_permissions, authorize_any_permission,
    authorize_permission, invalidate_cached_permissions,
};

pub(crate) type ServerRuntimePermissionResolver =
    RuntimePermissionResolver<SeaOrmRelationPermissionStore, MokaPermissionCache, Error>;

// Preserve storage failures while treating exhausted cache consistency checks
// as unavailable authority, never as a successful empty permission decision.
impl From<rustok_rbac::PermissionCacheResolutionError<sea_orm::DbErr>> for Error {
    fn from(error: rustok_rbac::PermissionCacheResolutionError<sea_orm::DbErr>) -> Self {
        match error {
            rustok_rbac::PermissionCacheResolutionError::Store(error) => Error::Database(error),
            rustok_rbac::PermissionCacheResolutionError::Invalidated => {
                Error::Cache("permission resolution invalidated during every attempt".to_string())
            }
        }
    }
}

/// Feed authenticated request evidence to the canonical owner policy engine.
/// A matching snapshot preserves the caller's permission ceiling.
struct RequestPermissionResolver {
    db: DatabaseConnection,
    runtime: ServerRuntimePermissionResolver,
}

#[async_trait]
impl PermissionResolver for RequestPermissionResolver {
    type Error = Error;

    async fn resolve_permissions(
        &self,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
    ) -> Result<PermissionResolution> {
        super::rbac_request_scope::ensure_scope_authority(Some(&self.db), tenant_id, user_id)
            .await?;
        if let Some(permissions) =
            super::rbac_request_scope::checked_permissions_for(tenant_id, user_id)?
        {
            return Ok(PermissionResolution {
                permissions,
                cache_hit: false,
            });
        }
        self.runtime.resolve_permissions(tenant_id, user_id).await
    }
}

#[derive(Clone, Copy)]
pub(crate) enum AuthorizationCheck<'a> {
    Single(&'a Permission),
    Any(&'a [Permission]),
    All(&'a [Permission]),
}

pub(crate) struct AuthorizationRuntimeOutcome {
    pub decision: AuthorizationDecision,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct RbacResolverMetricsSnapshot {
    pub permission_cache_hits: u64,
    pub permission_cache_misses: u64,
    pub permission_checks_allowed: u64,
    pub permission_checks_denied: u64,
    pub permission_check_latency_ms_total: u64,
    pub permission_check_latency_samples: u64,
    pub permission_lookup_latency_ms_total: u64,
    pub permission_lookup_latency_samples: u64,
    pub denied_no_permissions_resolved: u64,
    pub denied_missing_permissions: u64,
    pub denied_unknown: u64,
    pub claim_role_mismatch_total: u64,
    pub engine_decisions_policy_total: u64,
    pub engine_eval_duration_ms_total: u64,
    pub engine_eval_duration_samples: u64,
}

static RBAC_PERMISSION_CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static RBAC_PERMISSION_CACHE_MISSES: AtomicU64 = AtomicU64::new(0);
static RBAC_PERMISSION_CHECKS_ALLOWED: AtomicU64 = AtomicU64::new(0);
static RBAC_PERMISSION_CHECKS_DENIED: AtomicU64 = AtomicU64::new(0);
static RBAC_PERMISSION_CHECK_LATENCY_MS_TOTAL: AtomicU64 = AtomicU64::new(0);
static RBAC_PERMISSION_CHECK_LATENCY_SAMPLES: AtomicU64 = AtomicU64::new(0);
static RBAC_PERMISSION_LOOKUP_LATENCY_MS_TOTAL: AtomicU64 = AtomicU64::new(0);
static RBAC_PERMISSION_LOOKUP_LATENCY_SAMPLES: AtomicU64 = AtomicU64::new(0);
static RBAC_DENIED_NO_PERMISSIONS_RESOLVED: AtomicU64 = AtomicU64::new(0);
static RBAC_DENIED_MISSING_PERMISSIONS: AtomicU64 = AtomicU64::new(0);
static RBAC_DENIED_UNKNOWN: AtomicU64 = AtomicU64::new(0);
static RBAC_CLAIM_ROLE_MISMATCH_TOTAL: AtomicU64 = AtomicU64::new(0);
static RBAC_ENGINE_DECISIONS_POLICY_TOTAL: AtomicU64 = AtomicU64::new(0);
static RBAC_ENGINE_EVAL_DURATION_MS_TOTAL: AtomicU64 = AtomicU64::new(0);
static RBAC_ENGINE_EVAL_DURATION_SAMPLES: AtomicU64 = AtomicU64::new(0);
static RBAC_PERMISSION_CACHE_GLOBAL_EPOCH: AtomicU32 = AtomicU32::new(1);
static RBAC_PERMISSION_CACHE_EPOCH_EXHAUSTED: AtomicBool = AtomicBool::new(false);

const RBAC_PERMISSION_CACHE_MAX_WEIGHT_BYTES: u64 = 16 * 1024 * 1024;
const RBAC_PERMISSION_CACHE_LOOKUP_ATTEMPTS: usize = 4;
const RBAC_PERMISSION_CACHE_EPOCH_STRIPES: usize = 64;

type PermissionCacheKey = (uuid::Uuid, uuid::Uuid);

static RBAC_PERMISSION_CACHE_KEY_EPOCHS: Lazy<[AtomicU32; RBAC_PERMISSION_CACHE_EPOCH_STRIPES]> =
    Lazy::new(|| std::array::from_fn(|_| AtomicU32::new(1)));

#[derive(Clone)]
struct CachedPermissionSnapshot {
    token: u64,
    permissions: Vec<Permission>,
    revision: Option<std::sync::Arc<rustok_rbac::StaticActorAuthorityRevision>>,
}

static USER_PERMISSION_CACHE: Lazy<Cache<PermissionCacheKey, CachedPermissionSnapshot>> =
    Lazy::new(|| {
        Cache::builder()
            .weigher(permission_cache_entry_weight)
            .max_capacity(RBAC_PERMISSION_CACHE_MAX_WEIGHT_BYTES)
            .time_to_live(Duration::from_secs(60))
            .build()
    });

fn permission_cache_entry_weight(
    _key: &PermissionCacheKey,
    snapshot: &CachedPermissionSnapshot,
) -> u32 {
    let weight = std::mem::size_of::<PermissionCacheKey>()
        .saturating_add(std::mem::size_of::<CachedPermissionSnapshot>())
        .saturating_add(
            snapshot
                .permissions
                .len()
                .saturating_mul(std::mem::size_of::<Permission>()),
        )
        .saturating_add(snapshot.revision.as_ref().map_or(0, |revision| {
            revision
                .estimated_heap_bytes()
                .saturating_add(2 * std::mem::size_of::<usize>())
        }));
    weight.clamp(1, u32::MAX as usize) as u32
}

fn permission_cache_epoch_stripe(key: &PermissionCacheKey) -> usize {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    (hasher.finish() as usize) % RBAC_PERMISSION_CACHE_EPOCH_STRIPES
}

fn permission_cache_token(global_epoch: u32, key_epoch: u32) -> u64 {
    (u64::from(global_epoch) << 32) | u64::from(key_epoch)
}

fn current_permission_cache_token(key: &PermissionCacheKey) -> Option<u64> {
    if RBAC_PERMISSION_CACHE_EPOCH_EXHAUSTED.load(Ordering::Acquire) {
        return None;
    }

    let global_epoch = RBAC_PERMISSION_CACHE_GLOBAL_EPOCH.load(Ordering::Acquire);
    let key_epoch = RBAC_PERMISSION_CACHE_KEY_EPOCHS[permission_cache_epoch_stripe(key)]
        .load(Ordering::Acquire);
    if RBAC_PERMISSION_CACHE_EPOCH_EXHAUSTED.load(Ordering::Acquire) {
        return None;
    }
    Some(permission_cache_token(global_epoch, key_epoch))
}

/// The same bounded local token fences cache fills and admitted request scopes.
/// None is terminal epoch exhaustion, never a usable token.
pub(crate) fn request_authority_epoch(tenant_id: uuid::Uuid, actor_id: uuid::Uuid) -> Option<u64> {
    current_permission_cache_token(&(tenant_id, actor_id))
}

fn advance_permission_cache_epoch(epoch: &AtomicU32) {
    let mut current = epoch.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(1) else {
            RBAC_PERMISSION_CACHE_EPOCH_EXHAUSTED.store(true, Ordering::Release);
            return;
        };
        match epoch.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return,
            Err(observed) => current = observed,
        }
    }
}

fn advance_permission_cache_key_epoch(key: &PermissionCacheKey) {
    advance_permission_cache_epoch(
        &RBAC_PERMISSION_CACHE_KEY_EPOCHS[permission_cache_epoch_stripe(key)],
    );
}

fn advance_permission_cache_global_epoch() {
    advance_permission_cache_epoch(&RBAC_PERMISSION_CACHE_GLOBAL_EPOCH);
}

pub(crate) async fn invalidate_user_permissions_cache(
    tenant_id: &uuid::Uuid,
    user_id: &uuid::Uuid,
) {
    let cache = MokaPermissionCache;
    invalidate_cached_permissions(&cache, tenant_id, user_id).await;
}

pub(crate) async fn invalidate_all_user_permissions_cache() {
    super::rbac_request_scope::invalidate_current_rbac_request_scope_for_all();
    advance_permission_cache_global_epoch();
    USER_PERMISSION_CACHE.invalidate_all();
    USER_PERMISSION_CACHE.run_pending_tasks().await;
}

pub(crate) async fn invalidate_user_rbac_caches(tenant_id: &uuid::Uuid, user_id: &uuid::Uuid) {
    invalidate_user_permissions_cache(tenant_id, user_id).await;
}

pub(crate) async fn authorize_request(
    db: &DatabaseConnection,
    tenant_id: &uuid::Uuid,
    user_id: &uuid::Uuid,
    check: AuthorizationCheck<'_>,
) -> Result<AuthorizationRuntimeOutcome> {
    let started_at = Instant::now();
    let resolver = RequestPermissionResolver {
        db: db.clone(),
        runtime: resolver(db),
    };
    let decision = match check {
        AuthorizationCheck::Single(permission) => {
            authorize_permission(&resolver, tenant_id, user_id, permission).await?
        }
        AuthorizationCheck::Any(permissions) => {
            authorize_any_permission(&resolver, tenant_id, user_id, permissions).await?
        }
        AuthorizationCheck::All(permissions) => {
            authorize_all_permissions(&resolver, tenant_id, user_id, permissions).await?
        }
    };

    Ok(AuthorizationRuntimeOutcome {
        decision,
        latency_ms: started_at.elapsed().as_millis() as u64,
    })
}

pub(crate) fn observe_authorization_decision(decision: &AuthorizationDecision, latency_ms: u64) {
    record_permission_cache_result(decision.cache_hit);
    record_permission_check_result(decision.allowed);
    record_permission_check_latency(latency_ms);
    record_engine_decision();
    record_engine_eval_duration(latency_ms);

    if let Some((denied_reason_kind, _)) = decision.denied_reason.as_ref() {
        record_denied_reason_bucket(*denied_reason_kind);
    }
}

pub(crate) fn resolver(db: &DatabaseConnection) -> ServerRuntimePermissionResolver {
    RuntimePermissionResolver::new(
        SeaOrmRelationPermissionStore::new(db.clone()),
        MokaPermissionCache,
    )
}

pub(crate) fn record_permission_cache_result(cache_hit: bool) {
    if cache_hit {
        RBAC_PERMISSION_CACHE_HITS.fetch_add(1, Ordering::Relaxed);
    } else {
        RBAC_PERMISSION_CACHE_MISSES.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) fn record_permission_check_result(allowed: bool) {
    if allowed {
        RBAC_PERMISSION_CHECKS_ALLOWED.fetch_add(1, Ordering::Relaxed);
    } else {
        RBAC_PERMISSION_CHECKS_DENIED.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) fn record_permission_check_latency(latency_ms: u64) {
    RBAC_PERMISSION_CHECK_LATENCY_MS_TOTAL.fetch_add(latency_ms, Ordering::Relaxed);
    RBAC_PERMISSION_CHECK_LATENCY_SAMPLES.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn record_permission_lookup_latency(latency_ms: u64) {
    RBAC_PERMISSION_LOOKUP_LATENCY_MS_TOTAL.fetch_add(latency_ms, Ordering::Relaxed);
    RBAC_PERMISSION_LOOKUP_LATENCY_SAMPLES.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn record_denied_reason_bucket(denied_reason_kind: DeniedReasonKind) {
    match denied_reason_kind {
        DeniedReasonKind::NoPermissionsResolved => {
            RBAC_DENIED_NO_PERMISSIONS_RESOLVED.fetch_add(1, Ordering::Relaxed);
        }
        DeniedReasonKind::MissingPermissions => {
            RBAC_DENIED_MISSING_PERMISSIONS.fetch_add(1, Ordering::Relaxed);
        }
        DeniedReasonKind::Unknown => {
            RBAC_DENIED_UNKNOWN.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub(crate) fn record_claim_role_mismatch() {
    RBAC_CLAIM_ROLE_MISMATCH_TOTAL.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn record_engine_decision() {
    RBAC_ENGINE_DECISIONS_POLICY_TOTAL.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn record_engine_eval_duration(latency_ms: u64) {
    RBAC_ENGINE_EVAL_DURATION_MS_TOTAL.fetch_add(latency_ms, Ordering::Relaxed);
    RBAC_ENGINE_EVAL_DURATION_SAMPLES.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn metrics_snapshot() -> RbacResolverMetricsSnapshot {
    RbacResolverMetricsSnapshot {
        permission_cache_hits: RBAC_PERMISSION_CACHE_HITS.load(Ordering::Relaxed),
        permission_cache_misses: RBAC_PERMISSION_CACHE_MISSES.load(Ordering::Relaxed),
        permission_checks_allowed: RBAC_PERMISSION_CHECKS_ALLOWED.load(Ordering::Relaxed),
        permission_checks_denied: RBAC_PERMISSION_CHECKS_DENIED.load(Ordering::Relaxed),
        permission_check_latency_ms_total: RBAC_PERMISSION_CHECK_LATENCY_MS_TOTAL
            .load(Ordering::Relaxed),
        permission_check_latency_samples: RBAC_PERMISSION_CHECK_LATENCY_SAMPLES
            .load(Ordering::Relaxed),
        permission_lookup_latency_ms_total: RBAC_PERMISSION_LOOKUP_LATENCY_MS_TOTAL
            .load(Ordering::Relaxed),
        permission_lookup_latency_samples: RBAC_PERMISSION_LOOKUP_LATENCY_SAMPLES
            .load(Ordering::Relaxed),
        denied_no_permissions_resolved: RBAC_DENIED_NO_PERMISSIONS_RESOLVED.load(Ordering::Relaxed),
        denied_missing_permissions: RBAC_DENIED_MISSING_PERMISSIONS.load(Ordering::Relaxed),
        denied_unknown: RBAC_DENIED_UNKNOWN.load(Ordering::Relaxed),
        claim_role_mismatch_total: RBAC_CLAIM_ROLE_MISMATCH_TOTAL.load(Ordering::Relaxed),
        engine_decisions_policy_total: RBAC_ENGINE_DECISIONS_POLICY_TOTAL.load(Ordering::Relaxed),
        engine_eval_duration_ms_total: RBAC_ENGINE_EVAL_DURATION_MS_TOTAL.load(Ordering::Relaxed),
        engine_eval_duration_samples: RBAC_ENGINE_EVAL_DURATION_SAMPLES.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
pub(crate) fn reset_metrics_for_tests() {
    RBAC_PERMISSION_CACHE_HITS.store(0, Ordering::Relaxed);
    RBAC_PERMISSION_CACHE_MISSES.store(0, Ordering::Relaxed);
    RBAC_PERMISSION_CHECKS_ALLOWED.store(0, Ordering::Relaxed);
    RBAC_PERMISSION_CHECKS_DENIED.store(0, Ordering::Relaxed);
    RBAC_PERMISSION_CHECK_LATENCY_MS_TOTAL.store(0, Ordering::Relaxed);
    RBAC_PERMISSION_CHECK_LATENCY_SAMPLES.store(0, Ordering::Relaxed);
    RBAC_PERMISSION_LOOKUP_LATENCY_MS_TOTAL.store(0, Ordering::Relaxed);
    RBAC_PERMISSION_LOOKUP_LATENCY_SAMPLES.store(0, Ordering::Relaxed);
    RBAC_DENIED_NO_PERMISSIONS_RESOLVED.store(0, Ordering::Relaxed);
    RBAC_DENIED_MISSING_PERMISSIONS.store(0, Ordering::Relaxed);
    RBAC_DENIED_UNKNOWN.store(0, Ordering::Relaxed);
    RBAC_CLAIM_ROLE_MISMATCH_TOTAL.store(0, Ordering::Relaxed);
    RBAC_ENGINE_DECISIONS_POLICY_TOTAL.store(0, Ordering::Relaxed);
    RBAC_ENGINE_EVAL_DURATION_MS_TOTAL.store(0, Ordering::Relaxed);
    RBAC_ENGINE_EVAL_DURATION_SAMPLES.store(0, Ordering::Relaxed);
}

#[derive(Clone)]
pub(crate) struct MokaPermissionCache;

#[async_trait]
impl PermissionCache for MokaPermissionCache {
    fn supports_static_revisions(&self) -> bool {
        true
    }

    async fn get(&self, tenant_id: &uuid::Uuid, user_id: &uuid::Uuid) -> Option<Vec<Permission>> {
        self.lookup(tenant_id, user_id).await.into_parts().0
    }

    async fn insert(
        &self,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
        permissions: Vec<Permission>,
    ) {
        let key = (*tenant_id, *user_id);
        let Some(token) = current_permission_cache_token(&key) else {
            return;
        };
        self.insert_if_current(tenant_id, user_id, token, permissions)
            .await;
    }

    async fn invalidate(&self, tenant_id: &uuid::Uuid, user_id: &uuid::Uuid) {
        super::rbac_request_scope::invalidate_current_rbac_request_scope(tenant_id, user_id);
        let key = (*tenant_id, *user_id);
        advance_permission_cache_key_epoch(&key);
        USER_PERMISSION_CACHE.invalidate(&key).await;
    }

    async fn lookup(&self, tenant_id: &uuid::Uuid, user_id: &uuid::Uuid) -> PermissionCacheLookup {
        let key = (*tenant_id, *user_id);
        for _ in 0..RBAC_PERMISSION_CACHE_LOOKUP_ATTEMPTS {
            let Some(token) = current_permission_cache_token(&key) else {
                return PermissionCacheLookup::new(None, 0);
            };
            let snapshot = USER_PERMISSION_CACHE.get(&key).await;
            if current_permission_cache_token(&key) != Some(token) {
                continue;
            }

            match snapshot {
                Some(snapshot) if snapshot.token == token => {
                    return PermissionCacheLookup::with_revision(
                        snapshot.permissions,
                        token,
                        snapshot.revision,
                    );
                }
                Some(_) => {
                    USER_PERMISSION_CACHE.invalidate(&key).await;
                }
                None => {}
            }
            return PermissionCacheLookup::new(None, token);
        }

        PermissionCacheLookup::new(None, current_permission_cache_token(&key).unwrap_or(0))
    }

    async fn is_lookup_current(
        &self,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
        token: u64,
    ) -> bool {
        current_permission_cache_token(&(*tenant_id, *user_id)) == Some(token)
    }

    async fn insert_if_current(
        &self,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
        token: u64,
        permissions: Vec<Permission>,
    ) -> bool {
        self.insert_bound_if_current(tenant_id, user_id, token, permissions, None)
            .await
    }

    async fn insert_bound_if_current(
        &self,
        tenant_id: &uuid::Uuid,
        user_id: &uuid::Uuid,
        token: u64,
        permissions: Vec<Permission>,
        revision: Option<std::sync::Arc<rustok_rbac::StaticActorAuthorityRevision>>,
    ) -> bool {
        let key = (*tenant_id, *user_id);
        if current_permission_cache_token(&key) != Some(token) {
            return false;
        }

        USER_PERMISSION_CACHE
            .insert(
                key,
                CachedPermissionSnapshot {
                    token,
                    permissions,
                    revision,
                },
            )
            .await;
        if current_permission_cache_token(&key) != Some(token) {
            USER_PERMISSION_CACHE.invalidate(&key).await;
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::_entities::{roles, user_roles};
    use crate::models::{tenants, users as user_models};
    use chrono::Utc;
    use rustok_api::{Action, Resource};
    use rustok_core::UserStatus;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_rbac::RelationPermissionStore;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    use sea_orm::{ConnectionTrait, Set};
    use serial_test::serial;

    #[tokio::test]
    async fn invalidated_permission_resolution_maps_to_safe_error() {
        use axum::{body::to_bytes, http::StatusCode, response::IntoResponse};
        use rustok_rbac::PermissionCacheResolutionError;

        let failure: PermissionCacheResolutionError<sea_orm::DbErr> =
            PermissionCacheResolutionError::Invalidated;
        let error = Error::from(failure);
        assert!(matches!(&error, Error::Cache(_)));
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let payload = std::str::from_utf8(&body).unwrap();
        assert!(payload.contains("internal_error"));
        assert!(!payload.contains("invalidated"));
        assert!(!payload.contains("cache"));

        let error = Error::from(PermissionCacheResolutionError::Store(
            sea_orm::DbErr::Custom("original storage failure".into()),
        ));
        assert!(
            matches!(error, Error::Database(sea_orm::DbErr::Custom(message))
            if message == "original storage failure")
        );
    }

    async fn insert_tenant_and_user(
        db: &impl ConnectionTrait,
        tenant_slug: &str,
        email: &str,
    ) -> (uuid::Uuid, uuid::Uuid) {
        let tenant_id = rustok_core::generate_id();
        let user_id = rustok_core::generate_id();

        tenants::Entity::insert(tenants::ActiveModel {
            id: Set(tenant_id),
            name: Set("Test tenant".to_string()),
            slug: Set(tenant_slug.to_string()),
            domain: Set(None),
            settings: Set(serde_json::json!({})),
            default_locale: Set("en".to_string()),
            is_active: Set(true),
            created_at: Set(Utc::now().into()),
            updated_at: Set(Utc::now().into()),
        })
        .exec(db)
        .await
        .expect("failed to insert tenant");

        user_models::Entity::insert(user_models::ActiveModel {
            failed_login_count: Set(0),
            locked_until: Set(None),
            password_changed_at: Set(None),
            recovery_revision: sea_orm::ActiveValue::NotSet,
            id: Set(user_id),
            tenant_id: Set(tenant_id),
            email: Set(email.to_string()),
            password_hash: Set("hash".to_string()),
            name: Set(None),
            status: Set(UserStatus::Active),
            email_verified_at: Set(None),
            last_login_at: Set(None),
            metadata: Set(serde_json::json!({})),
            created_at: Set(Utc::now().into()),
            updated_at: Set(Utc::now().into()),
        })
        .exec(db)
        .await
        .expect("failed to insert user");

        (tenant_id, user_id)
    }

    #[test]
    fn permission_cache_weight_grows_with_permission_count() {
        let key = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let one = permission_cache_entry_weight(
            &key,
            &CachedPermissionSnapshot {
                token: 1,
                revision: None,
                permissions: vec![Permission::new(Resource::Users, Action::Read)],
            },
        );
        let many = permission_cache_entry_weight(
            &key,
            &CachedPermissionSnapshot {
                token: 1,
                revision: None,
                permissions: vec![Permission::new(Resource::Users, Action::Read); 32],
            },
        );

        assert!(many > one);
        assert!(one as usize >= std::mem::size_of::<PermissionCacheKey>());
    }

    #[tokio::test]
    #[serial]
    async fn full_permission_cache_invalidation_removes_unknown_user_entries() {
        let tenant_id = uuid::Uuid::new_v4();
        let user_id = uuid::Uuid::new_v4();
        let cache = MokaPermissionCache;
        cache
            .insert(
                &tenant_id,
                &user_id,
                vec![Permission::new(Resource::Users, Action::Read)],
            )
            .await;
        assert!(cache.get(&tenant_id, &user_id).await.is_some());

        invalidate_all_user_permissions_cache().await;

        assert!(cache.get(&tenant_id, &user_id).await.is_none());
    }

    #[tokio::test]
    #[serial]
    async fn targeted_invalidation_preserves_an_unrelated_epoch_stripe() {
        invalidate_all_user_permissions_cache().await;
        let tenant_id = uuid::Uuid::new_v4();
        let first_user_id = uuid::Uuid::new_v4();
        let first_key = (tenant_id, first_user_id);
        let first_stripe = permission_cache_epoch_stripe(&first_key);
        let second_user_id = loop {
            let candidate = uuid::Uuid::new_v4();
            if permission_cache_epoch_stripe(&(tenant_id, candidate)) != first_stripe {
                break candidate;
            }
        };
        let cache = MokaPermissionCache;
        cache
            .insert(&tenant_id, &first_user_id, vec![Permission::USERS_READ])
            .await;
        cache
            .insert(&tenant_id, &second_user_id, vec![Permission::USERS_LIST])
            .await;

        invalidate_user_permissions_cache(&tenant_id, &first_user_id).await;

        assert!(cache.get(&tenant_id, &first_user_id).await.is_none());
        assert_eq!(
            cache.get(&tenant_id, &second_user_id).await,
            Some(vec![Permission::USERS_LIST])
        );
    }

    #[tokio::test]
    #[serial]
    async fn stale_permission_fill_is_rejected_after_invalidation() {
        invalidate_all_user_permissions_cache().await;
        let tenant_id = uuid::Uuid::new_v4();
        let user_id = uuid::Uuid::new_v4();
        let cache = MokaPermissionCache;
        let (_, stale_token) = cache.lookup(&tenant_id, &user_id).await.into_parts();

        invalidate_user_permissions_cache(&tenant_id, &user_id).await;
        let published = cache
            .insert_if_current(
                &tenant_id,
                &user_id,
                stale_token,
                vec![Permission::SETTINGS_MANAGE],
            )
            .await;

        assert!(!published);
        assert!(cache.get(&tenant_id, &user_id).await.is_none());
    }

    #[tokio::test]
    #[serial]
    async fn revision_bound_cache_rejects_raw_grant_aba_and_checks_publication() {
        use crate::models::_entities::role_permissions;

        let db = setup_test_db_with_migrations::<Migrator>().await;
        let (tenant, user) =
            insert_tenant_and_user(&db, "revision-cache", "revision-cache@example.test").await;
        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(&db, tenant, user, UserRole::Admin)
            .await
            .unwrap();
        let resolver = resolver(&db);
        let original = resolver.resolve_permissions(&tenant, &user).await.unwrap();
        assert!(!original.cache_hit);
        let cached = USER_PERMISSION_CACHE.get(&(tenant, user)).await.unwrap();
        assert!(cached.revision.is_some());
        assert!(
            resolver
                .resolve_permissions(&tenant, &user)
                .await
                .unwrap()
                .cache_hit
        );

        // A legacy/unbound entry with exactly the current grants is not
        // reusable authority in the revision-aware production adapter.
        let cache = MokaPermissionCache;
        cache
            .insert(&tenant, &user, original.permissions.clone())
            .await;
        assert!(
            USER_PERMISSION_CACHE
                .get(&(tenant, user))
                .await
                .unwrap()
                .revision
                .is_none()
        );
        let rebound = resolver.resolve_permissions(&tenant, &user).await.unwrap();
        assert!(!rebound.cache_hit);
        assert_eq!(rebound.permissions, original.permissions);
        assert!(
            USER_PERMISSION_CACHE
                .get(&(tenant, user))
                .await
                .unwrap()
                .revision
                .is_some()
        );
        assert!(
            resolver
                .resolve_permissions(&tenant, &user)
                .await
                .unwrap()
                .cache_hit
        );

        let role = roles::Entity::find()
            .filter(roles::Column::TenantId.eq(tenant))
            .filter(roles::Column::Slug.eq(UserRole::Admin.to_string()))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let grant = role_permissions::Entity::find()
            .filter(role_permissions::Column::RoleId.eq(role.id))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        role_permissions::Entity::delete_by_id(grant.id)
            .exec(&db)
            .await
            .unwrap();
        role_permissions::Entity::insert(role_permissions::ActiveModel {
            id: Set(grant.id),
            role_id: Set(grant.role_id),
            permission_id: Set(grant.permission_id),
        })
        .exec(&db)
        .await
        .unwrap();

        let restored = resolver.resolve_permissions(&tenant, &user).await.unwrap();
        assert!(
            !restored.cache_hit,
            "equal grants must not hide revision ABA"
        );
        assert_eq!(restored.permissions, original.permissions);
        assert!(
            resolver
                .resolve_permissions(&tenant, &user)
                .await
                .unwrap()
                .cache_hit
        );

        // Force raw DML during conditional publication, without a cache epoch
        // change. The first fill must not become a successful decision.
        struct RevokingCache {
            db: DatabaseConnection,
            grant_id: uuid::Uuid,
            calls: AtomicU32,
        }
        #[async_trait]
        impl PermissionCache for RevokingCache {
            fn supports_static_revisions(&self) -> bool {
                true
            }
            async fn get(&self, _: &uuid::Uuid, _: &uuid::Uuid) -> Option<Vec<Permission>> {
                None
            }
            async fn invalidate(&self, _: &uuid::Uuid, _: &uuid::Uuid) {}
            async fn insert(&self, _: &uuid::Uuid, _: &uuid::Uuid, _: Vec<Permission>) {
                if self.calls.fetch_add(1, Ordering::AcqRel) == 0 {
                    role_permissions::Entity::delete_by_id(self.grant_id)
                        .exec(&self.db)
                        .await
                        .unwrap();
                }
            }
        }
        let cache = RevokingCache {
            db: db.clone(),
            grant_id: grant.id,
            calls: AtomicU32::new(0),
        };
        let store = SeaOrmRelationPermissionStore::new(db.clone());
        let resolved = rustok_rbac::resolve_permissions_with_cache(&store, &cache, &tenant, &user)
            .await
            .unwrap();
        assert_eq!(cache.calls.load(Ordering::Acquire), 2);
        assert_ne!(resolved.permissions, original.permissions);
        assert_eq!(
            resolved.permissions,
            rustok_rbac::resolve_persisted_permissions_on(&db, &tenant, &user)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn database_rejects_cross_tenant_role_links_and_loader_keeps_local_role() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let (tenant_a, user_a) = insert_tenant_and_user(
            &db,
            "runtime-role-filter-a",
            "runtime-role-filter-a@example.com",
        )
        .await;
        let (tenant_b, user_b) = insert_tenant_and_user(
            &db,
            "runtime-role-filter-b",
            "runtime-role-filter-b@example.com",
        )
        .await;

        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(
            &db,
            tenant_a,
            user_a,
            UserRole::Customer,
        )
        .await
        .expect("assign local role");
        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(
            &db,
            tenant_b,
            user_b,
            UserRole::Admin,
        )
        .await
        .expect("assign foreign role");

        let foreign_role = roles::Entity::find()
            .filter(roles::Column::TenantId.eq(tenant_b))
            .filter(roles::Column::Slug.eq(UserRole::Admin.to_string()))
            .one(&db)
            .await
            .expect("load foreign role")
            .expect("foreign role exists");

        assert!(
            user_roles::Entity::insert(user_roles::ActiveModel {
                id: Set(rustok_core::generate_id()),
                user_id: Set(user_a),
                role_id: Set(foreign_role.id),
            })
            .exec(&db)
            .await
            .is_err()
        );

        let store = SeaOrmRelationPermissionStore::new(db);
        let permissions = store
            .load_permissions_for_user(&tenant_a, &user_a)
            .await
            .expect("load local user permissions");
        assert!(permissions.contains(&Permission::PRODUCTS_READ));
        assert!(!permissions.contains(&Permission::USERS_MANAGE));
        assert!(
            store
                .load_permissions_for_user(&tenant_b, &user_a)
                .await
                .expect("load foreign tenant permissions")
                .is_empty()
        );
    }
}
