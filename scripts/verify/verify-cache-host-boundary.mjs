// Production host may supply cache policy and fixture data, not backend SDK
// clients/commands. Raw Redis is reserved for explicit test fault injection.
import { readFileSync, readdirSync } from "node:fs";
import assert from "node:assert/strict";
import path from "node:path";

const root = "apps/server/src";
const read = (file) => readFileSync(file, "utf8");
function* files(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) yield* files(file);
    else if (entry.name.endsWith(".rs")) yield file;
  }
}
const fixture = "apps/server/src/services/tenant_locale_generation_tests.rs";
for (const file of files(root)) {
  if (file === fixture) continue;
  const source = read(file);
  assert(!/\b(redis|moka|deadpool_redis|fred)\s*::/.test(source), file + ": raw cache SDK reference");
  assert(!/\.redis_client\s*\(/.test(source), file + ": raw Redis client");
}
const locale = read("apps/server/src/services/tenant_locale_generation.rs");
assert(/#\[cfg\(test\)\][\s\S]*?#\[path = "tenant_locale_generation_tests.rs"\]/.test(locale),
  "raw Redis fixture must be test-gated");
const cargo = read("apps/server/Cargo.toml");
const production = cargo.split("[dependencies]")[1].split("[dev-dependencies]")[0];
const dev = cargo.split("[dev-dependencies]")[1].split("[build-dependencies]")[0];
assert(!/^\s*(redis|moka)\s*=/m.test(production), "no production Redis or Moka dependency");
assert(/^\s*redis\s*=/m.test(dev), "raw Redis explicitly dev-only");
const rate = read(root + "/middleware/rate_limit_base.rs");
assert(rate.includes("FixedWindowCounter::memory("));
assert(rate.includes(".fixed_window_counter("));
assert(rate.includes("self.counter"));
assert(!rate.includes("RedisFixedWindowCounter"));
assert(!rate.includes("MemoryRateLimitState"));
const counter = read("crates/modules/rustok-cache/src/admission_counter.rs");
assert(counter.includes("self.requests.len() >= self.max_entries"));
assert(counter.includes("self.deadlines.push_back((now + window, key))"));
assert(counter.includes("state.charge(digest, now, self.window)"));
assert(counter.includes("self.redis_fixed_window_counter(key_prefix)?"));
assert(!counter.includes("fallback_backend("));
assert(read("crates/modules/rustok-cache/src/service.rs").includes("pub(crate) fn redis_client("));
assert(read("crates/modules/rustok-cache/src/fixed_window_counter.rs").includes("pub(crate) fn from_client("));
console.log("Cache exclusively owns production clients, local and distributed counters");

const versions = read("crates/modules/rustok-cache/embedded/src/tenant_local_versions.rs");
const hostRuntime = read(root + "/services/cache_runtime.rs");
assert(!hostRuntime.includes("struct TenantCacheVersionState"));
assert(versions.includes("self.next.checked_add(1)"));
assert(versions.includes("self.exhausted = true"));
assert(versions.includes("state.default = next;"));
for (const worker of ["channel.rs", "locale.rs"]) {
  assert(read(root + "/middleware/" + worker).includes("rustok_cache::TenantCacheVersions"));
}
const serverSettings = read(root + "/common/settings.rs");
const admin = read(root + "/services/settings_service.rs");
assert(serverSettings.includes("rustok_cache::CacheDeploymentSettings as CacheSettings"));
assert(serverSettings.includes(".validate_with_rate_limit("));
assert(admin.includes("rustok_cache::validate_cache_settings_document(settings)"));
assert(admin.includes(".prepare_settings_audit_mirror(incoming)"));
assert(!admin.includes("fn cache_target_signature("));
assert(admin.includes("rustok_cache::redact_cache_document(settings)"));
console.log("Cache owns local version fencing, deployment validation and credential-free settings mirror");

const monitorHost = read(root + "/services/cache_redis_status_monitor.rs");
const monitorOwner = read("crates/modules/rustok-cache/src/backend_status_monitor.rs");
assert(monitorHost.includes("cache.prepare_backend_status_monitor()"));
assert(monitorHost.includes("prepared.start(stop.subscribe())"));
assert(!monitorHost.includes(".redis_status()"));
assert(!monitorHost.includes(".redis_configuration_present()"));
assert(monitorOwner.includes("supervise_cache_redis_status_worker"));
assert(monitorOwner.includes("stop_rx.changed()"));
const invalidations = read("crates/modules/rustok-cache/src/service.rs");
assert(invalidations.includes("local_channels: Arc<LocalInvalidationChannels>"));
assert(invalidations.includes("channels.remove(&self.channel)"));
assert(invalidations.includes("sender.send(message.clone())"));
for (const file of [
  "/middleware/mod.rs",
  "/services/channel_cache_invalidation.rs",
  "/services/rbac_cache_invalidation.rs",
  "/services/tenant_cache_generation.rs",
]) {
  const host = read(root + file);
  assert(!host.includes("outcome.redis_published"), file + ": host interprets transport-specific receipt");
  assert(!host.includes("outcome.local_subscribers"), file + ": host interprets transport receiver count");
}
console.log("Cache owns backend monitoring and channel-scoped invalidation receipts");

for (const name of [
  "tenant_cache_generation", "tenant_locale_generation", "tenant_generation_delivery_gate",
  "channel_cache_invalidation", "rbac_cache_invalidation",
]) {
  const host = read(root + "/services/" + name + ".rs");
  assert(!host.includes(".redis_configuration_present()"), name + ": host selects backend mode");
  assert(!host.includes(".redis_client_initialized()"), name + ": host selects backend client");
  assert(host.includes(".subscription_plan()"), name + ": must use Cache subscription contract");
  if (name === "tenant_cache_generation" || name === "tenant_locale_generation") {
    assert(host.includes(".read_authoritative_backend_generation(TENANT_CACHE_BACKEND_PREFIX)"));
  }
}
assert(read(root + "/graphql/system.rs").includes("report.backend_name()"));
assert(read(root + "/controllers/metrics.rs").includes("format_unavailable_cache_service_prometheus_metrics()"));
console.log("Cache owns authority reads, subscription planning and backend diagnostics");

const seoRoot = "crates/modules/rustok-seo";
const seoManifest = read(seoRoot + "/Cargo.toml");
assert(!/^moka\s*=/m.test(seoManifest), "SEO must not depend directly on the cache SDK");
assert(seoManifest.includes('"dep:rustok-cache-embedded"'), "SEO server must use the Cache-owned native value capability");
assert(seoManifest.includes('features = ["value-cache"]'), "SEO selects only native value storage");
assert(!/^rustok-cache\s*=/m.test(seoManifest), "SEO must not link Cache runtime");
for (const file of files(seoRoot + "/src")) {
  assert(!/\b(redis|moka)\s*::/.test(read(file)), file + ": raw cache SDK");
}
const seoRedirects = read(seoRoot + "/src/services/redirects.rs");
assert(seoRedirects.includes("versions: TenantCacheVersions"));
assert(seoRedirects.includes("models: LocalCache<RedirectCacheKey"));
assert(seoRedirects.includes("lookups: LocalCache<RedirectCacheKey"));
assert(seoRedirects.includes("self.versions.invalidate(tenant_id)"));
assert(seoRedirects.includes("self.versions.token(key.0) == Some(key.1)"));
assert(seoRedirects.includes("entry.loaded_at.elapsed() < ttl"));
assert(seoRedirects.includes("self.is_current(key, &entry, ttl)"));
assert(seoRedirects.includes("redirect_cache_stale_coalesced_fill_cannot_survive_invalidation"));
assert(seoRedirects.includes("redirect_cache_continuous_invalidation_falls_back_to_fresh_uncached_read"));
console.log("SEO uses Cache storage and bounded version admission instead of direct Moka");

const securityRoot = "crates/modules/rustok-security";
const securityManifest = read(securityRoot + "/Cargo.toml");
assert(!/^moka\s*=/m.test(securityManifest), "Security must not use evictable Moka admission");
assert(securityManifest.includes('rustok-cache-embedded = { workspace = true, features = ["admission"] }'), "Security selects only native non-evictable admission");
assert(!/^rustok-cache\s*=/m.test(securityManifest), "Security must not link Cache runtime");
const cacheEmbedded = read("crates/modules/rustok-cache/embedded/Cargo.toml");
assert(cacheEmbedded.includes('admission = ["dep:sha2", "dep:tokio", "dep:thiserror"]'), "admission must not select Moka");
assert(cacheEmbedded.includes('value-cache = ["dep:moka", "dep:tracing", "dep:uuid"]'), "value-cache retains owner SDK selection");
const securityRuntime = read(securityRoot + "/src/services/mod.rs");
assert(securityRuntime.includes("CacheRateLimiter::default()"));
assert(securityRuntime.includes("CacheBruteForceTracker::default()"));
const rateAdapter = read(securityRoot + "/src/adapters/rate_limiter.rs");
const lockoutAdapter = read(securityRoot + "/src/adapters/brute_force.rs");
assert(rateAdapter.includes("BoundedLocalAdmissionState<RateLimitEntry>"));
assert(rateAdapter.includes("Ok(denied(limit, 0, retry_after_secs))"));
assert(lockoutAdapter.includes("BoundedLocalAdmissionState<AttemptRecord>"));
assert(lockoutAdapter.includes("Duration::from_secs(lockout_duration_secs)"));
assert(lockoutAdapter.includes("CacheBruteForceTracker::key"));
const localAdmission = read("crates/modules/rustok-cache/embedded/src/local_admission_state.rs");
assert(localAdmission.includes("self.entries.len() >= self.max_entries"));
assert(localAdmission.includes("self.deadlines.remove(&(entry.expires_at, key))"));
assert(localAdmission.includes("state.operate(key, Instant::now(), operation)"));
assert(localAdmission.includes("saturation_never_evicts_live_state_and_only_expiry_reclaims_capacity"));
for (const entry of readdirSync("crates/modules", { withFileTypes: true })) {
  if (!entry.isDirectory() || entry.name === "rustok-cache") continue;
  const moduleSrc = path.join("crates/modules", entry.name, "src");
  try {
    for (const file of files(moduleSrc)) {
      assert(!/\b(redis|moka|deadpool_redis|fred)\s*::/.test(read(file)), file + ": raw cache SDK outside Cache owner");
    }
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
}
console.log("Security quotas and locks use bounded Cache admission storage, no raw module cache SDK");


const cacheFactory = read(root + "/services/cache_runtime.rs");
assert(cacheFactory.includes("CacheService::from_mode("));
assert(!cacheFactory.includes("CACHE_CANDIDATE_INVALIDATION_CHANNELS"));
for (const [owner, channel] of [
  ["channel_cache_invalidation", "CHANNEL_RESOLUTION_INVALIDATION_CHANNEL"],
  ["rbac_cache_invalidation", "RBAC_PERMISSION_INVALIDATION_CHANNEL"],
  ["tenant_cache_generation", "TENANT_CACHE_GENERATION_CHANNEL"],
  ["tenant_locale_generation", "TENANT_CACHE_GENERATION_CHANNEL"],
]) {
  assert(!cacheFactory.includes(channel), owner + ": cache factory must be module-agnostic");
  const ownerSource = read(root + "/services/" + owner + ".rs");
  const declaration = ownerSource.indexOf(".declare_candidate_channel(" + channel + ")?");
  const localSubscription = ownerSource.indexOf(".subscribe_local_channel(" + channel + ")", declaration);
  assert(declaration >= 0 && localSubscription > declaration, owner + ": declare channel before listener admission");
}
const candidatePreparation = invalidations.split("pub async fn prepare_value_backend_target(")[1].split("pub async fn activate_memory_value_backend_target(")[0];
const candidateSnapshot = candidatePreparation.indexOf("candidate_channel_snapshot()?");
const candidateProbe = candidatePreparation.indexOf("PreparedCacheTarget::prepare(");
const candidateFence = candidatePreparation.indexOf("ensure_candidate_channel_snapshot(&channels)?");
assert(candidateSnapshot >= 0 && candidateSnapshot < candidateProbe && candidateProbe < candidateFence, "candidate probe must reject a changed owner inventory");
assert(invalidations.includes("self.channels.len() >= crate::DEFAULT_MAX_TRACKED_INVALIDATION_CHANNELS"));
assert(invalidations.includes("owner_candidate_declarations_are_shared_bounded_and_non_evictable"));
console.log("Cache owns the bounded candidate subscription inventory; owner listeners declare their channels");
