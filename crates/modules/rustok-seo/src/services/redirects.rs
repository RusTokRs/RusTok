use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, Utc};
use once_cell::sync::Lazy;
use sea_orm::ActiveValue::Set;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait,
    Order, QueryFilter, QueryOrder, Statement, TransactionTrait,
};
use url::Url;
use uuid::Uuid;

use rustok_api::TenantContext;
use rustok_cache_embedded::{LocalCache, TenantCacheVersions};
use rustok_core::{DomainEvent, simple_hash};

use crate::dto::{SeoRedirectInput, SeoRedirectMatchType, SeoRedirectRecord};
use crate::entities::{seo_event_delivery, seo_index_cursor, seo_index_delivery, seo_redirect};
use crate::{SeoError, SeoResult};

use super::{
    REDIRECT_CACHE_MAX_WEIGHT_BYTES, REDIRECT_CACHE_TTL_MAX_SECONDS, RedirectCacheEntry,
    SeoService, normalize_route, redirect_cache_entry_weight,
};

const DELIVERY_STATUS_SENT: &str = "sent";
const INDEX_DELIVERY_STATUS_SENT: &str = "sent";
const INDEX_TARGET_SCOPE_KIND: &str = "kind";
const INDEX_SCOPE_KEY_ALL: &str = "*";
const INDEX_CURSOR_REPLAY_MODE_NOT_STARTED: &str = "not_started";

const MAX_REDIRECT_CACHE_TENANT_VERSIONS: usize = 16 * 1024;
const MAX_REDIRECT_CACHE_READ_ATTEMPTS: usize = 3;
type RedirectCacheKey = (Uuid, u64);

pub(super) static REDIRECT_CACHES: Lazy<RedirectCaches> =
    Lazy::new(|| RedirectCaches::new(MAX_REDIRECT_CACHE_TENANT_VERSIONS));

/// The SEO owner defines its own policy and SQL loaders. Cache owns both
/// memory bounds and non-reusable admission tokens. Versioned keys prevent a
/// stale coalesced loader from populating a newer generation after invalidation.
pub(super) struct RedirectCaches {
    versions: TenantCacheVersions,
    models: LocalCache<RedirectCacheKey, Arc<RedirectCacheEntry>>,
    lookups: LocalCache<RedirectCacheKey, Arc<RedirectLookup>>,
}

impl RedirectCaches {
    fn new(max_tenants: usize) -> Self {
        // This physical TTL is an upper bound on every persisted tenant TTL.
        // The shorter policy remains enforced at every read. The lookup also
        // requires the same fresh source Arc as the model cache.
        let max_ttl = Duration::from_secs(REDIRECT_CACHE_TTL_MAX_SECONDS as u64);
        Self {
            versions: TenantCacheVersions::new(max_tenants),
            models: LocalCache::weighted(
                max_ttl,
                REDIRECT_CACHE_MAX_WEIGHT_BYTES,
                |key: &RedirectCacheKey, entry| redirect_cache_entry_weight(&key.0, entry),
            ),
            lookups: LocalCache::weighted(
                max_ttl,
                REDIRECT_CACHE_MAX_WEIGHT_BYTES,
                |key: &RedirectCacheKey, lookup| redirect_lookup_cache_entry_weight(&key.0, lookup),
            ),
        }
    }

    pub(super) async fn invalidate(&self, tenant_id: Uuid) {
        // Publish the fence before awaiting physical eviction.
        let receipt = self.versions.invalidate(tenant_id);
        if receipt.clear_all {
            self.models.invalidate_all().await;
            self.lookups.invalidate_all().await;
        } else if let Some(old_version) = receipt.old_version {
            let key = (tenant_id, old_version);
            self.models.invalidate(&key).await;
            self.lookups.invalidate(&key).await;
        }
    }

    pub(super) async fn invalidate_all(&self) {
        self.versions.invalidate_all();
        self.models.invalidate_all().await;
        self.lookups.invalidate_all().await;
    }

    fn is_current(&self, key: RedirectCacheKey, entry: &RedirectCacheEntry, ttl: Duration) -> bool {
        self.versions.token(key.0) == Some(key.1) && entry.loaded_at.elapsed() < ttl
    }

    async fn load_lookup<F, Fut>(
        &self,
        tenant_id: Uuid,
        ttl: Duration,
        mut load: F,
    ) -> SeoResult<Arc<RedirectLookup>>
    where
        F: FnMut() -> Fut + Send,
        Fut: Future<Output = Result<Arc<Vec<seo_redirect::Model>>, sea_orm::DbErr>> + Send,
    {
        if !ttl.is_zero() {
            for _ in 0..MAX_REDIRECT_CACHE_READ_ATTEMPTS {
                let Some(version) = self.versions.token(tenant_id) else {
                    // Exhaustion permanently disables caching; never reuse a token.
                    break;
                };
                let key = (tenant_id, version);
                let mut entry = self.models.get(&key).await;
                if entry
                    .as_ref()
                    .is_some_and(|entry| entry.loaded_at.elapsed() >= ttl)
                {
                    self.models.invalidate(&key).await;
                    entry = None;
                }
                let entry = match entry {
                    Some(entry) => entry,
                    None => match self
                        .models
                        .try_get_with(key, async {
                            Ok::<_, sea_orm::DbErr>(Arc::new(RedirectCacheEntry {
                                redirects: load().await?,
                                loaded_at: Instant::now(),
                            }))
                        })
                        .await
                    {
                        Ok(entry) => entry,
                        // A retired load cannot determine the new generation's outcome.
                        Err(_) if self.versions.token(tenant_id) != Some(version) => continue,
                        Err(error) => return Err(redirect_cache_load_error(error)),
                    },
                };

                // A hit or a coalesced fill may have crossed a commit/clear.
                if !self.is_current(key, &entry, ttl) {
                    continue;
                }

                if let Some(lookup) = self.lookups.get(&key).await
                    && Arc::ptr_eq(&lookup.source, &entry.redirects)
                    && self.is_current(key, &entry, ttl)
                {
                    return Ok(lookup);
                }

                let lookup = Arc::new(RedirectLookup::from_source(Arc::clone(&entry.redirects)));
                if !self.is_current(key, &entry, ttl) {
                    continue;
                }
                self.lookups.insert(key, Arc::clone(&lookup)).await;
                // Invalidation can also race the asynchronous lookup insertion.
                if self.is_current(key, &entry, ttl) {
                    return Ok(lookup);
                }
            }
        }

        // Disabled caching, version exhaustion or sustained churn: load the
        // authoritative SQL snapshot directly and leave both caches untouched.
        let source = load().await.map_err(redirect_cache_load_error)?;
        Ok(Arc::new(RedirectLookup::from_source(source)))
    }
}

fn redirect_cache_load_error(error: impl std::fmt::Display) -> SeoError {
    SeoError::Database(sea_orm::DbErr::Custom(format!(
        "SEO redirect cache load failed: {error}"
    )))
}

#[derive(Debug)]
struct RedirectLookup {
    source: Arc<Vec<seo_redirect::Model>>,
    exact: HashMap<String, usize>,
    wildcard_literals: HashMap<String, usize>,
    wildcard_prefix_lengths: Vec<usize>,
    wildcards: HashMap<String, RedirectWildcardBucket>,
}

#[derive(Debug, Default)]
struct RedirectWildcardBucket {
    suffix_lengths: Vec<usize>,
    suffixes: HashMap<String, usize>,
}

impl RedirectLookup {
    fn from_source(source: Arc<Vec<seo_redirect::Model>>) -> Self {
        let mut exact = HashMap::new();
        let mut wildcard_literals = HashMap::new();
        let mut wildcard_prefix_lengths = Vec::new();
        let mut wildcards: HashMap<String, RedirectWildcardBucket> = HashMap::new();

        for (source_index, redirect) in source.iter().enumerate() {
            if redirect.match_type == SeoRedirectMatchType::Exact.as_str() {
                exact
                    .entry(redirect.source_pattern.clone())
                    .or_insert(source_index);
                continue;
            }
            if redirect.match_type != SeoRedirectMatchType::Wildcard.as_str() {
                continue;
            }

            let Some((prefix, suffix)) = redirect.source_pattern.split_once('*') else {
                wildcard_literals
                    .entry(redirect.source_pattern.clone())
                    .or_insert(source_index);
                continue;
            };

            wildcard_prefix_lengths.push(prefix.len());
            let bucket = wildcards.entry(prefix.to_string()).or_default();
            bucket.suffix_lengths.push(suffix.len());
            bucket
                .suffixes
                .entry(suffix.to_string())
                .or_insert(source_index);
        }

        // More specific wildcard patterns must win regardless of database return order: prefer
        // the longest literal prefix, then the longest literal suffix.
        wildcard_prefix_lengths.sort_unstable_by(|left, right| right.cmp(left));
        wildcard_prefix_lengths.dedup();
        for bucket in wildcards.values_mut() {
            bucket
                .suffix_lengths
                .sort_unstable_by(|left, right| right.cmp(left));
            bucket.suffix_lengths.dedup();
        }

        Self {
            source,
            exact,
            wildcard_literals,
            wildcard_prefix_lengths,
            wildcards,
        }
    }

    fn matches(&self, route: &str, now: DateTime<FixedOffset>) -> Option<seo_redirect::Model> {
        if let Some(source_index) = self.exact.get(route).copied() {
            let redirect = &self.source[source_index];
            if redirect_is_live(redirect, &now) {
                return Some(redirect.clone());
            }
        }

        if let Some(source_index) = self
            .wildcard_literals
            .get(route)
            .copied()
            .filter(|source_index| redirect_is_live(&self.source[*source_index], &now))
        {
            return Some(self.source[source_index].clone());
        }

        for prefix_len in &self.wildcard_prefix_lengths {
            if *prefix_len > route.len() || !route.is_char_boundary(*prefix_len) {
                continue;
            }
            let Some(bucket) = self.wildcards.get(&route[..*prefix_len]) else {
                continue;
            };

            for suffix_len in &bucket.suffix_lengths {
                if *prefix_len + *suffix_len > route.len() {
                    continue;
                }
                let suffix_start = route.len() - *suffix_len;
                if !route.is_char_boundary(suffix_start) {
                    continue;
                }
                let Some(source_index) = bucket.suffixes.get(&route[suffix_start..]).copied()
                else {
                    continue;
                };
                let redirect = &self.source[source_index];
                if redirect_is_live(redirect, &now) {
                    return Some(redirect.clone());
                }
            }
        }

        None
    }
}

fn redirect_is_live(redirect: &seo_redirect::Model, now: &DateTime<FixedOffset>) -> bool {
    redirect.is_active
        && redirect
            .expires_at
            .as_ref()
            .map(|expires_at| expires_at > now)
            .unwrap_or(true)
}

/// Maximum hops a manual redirect write may traverse before it is conservatively
/// rejected as a cycle.
const REDIRECT_CYCLE_MAX_HOPS: usize = 16;

/// Whether a stored redirect pattern would capture `route` at runtime. Mirrors
/// `RedirectLookup::matches` (exact map, literal wildcards, prefix/suffix
/// buckets) as a pure predicate so write paths can reason about capture sets.
fn redirect_pattern_captures(match_type: &str, source_pattern: &str, route: &str) -> bool {
    if match_type == SeoRedirectMatchType::Exact.as_str() {
        return source_pattern == route;
    }
    if match_type != SeoRedirectMatchType::Wildcard.as_str() {
        return false;
    }
    let Some((prefix, suffix)) = source_pattern.split_once('*') else {
        return source_pattern == route;
    };
    route.starts_with(prefix)
        && route.len() >= prefix.len() + suffix.len()
        && route.ends_with(suffix)
}

fn redirect_lookup_cache_entry_weight(_tenant_id: &Uuid, lookup: &Arc<RedirectLookup>) -> u32 {
    let mut weight = std::mem::size_of::<RedirectCacheKey>()
        .saturating_add(std::mem::size_of::<Arc<RedirectLookup>>())
        .saturating_add(std::mem::size_of::<RedirectLookup>())
        .saturating_add(std::mem::size_of::<Arc<Vec<seo_redirect::Model>>>())
        .saturating_add(std::mem::size_of::<Vec<seo_redirect::Model>>());

    for redirect in lookup.source.iter() {
        weight = weight
            .saturating_add(std::mem::size_of::<seo_redirect::Model>())
            .saturating_add(redirect.match_type.len())
            .saturating_add(redirect.source_pattern.len())
            .saturating_add(redirect.target_url.len());
    }

    for route in lookup.exact.keys() {
        weight = weight
            .saturating_add(std::mem::size_of::<String>())
            .saturating_add(route.len())
            .saturating_add(std::mem::size_of::<usize>());
    }
    for route in lookup.wildcard_literals.keys() {
        weight = weight
            .saturating_add(std::mem::size_of::<String>())
            .saturating_add(route.len())
            .saturating_add(std::mem::size_of::<usize>());
    }
    weight = weight.saturating_add(
        lookup
            .wildcard_prefix_lengths
            .len()
            .saturating_mul(std::mem::size_of::<usize>()),
    );
    for (prefix, bucket) in &lookup.wildcards {
        weight = weight
            .saturating_add(std::mem::size_of::<String>())
            .saturating_add(prefix.len())
            .saturating_add(std::mem::size_of::<RedirectWildcardBucket>())
            .saturating_add(
                bucket
                    .suffix_lengths
                    .len()
                    .saturating_mul(std::mem::size_of::<usize>()),
            );
        for suffix in bucket.suffixes.keys() {
            weight = weight
                .saturating_add(std::mem::size_of::<String>())
                .saturating_add(suffix.len())
                .saturating_add(std::mem::size_of::<usize>());
        }
    }

    weight.clamp(1, u32::MAX as usize) as u32
}

impl SeoService {
    pub async fn list_redirects(&self, tenant_id: Uuid) -> SeoResult<Vec<SeoRedirectRecord>> {
        if tenant_id.is_nil() {
            return Err(SeoError::validation("tenant_id must not be nil"));
        }
        if !self
            .load_settings(tenant_id)
            .await?
            .submodule_redirects_enabled
        {
            return Err(SeoError::configuration(
                "SEO redirects submodule is disabled",
            ));
        }
        let items = seo_redirect::Entity::find()
            .filter(seo_redirect::Column::TenantId.eq(tenant_id))
            .order_by(seo_redirect::Column::SourcePattern, Order::Asc)
            .all(&self.db)
            .await?;
        Ok(items.into_iter().map(map_redirect_record).collect())
    }

    pub async fn upsert_redirect(
        &self,
        tenant: &TenantContext,
        input: SeoRedirectInput,
    ) -> SeoResult<SeoRedirectRecord> {
        if tenant.id.is_nil() {
            return Err(SeoError::validation("tenant_id must not be nil"));
        }
        if input.id.is_some_and(|id| id.is_nil()) {
            return Err(SeoError::validation("redirect id must not be nil"));
        }
        let settings = self.load_settings(tenant.id).await?;
        if !settings.submodule_redirects_enabled {
            return Err(SeoError::configuration(
                "SEO redirects submodule is disabled",
            ));
        }
        let source_pattern =
            normalize_source_pattern(input.source_pattern.as_str(), input.match_type)?;
        let target_url = normalize_target_url(
            input.target_url.as_str(),
            settings.allowed_redirect_hosts.as_slice(),
            "target_url",
        )?;
        if source_pattern == target_url {
            return Err(SeoError::validation(
                "source_pattern and target_url must not be identical (would cause a redirect loop)",
            ));
        }
        let status_code = normalize_redirect_status(input.status_code)?;
        // Only live writes are checked: deactivation cannot create a cycle, and
        // an operator must always be able to disable an existing loop.
        if input.is_active {
            self.ensure_no_redirect_cycle(tenant.id, &source_pattern, &target_url)
                .await?;
        }
        let now = Utc::now().fixed_offset();
        let transition_id = Uuid::new_v4();
        let txn = self.db.begin().await?;

        let record = self
            .persist_redirect_in_tx(
                &txn,
                tenant.id,
                &input,
                &source_pattern,
                &target_url,
                status_code,
                now,
            )
            .await?;
        self.publish_redirect_transition_in_tx(&txn, tenant.id, transition_id, &record)
            .await?;
        txn.commit().await?;

        super::invalidate_redirect_cache(tenant.id).await;
        Ok(record)
    }

    /// Persists one redirect row inside an existing transaction. Shared by the
    /// manual upsert and the auto-redirect rename flow so both get identical
    /// row semantics; the caller publishes the transition and commits.
    async fn persist_redirect_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        input: &SeoRedirectInput,
        source_pattern: &str,
        target_url: &str,
        status_code: i32,
        now: DateTime<FixedOffset>,
    ) -> SeoResult<SeoRedirectRecord> {
        let model = if let Some(id) = input.id {
            let Some(existing) = seo_redirect::Entity::find_by_id(id)
                .filter(seo_redirect::Column::TenantId.eq(tenant_id))
                .one(txn)
                .await?
            else {
                return Err(SeoError::NotFound);
            };
            let mut active: seo_redirect::ActiveModel = existing.into();
            active.match_type = Set(input.match_type.as_str().to_string());
            active.source_pattern = Set(source_pattern.to_string());
            active.target_url = Set(target_url.to_string());
            active.status_code = Set(status_code);
            active.expires_at = Set(input.expires_at.map(|value| value.into()));
            active.is_active = Set(input.is_active);
            active.updated_at = Set(now);
            active.update(txn).await?
        } else {
            let existing = seo_redirect::Entity::find()
                .filter(seo_redirect::Column::TenantId.eq(tenant_id))
                .filter(seo_redirect::Column::MatchType.eq(input.match_type.as_str()))
                .filter(seo_redirect::Column::SourcePattern.eq(source_pattern))
                .one(txn)
                .await?;

            if let Some(existing) = existing {
                let mut active: seo_redirect::ActiveModel = existing.into();
                active.target_url = Set(target_url.to_string());
                active.status_code = Set(status_code);
                active.expires_at = Set(input.expires_at.map(|value| value.into()));
                active.is_active = Set(input.is_active);
                active.updated_at = Set(now);
                active.update(txn).await?
            } else {
                seo_redirect::ActiveModel {
                    id: Set(Uuid::new_v4()),
                    tenant_id: Set(tenant_id),
                    match_type: Set(input.match_type.as_str().to_string()),
                    source_pattern: Set(source_pattern.to_string()),
                    target_url: Set(target_url.to_string()),
                    status_code: Set(status_code),
                    expires_at: Set(input.expires_at.map(|value| value.into())),
                    is_active: Set(input.is_active),
                    created_at: Set(now),
                    updated_at: Set(now),
                }
                .insert(txn)
                .await?
            }
        };
        Ok(map_redirect_record(model))
    }

    /// Rejects a write whose proposed target closes a redirect cycle: follows
    /// the stored matching graph from the target and fails when it reaches the
    /// proposed source, revisits a URL, or exceeds the hop budget (conservative
    /// fail-closed). Runtime resolution additionally guards self-loops; invalid
    /// input must still be rejected at the write boundary so a storable cycle
    /// can never 5xx every matching request.
    async fn ensure_no_redirect_cycle(
        &self,
        tenant_id: Uuid,
        source_pattern: &str,
        target_url: &str,
    ) -> SeoResult<()> {
        let mut visited = HashSet::from([target_url.to_string()]);
        let mut current = target_url.to_string();
        let mut hops = 0usize;
        loop {
            if current == source_pattern {
                return Err(SeoError::validation(format!(
                    "redirect chain would form a cycle at `{current}`"
                )));
            }
            if hops >= REDIRECT_CYCLE_MAX_HOPS {
                return Err(SeoError::validation(format!(
                    "redirect chain exceeds {REDIRECT_CYCLE_MAX_HOPS} hops"
                )));
            }
            let Some(next) = self.match_redirect(tenant_id, current.as_str()).await? else {
                return Ok(());
            };
            if !visited.insert(next.target_url.clone()) {
                return Err(SeoError::validation(format!(
                    "redirect chain would form a cycle at `{}`",
                    next.target_url
                )));
            }
            current = next.target_url;
            hops += 1;
        }
    }

    pub async fn auto_redirect_on_canonical_url_changed(
        &self,
        tenant_id: Uuid,
        source_event_id: Uuid,
        new_canonical_url: &str,
        old_urls: &[String],
    ) -> SeoResult<()> {
        if source_event_id.is_nil() {
            return Err(SeoError::validation(
                "canonical redirect source event ID is nil",
            ));
        }
        let settings = self.load_settings(tenant_id).await?;
        let txn = self.db.begin().await?;
        // Reserve the exact source identity before inspecting or mutating redirects.
        // This row is visible as a completed receipt only after the same
        // transaction commits every redirect and its outgoing events.
        if !claim_canonical_redirect_receipt(&txn, tenant_id, source_event_id).await? {
            txn.commit().await?;
            // Also covers a previous commit whose caller was cancelled before
            // it could invalidate this process's redirect cache.
            super::invalidate_redirect_cache(tenant_id).await;
            return Ok(());
        }
        if !settings.submodule_redirects_enabled || !settings.auto_redirect_on_slug_change {
            txn.commit().await?;
            return Ok(());
        }

        let new_url = new_canonical_url.trim();
        if new_url.is_empty() {
            txn.commit().await?;
            return Ok(());
        }

        let normalized_new_url = match normalize_target_url(
            new_url,
            settings.allowed_redirect_hosts.as_slice(),
            "new_canonical_url",
        ) {
            Ok(url) => url,
            Err(err) => {
                tracing::warn!(tenant_id = %tenant_id, new_url, error = %err, "Invalid new canonical URL for auto-redirect");
                txn.commit().await?;
                return Ok(());
            }
        };

        let now = Utc::now().fixed_offset();

        // Plan every exact source first. Invalid old URLs are warned and skipped
        // exactly as before; DB or event failures below abort the whole rename so
        // the redirect table never lands in a half-renamed state.
        let mut creates: Vec<String> = Vec::with_capacity(old_urls.len());
        for old_url in old_urls {
            let old_url = old_url.trim();
            if old_url.is_empty() || old_url == normalized_new_url {
                continue;
            }
            let source_pattern =
                match normalize_source_pattern(old_url, SeoRedirectMatchType::Exact) {
                    Ok(source_pattern) => source_pattern,
                    Err(err) => {
                        tracing::warn!(
                            tenant_id = %tenant_id,
                            source = old_url,
                            error = %err,
                            "Skipping invalid old URL for auto-redirect"
                        );
                        continue;
                    }
                };
            if source_pattern == normalized_new_url {
                continue;
            }
            creates.push(source_pattern);
        }

        // 1. Deactivate every live redirect that would capture the new canonical
        // URL (exact rows sourced at it plus wildcards covering it): the new URL
        // is now live, not a redirect source. Each deactivation publishes its
        // transition inside the same transaction.
        let capture_candidates = seo_redirect::Entity::find()
            .filter(seo_redirect::Column::TenantId.eq(tenant_id))
            .filter(seo_redirect::Column::IsActive.eq(true))
            .filter(seo_redirect::Column::MatchType.is_in([
                SeoRedirectMatchType::Exact.as_str(),
                SeoRedirectMatchType::Wildcard.as_str(),
            ]))
            .all(&txn)
            .await?;
        for item in capture_candidates {
            if !redirect_is_live(&item, &now)
                || !redirect_pattern_captures(
                    item.match_type.as_str(),
                    item.source_pattern.as_str(),
                    normalized_new_url.as_str(),
                )
            {
                continue;
            }
            let mut active: seo_redirect::ActiveModel = item.into();
            active.is_active = Set(false);
            active.updated_at = Set(now);
            let model = active.update(&txn).await?;
            let record = map_redirect_record(model);
            self.publish_redirect_transition_in_tx(&txn, tenant_id, Uuid::new_v4(), &record)
                .await?;
        }

        // 2. Create/update the 301 redirect for each old URL and 3. flatten
        // chains so nothing keeps pointing at a retired URL — one transaction,
        // one cache invalidation after commit.
        for source_pattern in creates {
            let input = SeoRedirectInput {
                id: None,
                match_type: SeoRedirectMatchType::Exact,
                source_pattern: source_pattern.clone(),
                target_url: normalized_new_url.clone(),
                status_code: 301,
                expires_at: None,
                is_active: true,
            };
            let record = self
                .persist_redirect_in_tx(
                    &txn,
                    tenant_id,
                    &input,
                    &source_pattern,
                    normalized_new_url.as_str(),
                    301,
                    now,
                )
                .await?;
            self.publish_redirect_transition_in_tx(&txn, tenant_id, Uuid::new_v4(), &record)
                .await?;

            let pointing_to_old = seo_redirect::Entity::find()
                .filter(seo_redirect::Column::TenantId.eq(tenant_id))
                .filter(seo_redirect::Column::TargetUrl.eq(source_pattern.as_str()))
                .filter(seo_redirect::Column::SourcePattern.ne(normalized_new_url.as_str()))
                .all(&txn)
                .await?;
            for item in pointing_to_old {
                let mut active: seo_redirect::ActiveModel = item.into();
                active.target_url = Set(normalized_new_url.clone());
                active.updated_at = Set(now);
                let model = active.update(&txn).await?;
                let record = map_redirect_record(model);
                self.publish_redirect_transition_in_tx(&txn, tenant_id, Uuid::new_v4(), &record)
                    .await?;
            }
        }

        txn.commit().await?;

        super::invalidate_redirect_cache(tenant_id).await;
        Ok(())
    }

    async fn publish_redirect_transition_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        transition_id: Uuid,
        record: &SeoRedirectRecord,
    ) -> SeoResult<()> {
        let (event_type, idempotency_key, event) =
            redirect_domain_event(tenant_id, transition_id, record);
        let existing = seo_event_delivery::Entity::find()
            .filter(seo_event_delivery::Column::TenantId.eq(tenant_id))
            .filter(seo_event_delivery::Column::IdempotencyKey.eq(idempotency_key.as_str()))
            .one(txn)
            .await?;
        if existing.is_some() {
            return Ok(());
        }

        let outbox_event_id = self
            .event_bus
            .publish_in_tx_with_envelope_id(txn, tenant_id, None, event)
            .await
            .map_err(|error| transactional_event_error("redirect event", error))?;
        let now = Utc::now().fixed_offset();

        seo_event_delivery::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            event_type: Set(event_type.to_string()),
            idempotency_key: Set(idempotency_key.clone()),
            source_kind: Set(Some("redirect".to_string())),
            source_id: Set(Some(record.id)),
            status: Set(DELIVERY_STATUS_SENT.to_string()),
            outbox_event_id: Set(Some(outbox_event_id)),
            last_error: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
            dispatched_at: Set(Some(now)),
        }
        .insert(txn)
        .await?;

        for target_type in ["content", "product"] {
            self.publish_redirect_reindex_in_tx(
                txn,
                tenant_id,
                event_type,
                idempotency_key.as_str(),
                target_type,
                now,
            )
            .await?;
        }

        Ok(())
    }

    async fn publish_redirect_reindex_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        seo_event_type: &str,
        idempotency_key: &str,
        target_type: &str,
        observed_at: chrono::DateTime<chrono::FixedOffset>,
    ) -> SeoResult<()> {
        let existing = seo_index_delivery::Entity::find()
            .filter(seo_index_delivery::Column::TenantId.eq(tenant_id))
            .filter(seo_index_delivery::Column::IdempotencyKey.eq(idempotency_key))
            .filter(seo_index_delivery::Column::TargetType.eq(target_type))
            .filter(seo_index_delivery::Column::TargetScopeKey.eq(INDEX_SCOPE_KEY_ALL))
            .one(txn)
            .await?;
        if existing.is_some() {
            upsert_index_cursor_in_tx(txn, tenant_id, target_type, observed_at).await?;
            return Ok(());
        }

        let outbox_event_id = self
            .event_bus
            .publish_in_tx_with_envelope_id(
                txn,
                tenant_id,
                None,
                DomainEvent::ReindexRequested {
                    target_type: target_type.to_string(),
                    target_id: None,
                },
            )
            .await
            .map_err(|error| transactional_event_error("redirect reindex event", error))?;

        seo_index_delivery::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            seo_event_type: Set(seo_event_type.to_string()),
            idempotency_key: Set(idempotency_key.to_string()),
            target_type: Set(target_type.to_string()),
            target_id: Set(None),
            target_scope: Set(INDEX_TARGET_SCOPE_KIND.to_string()),
            target_scope_key: Set(INDEX_SCOPE_KEY_ALL.to_string()),
            status: Set(INDEX_DELIVERY_STATUS_SENT.to_string()),
            attempt_count: Set(1),
            outbox_event_id: Set(Some(outbox_event_id)),
            next_attempt_at: Set(None),
            last_error: Set(None),
            dead_lettered_at: Set(None),
            created_at: Set(observed_at),
            updated_at: Set(observed_at),
            dispatched_at: Set(Some(observed_at)),
        }
        .insert(txn)
        .await?;

        upsert_index_cursor_in_tx(txn, tenant_id, target_type, observed_at).await
    }

    pub(super) async fn match_redirect(
        &self,
        tenant_id: Uuid,
        route: &str,
    ) -> SeoResult<Option<seo_redirect::Model>> {
        let settings = self.load_settings(tenant_id).await?;
        if !settings.submodule_redirects_enabled {
            return Ok(None);
        }
        let ttl = Duration::from_secs(
            settings
                .redirect_cache_ttl_seconds
                .clamp(0, REDIRECT_CACHE_TTL_MAX_SECONDS) as u64,
        );
        let db = self.db.clone();
        let lookup = REDIRECT_CACHES
            .load_lookup(tenant_id, ttl, move || {
                let db = db.clone();
                async move {
                    let items = seo_redirect::Entity::find()
                        .filter(seo_redirect::Column::TenantId.eq(tenant_id))
                        .order_by_asc(seo_redirect::Column::MatchType)
                        .order_by_asc(seo_redirect::Column::SourcePattern)
                        .order_by_asc(seo_redirect::Column::Id)
                        .all(&db)
                        .await?;
                    Ok(Arc::new(items))
                }
            })
            .await?;
        Ok(lookup.matches(route, Utc::now().fixed_offset()))
    }
}

async fn upsert_index_cursor_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    target_type: &str,
    observed_at: chrono::DateTime<chrono::FixedOffset>,
) -> SeoResult<()> {
    let existing = seo_index_cursor::Entity::find()
        .filter(seo_index_cursor::Column::TenantId.eq(tenant_id))
        .filter(seo_index_cursor::Column::TargetType.eq(target_type))
        .one(txn)
        .await?;

    if let Some(existing) = existing {
        if existing.high_water_mark_at >= observed_at {
            return Ok(());
        }

        let mut active: seo_index_cursor::ActiveModel = existing.into();
        active.high_water_mark_at = Set(observed_at);
        active.updated_at = Set(observed_at);
        active.update(txn).await?;
        return Ok(());
    }

    seo_index_cursor::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        target_type: Set(target_type.to_string()),
        initial_cursor_at: Set(observed_at),
        high_water_mark_at: Set(observed_at),
        last_repair_cursor_at: Set(None),
        replay_mode: Set(INDEX_CURSOR_REPLAY_MODE_NOT_STARTED.to_string()),
        replay_requested_at: Set(None),
        replay_completed_at: Set(None),
        created_at: Set(observed_at),
        updated_at: Set(observed_at),
    }
    .insert(txn)
    .await?;

    Ok(())
}

fn redirect_domain_event(
    tenant_id: Uuid,
    transition_id: Uuid,
    record: &SeoRedirectRecord,
) -> (&'static str, String, DomainEvent) {
    if record.is_active {
        let event_type = "seo.redirect.upserted";
        let idempotency_key = build_seo_event_key(
            event_type,
            tenant_id,
            &[
                transition_id.to_string(),
                record.id.to_string(),
                record.source_pattern.clone(),
                record.target_url.clone(),
                record.status_code.to_string(),
                record.is_active.to_string(),
            ],
        );
        let event = DomainEvent::SeoRedirectUpserted {
            redirect_id: record.id,
            source_pattern: record.source_pattern.clone(),
            target_url: record.target_url.clone(),
            status_code: record.status_code,
            is_active: record.is_active,
            idempotency_key: idempotency_key.clone(),
        };
        (event_type, idempotency_key, event)
    } else {
        let event_type = "seo.redirect.disabled";
        let idempotency_key = build_seo_event_key(
            event_type,
            tenant_id,
            &[
                transition_id.to_string(),
                record.id.to_string(),
                record.source_pattern.clone(),
            ],
        );
        let event = DomainEvent::SeoRedirectDisabled {
            redirect_id: record.id,
            source_pattern: record.source_pattern.clone(),
            idempotency_key: idempotency_key.clone(),
        };
        (event_type, idempotency_key, event)
    }
}

/// The unique tenant/event key arbitrates concurrent deliveries in SQL.
async fn claim_canonical_redirect_receipt(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    source_event_id: Uuid,
) -> SeoResult<bool> {
    let backend = txn.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            "INSERT INTO seo_canonical_redirect_receipts (tenant_id, source_event_id) VALUES ($1, $2) ON CONFLICT (tenant_id, source_event_id) DO NOTHING"
        }
        DbBackend::Sqlite => {
            "INSERT INTO seo_canonical_redirect_receipts (tenant_id, source_event_id) VALUES (?1, ?2) ON CONFLICT (tenant_id, source_event_id) DO NOTHING"
        }
        _ => {
            return Err(SeoError::configuration(
                "unsupported canonical redirect receipt database",
            ));
        }
    };
    let result = txn
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![tenant_id.into(), source_event_id.into()],
        ))
        .await?;
    Ok(result.rows_affected() == 1)
}

fn build_seo_event_key(scope: &str, tenant_id: Uuid, parts: &[String]) -> String {
    let mut payload = format!("{scope}|{tenant_id}");
    for part in parts {
        payload.push('|');
        payload.push_str(part.as_str());
    }
    format!("{scope}:{:016x}", simple_hash(payload.as_str()))
}

fn transactional_event_error(context: &str, error: rustok_core::Error) -> SeoError {
    SeoError::Database(sea_orm::DbErr::Custom(format!(
        "failed to enqueue {context} transactionally: {error}"
    )))
}

pub(super) fn normalize_hosts(hosts: &[String]) -> Vec<String> {
    let mut normalized = Vec::new();
    for value in hosts {
        let host = value.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() || normalized.iter().any(|item| item == &host) {
            continue;
        }
        normalized.push(host);
    }
    normalized
}

pub(super) fn normalize_target_url(
    value: &str,
    allowed_hosts: &[String],
    field: &str,
) -> SeoResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(SeoError::validation(format!("{field} must not be empty")));
    }

    // `//host/path` is a network-path reference, not an application-relative route. If it is
    // emitted in a Location header, browsers resolve it against the current scheme and navigate
    // to an external origin. It must never be accepted by this relative URL branch.
    if trimmed.starts_with("//") {
        return Err(SeoError::validation(format!(
            "{field} must not be a protocol-relative URL"
        )));
    }
    if trimmed.starts_with('/') {
        return normalize_route(trimmed);
    }

    let parsed = Url::parse(trimmed)
        .map_err(|_| SeoError::validation(format!("{field} must be a valid URL")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(SeoError::validation(format!(
            "{field} scheme must be HTTP or HTTPS"
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(SeoError::validation(format!(
            "{field} URL credentials are not allowed"
        )));
    }
    let host = parsed
        .host_str()
        .map(|value| value.trim_end_matches('.').to_ascii_lowercase())
        .ok_or_else(|| SeoError::validation(format!("{field} must contain a host")))?;
    if allowed_hosts.iter().any(|item| item == &host) {
        Ok(trimmed.to_string())
    } else {
        Err(SeoError::validation(format!(
            "{field} host `{host}` is not allowed"
        )))
    }
}

pub(super) fn normalize_source_pattern(
    value: &str,
    match_type: SeoRedirectMatchType,
) -> SeoResult<String> {
    let trimmed = value.trim();
    if !trimmed.starts_with('/') || trimmed.starts_with("//") {
        return Err(SeoError::validation(
            "source_pattern must be an application-relative route",
        ));
    }
    if matches!(match_type, SeoRedirectMatchType::Wildcard) {
        if trimmed.matches('*').count() > 1 {
            return Err(SeoError::validation(
                "wildcard redirects support only one `*` token",
            ));
        }
        if trimmed.chars().any(char::is_whitespace) {
            return Err(SeoError::validation(
                "source_pattern must not contain whitespace",
            ));
        }
        return Ok(trimmed.to_string());
    }
    normalize_route(trimmed)
}

pub(super) fn normalize_redirect_status(status_code: i32) -> SeoResult<i32> {
    match status_code {
        301 | 302 | 307 | 308 => Ok(status_code),
        _ => Err(SeoError::validation(
            "status_code must be one of 301, 302, 307, 308",
        )),
    }
}

pub(super) fn map_redirect_record(model: seo_redirect::Model) -> SeoRedirectRecord {
    SeoRedirectRecord {
        id: model.id,
        match_type: SeoRedirectMatchType::parse(model.match_type.as_str())
            .unwrap_or(SeoRedirectMatchType::Exact),
        source_pattern: model.source_pattern,
        target_url: model.target_url,
        status_code: model.status_code,
        expires_at: model.expires_at.map(Into::into),
        is_active: model.is_active,
        created_at: model.created_at.into(),
        updated_at: model.updated_at.into(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::{Duration as ChronoDuration, Utc};
    use uuid::Uuid;

    use super::{
        RedirectCaches, RedirectLookup, build_seo_event_key, normalize_hosts,
        normalize_source_pattern, normalize_target_url, redirect_lookup_cache_entry_weight,
    };
    use crate::dto::SeoRedirectMatchType;
    use crate::entities::seo_redirect;

    #[tokio::test]
    async fn committed_canonical_rename_replay_does_not_undo_later_rename() {
        use rustok_outbox::{
            OutboxTransport, SysEvents, SysEventsMigration, TransactionalEventBus,
        };
        use sea_orm::{
            ConnectOptions, ConnectionTrait, Database, DbBackend, EntityTrait, PaginatorTrait,
            Statement,
        };
        use sea_orm_migration::{MigrationTrait, SchemaManager};

        let mut options = ConnectOptions::new("sqlite::memory:");
        options.max_connections(1).min_connections(1);
        let db = Database::connect(options).await.unwrap();
        let manager = SchemaManager::new(&db);
        SysEventsMigration.up(&manager).await.unwrap();
        for migration in crate::migrations::migrations() {
            if matches!(
                migration.name(),
                "m20260419_000003_create_seo_tables"
                    | "m20260421_000005_create_seo_event_deliveries"
                    | "m20260602_000006_create_seo_index_tracking"
                    | "m20261201_000014_add_canonical_redirect_receipts"
            ) {
                migration.up(&manager).await.unwrap();
            }
        }
        db.execute_unprepared("CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT NOT NULL, module_slug TEXT NOT NULL, enabled INTEGER, settings TEXT NOT NULL)")
            .await.unwrap();
        let tenant_id = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO tenant_modules (tenant_id, module_slug, enabled, settings) VALUES (?1, 'seo', 1, ?2)",
            vec![tenant_id.into(), serde_json::json!({
                "submodule_redirects_enabled": true,
                "auto_redirect_on_slug_change": true
            }).to_string().into()],
        )).await.unwrap();
        let new_service = || {
            super::SeoService::with_builtin_registry(
                db.clone(),
                TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
            )
        };
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();

        // Fail after the redirect and its outgoing outbox row have been
        // written. The receipt must roll back with both of them.
        db.execute_unprepared("CREATE TRIGGER reject_redirect_delivery BEFORE INSERT ON seo_event_deliveries BEGIN SELECT RAISE(ABORT, 'forced delivery failure'); END")
            .await.unwrap();
        assert!(
            new_service()
                .auto_redirect_on_canonical_url_changed(tenant_id, first, "/b", &["/a".to_owned()],)
                .await
                .is_err()
        );
        assert_eq!(seo_redirect::Entity::find().count(&db).await.unwrap(), 0);
        assert_eq!(SysEvents::find().count(&db).await.unwrap(), 0);
        db.execute_unprepared("DROP TRIGGER reject_redirect_delivery")
            .await
            .unwrap();

        new_service()
            .auto_redirect_on_canonical_url_changed(tenant_id, first, "/b", &["/a".to_owned()])
            .await
            .unwrap();
        assert!(SysEvents::find().count(&db).await.unwrap() > 0);
        new_service()
            .auto_redirect_on_canonical_url_changed(tenant_id, second, "/c", &["/b".to_owned()])
            .await
            .unwrap();
        let before = seo_redirect::Entity::find().all(&db).await.unwrap();
        assert_eq!(before.len(), 2);
        assert!(
            before
                .iter()
                .all(|row| row.target_url == "/c" && row.is_active)
        );
        let outgoing = SysEvents::find().count(&db).await.unwrap();

        // A new service models a restarted handler, not process-local dedupe.
        new_service()
            .auto_redirect_on_canonical_url_changed(tenant_id, first, "/b", &["/a".to_owned()])
            .await
            .unwrap();
        let mut after = seo_redirect::Entity::find().all(&db).await.unwrap();
        let mut before = before;
        before.sort_by_key(|row| row.id);
        after.sort_by_key(|row| row.id);
        assert_eq!(after, before);
        assert_eq!(SysEvents::find().count(&db).await.unwrap(), outgoing);
    }

    #[tokio::test]
    async fn canonical_redirect_receipt_is_transactional_and_tenant_scoped() {
        use sea_orm::{Database, TransactionTrait};
        use sea_orm_migration::SchemaManager;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let manager = SchemaManager::new(&db);
        let migration = crate::migrations::migrations()
            .into_iter()
            .find(|migration| {
                migration.name() == "m20261201_000014_add_canonical_redirect_receipts"
            })
            .expect("receipt migration registered");
        migration.up(&manager).await.unwrap();
        let tenant = Uuid::new_v4();
        let source = Uuid::new_v4();

        let txn = db.begin().await.unwrap();
        assert!(
            super::claim_canonical_redirect_receipt(&txn, tenant, source)
                .await
                .unwrap()
        );
        txn.rollback().await.unwrap();

        let txn = db.begin().await.unwrap();
        assert!(
            super::claim_canonical_redirect_receipt(&txn, tenant, source)
                .await
                .unwrap()
        );
        txn.commit().await.unwrap();

        let txn = db.begin().await.unwrap();
        assert!(
            !super::claim_canonical_redirect_receipt(&txn, tenant, source)
                .await
                .unwrap()
        );
        assert!(
            super::claim_canonical_redirect_receipt(&txn, Uuid::new_v4(), source)
                .await
                .unwrap()
        );
        assert!(
            super::claim_canonical_redirect_receipt(&txn, tenant, Uuid::new_v4())
                .await
                .unwrap()
        );
        txn.commit().await.unwrap();
    }

    fn redirect(
        match_type: &str,
        source_pattern: &str,
        target_url: &str,
        is_active: bool,
        expires_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    ) -> seo_redirect::Model {
        let now = Utc::now().fixed_offset();
        seo_redirect::Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            match_type: match_type.to_string(),
            source_pattern: source_pattern.to_string(),
            target_url: target_url.to_string(),
            status_code: 301,
            expires_at,
            is_active,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn redirect_event_keys_are_transition_sensitive() {
        let tenant_id = Uuid::new_v4();
        let redirect_id = Uuid::new_v4();
        let first_transition = Uuid::new_v4();
        let second_transition = Uuid::new_v4();
        let first = build_seo_event_key(
            "seo.redirect.upserted",
            tenant_id,
            &[
                first_transition.to_string(),
                redirect_id.to_string(),
                "/old".to_string(),
                "/new".to_string(),
                "301".to_string(),
                "true".to_string(),
            ],
        );
        let repeated_state = build_seo_event_key(
            "seo.redirect.upserted",
            tenant_id,
            &[
                second_transition.to_string(),
                redirect_id.to_string(),
                "/old".to_string(),
                "/new".to_string(),
                "301".to_string(),
                "true".to_string(),
            ],
        );

        assert_ne!(first, repeated_state);
        assert!(first.starts_with("seo.redirect.upserted:"));
    }

    #[test]
    fn redirect_pattern_captures_mirrors_runtime_matching() {
        use super::redirect_pattern_captures;

        assert!(redirect_pattern_captures("exact", "/new", "/new"));
        assert!(!redirect_pattern_captures("exact", "/new", "/new/deep"));
        assert!(redirect_pattern_captures("wildcard", "/old/*", "/old/page"));
        assert!(!redirect_pattern_captures(
            "wildcard",
            "/old/*",
            "/other/page"
        ));
        assert!(!redirect_pattern_captures("wildcard", "/old/*", "/old"));
        assert!(redirect_pattern_captures("wildcard", "/a*b", "/axxb"));
        assert!(redirect_pattern_captures("wildcard", "literal", "literal"));
        assert!(!redirect_pattern_captures("unknown", "/x", "/x"));
    }

    #[test]
    fn redirect_target_urls_require_http_and_no_credentials() {
        let allowed_hosts = normalize_hosts(&["Allowed.Example.".to_string()]);

        assert!(
            normalize_target_url("https://allowed.example/path", &allowed_hosts, "target_url")
                .is_ok()
        );
        assert!(
            normalize_target_url(
                "javascript://allowed.example/path",
                &allowed_hosts,
                "target_url"
            )
            .is_err()
        );
        assert!(
            normalize_target_url(
                "https://user:secret@allowed.example/path",
                &allowed_hosts,
                "target_url"
            )
            .is_err()
        );
        assert!(
            normalize_target_url("//attacker.example/path", &allowed_hosts, "target_url").is_err()
        );
        assert_eq!(
            normalize_target_url("  /target  ", &allowed_hosts, "target_url")
                .expect("relative route should normalize"),
            "/target"
        );
        assert!(normalize_source_pattern("/docs/* bad", SeoRedirectMatchType::Wildcard).is_err());
        assert!(
            normalize_source_pattern("//attacker.example/*", SeoRedirectMatchType::Wildcard)
                .is_err()
        );
    }

    #[test]
    fn redirect_lookup_prefers_exact_over_wildcard() {
        let lookup = RedirectLookup::from_source(Arc::new(vec![
            redirect("wildcard", "/docs/*", "/wildcard", true, None),
            redirect("exact", "/docs/start", "/exact", true, None),
        ]));

        let matched = lookup
            .matches("/docs/start", Utc::now().fixed_offset())
            .expect("exact redirect should match");

        assert_eq!(matched.target_url, "/exact");
    }

    #[test]
    fn redirect_lookup_prefers_more_specific_wildcard() {
        let lookup = RedirectLookup::from_source(Arc::new(vec![
            redirect("wildcard", "/docs/*", "/broad", true, None),
            redirect("wildcard", "/docs/guides/*", "/specific", true, None),
        ]));

        let matched = lookup
            .matches("/docs/guides/start", Utc::now().fixed_offset())
            .expect("wildcard redirect should match");

        assert_eq!(matched.target_url, "/specific");
    }

    #[test]
    fn redirect_lookup_skips_inactive_and_expired_candidates() {
        let now = Utc::now().fixed_offset();
        let lookup = RedirectLookup::from_source(Arc::new(vec![
            redirect("wildcard", "/docs/*", "/inactive", false, None),
            redirect(
                "wildcard",
                "/docs/guides/*",
                "/expired",
                true,
                Some(now - ChronoDuration::seconds(1)),
            ),
            redirect("wildcard", "/docs/guides/*/start", "/active", true, None),
        ]));

        let matched = lookup
            .matches("/docs/guides/current/start", now)
            .expect("live wildcard redirect should match");

        assert_eq!(matched.target_url, "/active");
    }

    #[test]
    fn wildcard_without_token_remains_literal() {
        let lookup = RedirectLookup::from_source(Arc::new(vec![redirect(
            "wildcard", "/literal", "/target", true, None,
        )]));
        let now = Utc::now().fixed_offset();

        assert!(lookup.matches("/literal", now).is_some());
        assert!(lookup.matches("/literal/child", now).is_none());
    }

    #[test]
    fn redirect_lookup_handles_unicode_prefix_and_suffix_boundaries() {
        let lookup = RedirectLookup::from_source(Arc::new(vec![redirect(
            "wildcard",
            "/каталог/*/обзор",
            "/target",
            true,
            None,
        )]));

        let matched = lookup
            .matches("/каталог/товар/обзор", Utc::now().fixed_offset())
            .expect("unicode wildcard redirect should match");

        assert_eq!(matched.target_url, "/target");
    }

    #[test]
    fn redirect_cache_lookup_weight_accounts_for_underlying_models() {
        let tenant_id = Uuid::new_v4();
        let short_lookup = Arc::new(RedirectLookup::from_source(Arc::new(vec![redirect(
            "exact", "/short", "/t", true, None,
        )])));
        let long_lookup = Arc::new(RedirectLookup::from_source(Arc::new(vec![redirect(
            "exact",
            &format!("/{}", "a".repeat(2_048)),
            &format!("/{}", "b".repeat(2_048)),
            true,
            None,
        )])));

        let short_weight = redirect_lookup_cache_entry_weight(&tenant_id, &short_lookup);
        let long_weight = redirect_lookup_cache_entry_weight(&tenant_id, &long_lookup);
        assert!(long_weight > short_weight);
    }

    #[tokio::test]
    async fn redirect_cache_generation_bump_isolates_tenants_and_clears_at_capacity() {
        let caches = RedirectCaches::new(1);
        let tenant_a = Uuid::new_v4();
        let tenant_b = Uuid::new_v4();
        let initial_a = caches.versions.token(tenant_a);
        let initial_b = caches.versions.token(tenant_b);
        caches.invalidate(tenant_a).await;
        let bumped_a = caches.versions.token(tenant_a);
        assert_ne!(bumped_a, initial_a);
        assert_eq!(caches.versions.token(tenant_b), initial_b);
        // The bounded token registry rotates its default before forgetting A.
        caches.invalidate(tenant_b).await;
        assert_ne!(caches.versions.token(tenant_a), bumped_a);
        assert_ne!(caches.versions.token(tenant_b), initial_b);
        let before = caches.versions.token(tenant_b);
        caches.invalidate_all().await;
        assert_ne!(caches.versions.token(tenant_b), before);
    }

    #[tokio::test]
    async fn redirect_cache_stale_coalesced_fill_cannot_survive_invalidation() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let caches = Arc::new(RedirectCaches::new(8));
        let tenant = Uuid::new_v4();
        let ttl = Duration::from_secs(60);
        let attempts = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let old_read = {
            let caches = Arc::clone(&caches);
            let attempts = Arc::clone(&attempts);
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            tokio::spawn(async move {
                caches
                    .load_lookup(tenant, ttl, move || {
                        let attempts = Arc::clone(&attempts);
                        let started = Arc::clone(&started);
                        let release = Arc::clone(&release);
                        async move {
                            let target = if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                                started.notify_one();
                                release.notified().await;
                                "/old"
                            } else {
                                "/new"
                            };
                            Ok(Arc::new(vec![redirect(
                                "exact", "/route", target, true, None,
                            )]))
                        }
                    })
                    .await
                    .unwrap()
            })
        };

        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .unwrap();
        let old_version = caches.versions.token(tenant);
        let invalidation = {
            let caches = Arc::clone(&caches);
            tokio::spawn(async move { caches.invalidate(tenant).await })
        };
        tokio::time::timeout(Duration::from_secs(1), async {
            while caches.versions.token(tenant) == old_version {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // A caller after the fence must not join the paused old-generation load,
        // even if physical eviction is still waiting for the previous key.
        let fresh = tokio::time::timeout(
            Duration::from_secs(1),
            caches.load_lookup(tenant, ttl, || async {
                Ok(Arc::new(vec![redirect(
                    "exact", "/route", "/new", true, None,
                )]))
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            fresh
                .matches("/route", Utc::now().fixed_offset())
                .unwrap()
                .target_url,
            "/new"
        );
        release.notify_one();
        tokio::time::timeout(Duration::from_secs(1), invalidation)
            .await
            .unwrap()
            .unwrap();
        let recovered = tokio::time::timeout(Duration::from_secs(1), old_read)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            recovered
                .matches("/route", Utc::now().fixed_offset())
                .unwrap()
                .target_url,
            "/new"
        );
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "old caller must reuse the fresh generation"
        );
    }

    #[tokio::test]
    async fn redirect_cache_disabled_and_tenant_ttl_override_physical_capacity_ttl() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;
        let caches = RedirectCaches::new(8);
        let tenant = Uuid::new_v4();
        let calls = AtomicUsize::new(0);
        let load = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(Arc::new(vec![redirect(
                "exact", "/route", "/target", true, None,
            )]))
        };
        caches
            .load_lookup(tenant, Duration::ZERO, load)
            .await
            .unwrap();
        caches
            .load_lookup(tenant, Duration::ZERO, load)
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let key = (tenant, caches.versions.token(tenant).unwrap());
        assert!(caches.models.get(&key).await.is_none());
        assert!(caches.lookups.get(&key).await.is_none());

        caches
            .load_lookup(tenant, Duration::from_secs(60), load)
            .await
            .unwrap();
        caches
            .load_lookup(tenant, Duration::from_secs(60), load)
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        // Set an already-expired owner timestamp rather than relying on a real sleep.
        caches
            .models
            .insert(
                key,
                Arc::new(super::RedirectCacheEntry {
                    redirects: Arc::new(vec![redirect("exact", "/route", "/stale", true, None)]),
                    loaded_at: std::time::Instant::now() - Duration::from_secs(2),
                }),
            )
            .await;
        let fresh = caches
            .load_lookup(tenant, Duration::from_secs(1), load)
            .await
            .unwrap();
        assert_eq!(
            fresh
                .matches("/route", Utc::now().fixed_offset())
                .unwrap()
                .target_url,
            "/target"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn redirect_cache_continuous_invalidation_falls_back_to_fresh_uncached_read() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let caches = RedirectCaches::new(2);
        let tenant = Uuid::new_v4();
        let calls = AtomicUsize::new(0);
        let lookup = caches
            .load_lookup(tenant, Duration::from_secs(60), || async {
                let attempt = calls.fetch_add(1, Ordering::SeqCst);
                if attempt < super::MAX_REDIRECT_CACHE_READ_ATTEMPTS {
                    // Rotate the admission fence while each SQL result is in flight.
                    // Physical eviction is intentionally not needed to prove safety.
                    assert!(caches.versions.invalidate(tenant).old_version.is_some());
                    Ok(Arc::new(vec![redirect(
                        "exact", "/route", "/retired", true, None,
                    )]))
                } else {
                    Ok(Arc::new(vec![redirect(
                        "exact",
                        "/route",
                        "/authoritative",
                        true,
                        None,
                    )]))
                }
            })
            .await
            .unwrap();
        assert_eq!(
            lookup
                .matches("/route", Utc::now().fixed_offset())
                .unwrap()
                .target_url,
            "/authoritative"
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            super::MAX_REDIRECT_CACHE_READ_ATTEMPTS + 1
        );
        let current = (tenant, caches.versions.token(tenant).unwrap());
        assert!(caches.models.get(&current).await.is_none());
        assert!(caches.lookups.get(&current).await.is_none());
    }
}
