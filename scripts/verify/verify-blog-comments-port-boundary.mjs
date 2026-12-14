#!/usr/bin/env node

import './verify-blog-comments-http-port-injection.mjs';
import './verify-blog-comments-graphql-port-injection.mjs';
import './verify-blog-comments-storefront-native-port-injection.mjs';
import './verify-blog-comments-admin-native-port-injection.mjs';
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { isCurrentCommentsThreadContract } from './lib/comments-fba-contract.mjs';

const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve('.');
const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function read(relativePath) {
  const target = repoPath(relativePath);
  if (!existsSync(target)) {
    failures.push(`${relativePath}: expected file is missing`);
    return '';
  }
  return readFileSync(target, 'utf8');
}

function json(relativePath) {
  try {
    return JSON.parse(read(relativePath));
  } catch (error) {
    failures.push(`${relativePath}: invalid JSON: ${error.message}`);
    return null;
  }
}

function requireMarker(source, marker, label) {
  if (!source.includes(marker)) failures.push(`${label}: missing ${marker}`);
}

function requireNoMarker(source, marker, label) {
  if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
}

function sameSet(actual, expected) {
  return [...actual].sort().join('|') === [...expected].sort().join('|');
}

const evidencePath = 'crates/modules/rustok-blog/contracts/evidence/blog-comments-consumer-static-matrix.json';
const fallbackEvidencePath = 'crates/modules/rustok-blog/contracts/evidence/blog-comments-runtime-fallback-smoke.json';
const servicePath = 'crates/modules/rustok-blog/src/services/comment.rs';
const snapshotPolicyPath = 'crates/modules/rustok-blog/src/integrations/public_comments_snapshot.rs';
const graphqlRuntimePath = 'crates/modules/rustok-blog/src/graphql/runtime_data.rs';
const graphqlOwnerPath = 'crates/modules/rustok-blog/src/graphql/types.rs';
const storefrontModelPath = 'crates/modules/rustok-blog/storefront/src/model.rs';
const storefrontGraphqlPath = 'crates/modules/rustok-blog/storefront/src/transport/graphql_adapter.rs';
const storefrontNativePath = 'crates/modules/rustok-blog/storefront/src/transport/native_server_adapter.rs';
const storefrontUiPath = 'crates/modules/rustok-blog/storefront/src/ui/leptos/mod.rs';
const storefrontPolicyPath = 'crates/modules/rustok-blog/storefront/src/core/discussion.rs';
const storefrontCorePath = 'crates/modules/rustok-blog/storefront/src/core/mod.rs';
const storefrontCommentsListPath = 'crates/modules/rustok-blog/storefront/src/ui/comments_list.rs';
const storefrontDiscussionPath = 'crates/modules/rustok-blog/storefront/src/ui/comment.rs';
const storefrontCatalogPaths = ['en', 'ru'].map((locale) =>
  `crates/modules/rustok-blog/storefront/locales/${locale}.ftl`);
const hostSnapshotAdapterPath = 'apps/server/src/services/blog_public_comments_snapshot.rs';
const hostRuntimeCompositionPath = 'apps/server/src/services/module_event_dispatcher.rs';
const providerRegistryPath = 'crates/modules/rustok-comments/contracts/comments-fba-registry.json';
const consumerRegistryPath = 'crates/modules/rustok-blog/contracts/blog-fba-registry.json';
const planPath = 'crates/modules/rustok-blog/docs/implementation-plan.md';
const injectionConstructor = 'CommentService::from_runtime_capabilities';
const injectionSignature = 'fn(DatabaseConnection, Option<Arc<dyn CommentsThreadPort>>, Option<SharedStaticModuleSettingsReader>) -> CommentService';
const injectionTest = 'comments::test_blog_comment_surface_policy_preserves_comment_data';
const injectionCommand =
  `cargo test -p rustok-blog --test integration ${injectionTest} -- --exact`;
const expectedOperations = [
  'create_comment',
  'get_comment',
  'list_comments_for_target',
  'list_public_comments_for_target',
  'update_comment',
  'set_comment_status',
  'delete_comment',
];

const evidence = json(evidencePath);
const fallbackEvidence = json(fallbackEvidencePath);
const providerRegistry = json(providerRegistryPath);
const consumerRegistry = json(consumerRegistryPath);
const service = read(servicePath) + '\n' + read('crates/modules/rustok-blog/src/services/comment/commands.rs');
const snapshotPolicy = read(snapshotPolicyPath);
const graphqlRuntime = read(graphqlRuntimePath);
const graphqlOwner = read(graphqlOwnerPath);
const storefrontModel = read(storefrontModelPath);
const storefrontGraphql = read(storefrontGraphqlPath);
const storefrontNative = read(storefrontNativePath);
const storefrontPolicy = read(storefrontPolicyPath);
const storefrontCore = read(storefrontCorePath);
const storefrontCommentsList = read(storefrontCommentsListPath);
const storefrontDiscussion = read(storefrontDiscussionPath);
const storefrontCatalogs = storefrontCatalogPaths.map((catalogPath) => [catalogPath, read(catalogPath)]);
const hostSnapshotAdapter = read(hostSnapshotAdapterPath);
const hostRuntimeComposition = read(hostRuntimeCompositionPath);
const plan = read(planPath);

if (evidence) {
  if (evidence.schema_version !== 3) failures.push(`${evidencePath}: schema_version drift`);
  if (
    evidence.module !== 'blog' ||
    evidence.surface !== 'comments_port_boundary' ||
    evidence.role !== 'consumer' ||
    evidence.provider !== 'comments'
  ) failures.push(`${evidencePath}: identity drift`);
  if (evidence.status !== 'source_verified_no_compile') failures.push(`${evidencePath}: status drift`);
  if (evidence.compile_policy !== 'not_run_by_request') failures.push(`${evidencePath}: compile policy drift`);
  if (
    evidence.source_contract?.consumer_service !== servicePath ||
    evidence.source_contract?.provider_registry !== providerRegistryPath ||
    evidence.source_contract?.consumer_registry !== consumerRegistryPath ||
    evidence.source_contract?.injection_constructor !== injectionConstructor
  ) failures.push(`${evidencePath}: source contract path drift`);
  if (!sameSet(evidence.profiles?.source_verified ?? [], ['in_process'])) {
    failures.push(`${evidencePath}: source-verified profile drift`);
  }
  if (!sameSet(evidence.profiles?.pending ?? [], ['remote_adapter_placeholder'])) {
    failures.push(`${evidencePath}: pending profile drift`);
  }
  const injection = evidence.adapter_injection ?? {};
  if (
    injection.status !== 'executable_no_run' ||
    injection.runtime_status !== 'not_run' ||
    injection.source !== servicePath ||
    injection.constructor !== injectionConstructor ||
    injection.signature !== injectionSignature ||
    injection.test !== injectionTest ||
    injection.command !== injectionCommand ||
    injection.default_profile !== 'in_process' ||
    injection.remote_transport_implementation !== 'pending'
  ) failures.push(`${evidencePath}: adapter injection drift`);
  if (!sameSet((evidence.cases ?? []).map((entry) => entry.operation), expectedOperations)) {
    failures.push(`${evidencePath}: operation set drift`);
  }
  for (const entry of evidence.cases ?? []) {
    if (entry.runtime_evidence !== 'pending') {
      failures.push(`${evidencePath}: ${entry.operation} runtime status drift`);
    }
  }
  if (
    evidence.fallback_smoke?.status !== 'source_verified_no_compile' ||
    evidence.fallback_smoke?.runtime_evidence !== 'pending'
  ) failures.push(`${evidencePath}: fallback status drift`);
}

if (fallbackEvidence) {
  if (fallbackEvidence.schema_version !== 3) failures.push(`${fallbackEvidencePath}: schema_version drift`);
  if (
    fallbackEvidence.module !== 'blog' ||
    fallbackEvidence.role !== 'consumer' ||
    fallbackEvidence.provider !== 'comments'
  ) failures.push(`${fallbackEvidencePath}: identity drift`);
  if (fallbackEvidence.status !== 'source_verified_no_compile') failures.push(`${fallbackEvidencePath}: status drift`);
  if (fallbackEvidence.compile_policy !== 'not_run_by_request' || fallbackEvidence.runtime_status !== 'not_run') {
    failures.push(`${fallbackEvidencePath}: execution policy drift`);
  }
  if (fallbackEvidence.runner !== 'scripts/verify/verify-blog-comments-port-boundary.mjs') {
    failures.push(`${fallbackEvidencePath}: runner drift`);
  }
  const expectedSources = {
    consumer_service: servicePath,
    consumer_error_mapping: servicePath,
    public_snapshot_policy: snapshotPolicyPath,
    provider_port_registry: providerRegistryPath,
    graphql_runtime: graphqlRuntimePath,
    graphql_owner: graphqlOwnerPath,
    storefront_model: storefrontModelPath,
    storefront_graphql: storefrontGraphqlPath,
    storefront_native: storefrontNativePath,
    storefront_ui: storefrontUiPath,
    storefront_availability_policy: storefrontPolicyPath,
    storefront_comments_list: storefrontCommentsListPath,
    storefront_discussion_ui: storefrontDiscussionPath,
    host_snapshot_adapter: hostSnapshotAdapterPath,
    host_runtime_composition: hostRuntimeCompositionPath,
  };
  for (const [key, expected] of Object.entries(expectedSources)) {
    if (fallbackEvidence.source_contract?.[key] !== expected) {
      failures.push(`${fallbackEvidencePath}: ${key} source path drift`);
    }
  }
  if (!sameSet(fallbackEvidence.source_contract?.storefront_catalogs ?? [], storefrontCatalogPaths)) {
    failures.push(`${fallbackEvidencePath}: storefront catalog source path drift`);
  }
  const readDegradation = fallbackEvidence.storefront_read_degradation ?? {};
  if (
    readDegradation.status !== 'source_verified_no_compile' ||
    readDegradation.runtime_status !== 'not_run' ||
    readDegradation.operation !== 'list_public_comments_for_target' ||
    readDegradation.propagated_error_policy !== 'all_other_blog_errors' ||
    readDegradation.cached_thread_snapshot !== 'withheld_fail_closed' ||
    readDegradation.comment_form_fallback !== 'source_verified_hide_when_provider_unavailable' ||
    readDegradation.runtime_evidence !== 'pending'
  ) failures.push(`${fallbackEvidencePath}: storefront read degradation status drift`);
  if (!sameSet(readDegradation.transports ?? [], ['graphql', 'native_ssr'])) {
    failures.push(`${fallbackEvidencePath}: storefront transport parity drift`);
  }
  if (!sameSet(readDegradation.availability_states ?? [], ['AVAILABLE', 'UNAVAILABLE', 'TIMEOUT'])) {
    failures.push(`${fallbackEvidencePath}: availability state drift`);
  }
  if (!sameSet(readDegradation.degraded_error_kinds ?? [], ['ExternalService', 'Timeout'])) {
    failures.push(`${fallbackEvidencePath}: degraded error-kind drift`);
  }
  const cacheHit = readDegradation.degraded_payload?.cache_hit ?? {};
  const cacheMiss = readDegradation.degraded_payload?.cache_miss ?? {};
  if (
    cacheHit.cached_snapshot !== false ||
    cacheHit.availability !== 'preserve_unavailable_or_timeout' ||
    !Array.isArray(cacheHit.items) || cacheHit.items.length !== 0 ||
    cacheHit.total !== 0 || cacheHit.snapshot_discarded !== true
  ) failures.push(`${fallbackEvidencePath}: cache-hit degraded payload drift`);
  if (
    cacheMiss.cached_snapshot !== false ||
    cacheMiss.availability !== 'preserve_unavailable_or_timeout' ||
    !Array.isArray(cacheMiss.items) ||
    cacheMiss.items.length !== 0 ||
    cacheMiss.total !== 0 || cacheMiss.snapshot_discarded !== false
  ) failures.push(`${fallbackEvidencePath}: cache-miss degraded payload drift`);
  const cacheContract = readDegradation.cache_contract ?? {};
  if (
    cacheContract.source_of_truth !== 'comments_owner_only' ||
    cacheContract.write_policy !== 'successful_public_read_best_effort' ||
    cacheContract.read_policy !== 'degraded_read_probe_only_never_served' ||
    cacheContract.key_encoding !== 'sha256_of_schema_bound_identity' ||
    cacheContract.envelope_schema_version !== 3 ||
    cacheContract.visibility_validation !== 'exact_identity_same_post_approved_only' ||
    cacheContract.maximum_payload_bytes !== 262144 ||
    cacheContract.host_cache_prefix !== 'blog-public-comments-snapshot-v1' ||
    cacheContract.host_ttl_seconds !== 900 ||
    cacheContract.host_max_keys !== 10000 ||
    cacheContract.host_cache_owner !== 'rustok-cache CacheService' ||
    cacheContract.cache_failures !== 'best_effort_do_not_change_owner_response'
  ) failures.push(`${fallbackEvidencePath}: cache contract drift`);
  if (!sameSet(cacheContract.key_identity ?? [], [
    'tenant_id', 'post_id', 'requested_locale', 'fallback_locale', 'public_channel_slug',
    'page', 'per_page', 'projection_revision',
  ])) failures.push(`${fallbackEvidencePath}: cache identity drift`);
  if (
    fallbackEvidence.fallback_smoke?.status !== 'source_verified_no_compile' ||
    fallbackEvidence.fallback_smoke?.status_scope !== 'degraded_read_runtime_execution_only' ||
    fallbackEvidence.fallback_smoke?.runtime_evidence !== 'pending'
  ) failures.push(`${fallbackEvidencePath}: degraded-mode status drift`);
  if (!sameSet(readDegradation.ui_states ?? [], [
    'comments_temporarily_unavailable_article_still_available',
    'comments_timeout_article_still_available',
  ])) failures.push(`${fallbackEvidencePath}: fail-closed UI state drift`);
}

const providerOperations = providerRegistry?.ports?.find((entry) => entry.name === 'CommentsThreadPort')?.operations ?? [];
if (!sameSet(providerOperations, [...expectedOperations, 'set_thread_status'])) failures.push(`${providerRegistryPath}: port operation drift`);
const dependency = consumerRegistry?.provider_dependencies?.find((entry) => entry.module === 'comments');
if (!dependency || dependency.port !== 'CommentsThreadPort' || ![providerRegistry, dependency].every(isCurrentCommentsThreadContract)
) failures.push(`${consumerRegistryPath}: Comments dependency drift`);
if (!sameSet(dependency?.operations ?? [], expectedOperations)) failures.push(`${consumerRegistryPath}: dependency operation drift`);
if (!sameSet((consumerRegistry?.contract_tests?.cases ?? []).map((entry) => entry.operation), expectedOperations)) {
  failures.push(`${consumerRegistryPath}: contract-test operation drift`);
}
const registryInjection = consumerRegistry?.contract_tests?.adapter_injection ?? {};
if (
  registryInjection.status !== 'executable_no_run' ||
  registryInjection.runtime_status !== 'not_run' ||
  registryInjection.source !== servicePath ||
  registryInjection.constructor !== injectionConstructor ||
  registryInjection.signature !== injectionSignature ||
  registryInjection.test !== injectionTest ||
  registryInjection.command !== injectionCommand ||
  registryInjection.remote_transport_implementation !== 'pending'
) failures.push(`${consumerRegistryPath}: adapter injection drift`);
if (
  consumerRegistry?.contract_tests?.status !== 'source_verified_no_compile' ||
  consumerRegistry?.contract_tests?.runtime_status !== 'pending' ||
  consumerRegistry?.contract_tests?.fallback_smoke?.status !== 'source_verified_no_compile'
) failures.push(`${consumerRegistryPath}: contract-test status drift`);

for (const marker of [
  'comments_thread_port: Option<Arc<dyn CommentsThreadPort>>',
  'pub fn from_runtime_capabilities(',
  'settings_reader: Option<SharedStaticModuleSettingsReader>',
  'require_comments_thread_port(',
  '.create_comment(',
  '.get_comment(',
  '.list_comments_for_target(',
  '.list_public_comments_for_target(',
  '.update_comment(',
  '.set_comment_status(',
  '.delete_comment(',
  'comments_write_port_context(',
  'comments_read_port_context(',
  'comments_public_read_port_context(',
  'PortActor::service(PUBLIC_COMMENTS_PORT_ACTOR)',
  '.with_deadline(timeout)',
  '.with_idempotency_key(format!("{correlation_id}:command:{command_id}"))',
  'PortErrorKind::Unavailable => rustok_core::error::ErrorKind::ExternalService',
  'PortErrorKind::Timeout => rustok_core::error::ErrorKind::Timeout',
  'BlogError::Rich(Box::new(',
  '.with_error_code(error.code)',
  'body: input.content',
  'content: record.body',
  'content_text: record.body_text',
  'Self::ensure_blog_target(&existing)?',
]) requireMarker(service, marker, servicePath);
if (service.includes('in_process_comments_thread_port')) failures.push(servicePath + ': Blog must not construct an in-process Comments provider');
if (service.includes('CommentService::new(')) failures.push(servicePath + ': Blog must not use an implicit CommentsService fallback constructor');

for (const marker of [
  'pub trait PublicCommentsSnapshotStore: Send + Sync',
  'pub async fn list_public_comments_with_snapshot(',
  'SecurityContext::public_read()',
  'PublicCommentsAvailability::Available',
  'PublicCommentsAvailability::Unavailable',
  'PublicCommentsAvailability::Timeout',
  'fn degraded_comments(availability: PublicCommentsAvailability) -> PublicCommentsRead',
  'cached_snapshot: false',
  'items: Vec::new()',
  'total: 0',
  'Blog withheld a cached public comments snapshot because moderation freshness could not be proven',
  'store_snapshot_best_effort',
  'load_snapshot_best_effort',
  'stable_projection_revision',
  'let stable_cursor_before = if snapshot_store.is_some()',
  'projection_revision_after',
  'MAX_PUBLIC_COMMENTS_SNAPSHOT_BYTES: usize = 256 * 1024',
  'const SNAPSHOT_CACHE_TIMEOUT_MS: u64 = 250;',
  'tokio::time::timeout(',
  'Duration::from_millis(SNAPSHOT_CACHE_TIMEOUT_MS)',
  'store.store(key, bytes)',
  'store.load(&key)',
  'snapshot.schema_version == SNAPSHOT_SCHEMA_VERSION',
  'snapshot.identity == *identity',
  'item.post_id == identity.post_id && item.status == "approved"',
  'sha256_digest(&[b"blog-public-comments-snapshot-v3\\0", encoded.as_slice()])',
  'ErrorKind::ExternalService => Some(PublicCommentsAvailability::Unavailable)',
  'ErrorKind::Timeout => Some(PublicCommentsAvailability::Timeout)',
  'return Err(error);',
  'live response failed snapshot visibility checks',
]) requireMarker(snapshotPolicy, marker, snapshotPolicyPath);
for (const marker of ['Redis', 'redis::', 'DatabaseConnection', 'sys_events']) {
  requireNoMarker(snapshotPolicy, marker, snapshotPolicyPath);
}

for (const marker of [
  'public_comments_snapshot_store: Option<Arc<dyn PublicCommentsSnapshotStore>>',
  'shared_get::<Arc<dyn PublicCommentsSnapshotStore>>()',
  'pub(crate) fn public_comments_snapshot_store(',
]) requireMarker(graphqlRuntime, marker, graphqlRuntimePath);

for (const marker of [
  'pub enum GqlBlogCommentsAvailability',
  'pub availability: GqlBlogCommentsAvailability',
  'pub cached_snapshot: bool',
  'list_public_comments_with_snapshot(',
  'runtime.public_comments_snapshot_store()',
  'availability: read.availability.into()',
  'cached_snapshot: read.cached_snapshot',
  '.map_err(crate::error::public::to_graphql_error)?;',
]) requireMarker(graphqlOwner, marker, graphqlOwnerPath);
requireNoMarker(graphqlOwner, 'fn graphql_comments_read_availability(', graphqlOwnerPath);

for (const marker of [
  'pub enum BlogCommentsAvailability',
  '#[serde(rename_all = "SCREAMING_SNAKE_CASE")]',
  'pub availability: BlogCommentsAvailability',
  '#[serde(default, rename = "cachedSnapshot")]',
  'pub cached_snapshot: bool',
]) requireMarker(storefrontModel, marker, storefrontModelPath);

requireMarker(
  storefrontGraphql,
  'publicComments(locale: $locale, page: $commentsPage, perPage: $commentsPerPage) { availability cachedSnapshot total items',
  storefrontGraphqlPath,
);

for (const marker of [
  'list_public_comments_with_snapshot(',
  'shared_get::<Arc<dyn PublicCommentsSnapshotStore>>()',
  'availability: map_comments_availability(public_comments.availability)',
  'cached_snapshot: public_comments.cached_snapshot',
  'map_comments_availability(',
]) requireMarker(storefrontNative, marker, storefrontNativePath);
requireNoMarker(storefrontNative, 'fn comments_read_availability(', storefrontNativePath);

// Bounded source checks follow the actual FFA owner: availability decisions
// live in the pure policy, while adapters consume its state and localized copy.
// This is source evidence, not a Rust parser or behavioral/runtime proof.
requireMarker(storefrontCore, 'pub mod discussion;', storefrontCorePath);
const policyStart = storefrontPolicy.indexOf('pub fn comments_view(');
const policyTail = policyStart < 0 ? '' : storefrontPolicy.slice(policyStart);
const nextTestModule = policyTail.indexOf('\n#[cfg(test)]');
const policyFunction = (nextTestModule < 0 ? policyTail : policyTail.slice(0, nextTestModule))
  .replace(/\s+/g, ' ');
for (const marker of [
  'use BlogCommentsAvailability::*;',
  'match comments.availability {',
  'Available | Disabled => None,',
  'ReadOnly => Some((',
  'Unavailable => Some((',
  'Timeout => Some((',
  'show_section: comments.availability != Disabled',
  'show_comments: matches!(comments.availability, Available | ReadOnly)',
  'can_reply: comments.availability == Available',
]) requireMarker(policyFunction, marker, storefrontPolicyPath);

const commentsRenderer = storefrontCommentsList.replace(/\s+/g, ' ');
for (const marker of [
  'crate::core::discussion::comments_view(&comments, comments_page)',
  'if !state.show_section',
  'if !state.show_comments',
  'state .degraded_message .map(|(key, fallback)| t(locale.as_deref(), key, fallback))',
  'on_reply.filter(|_| state.can_reply)',
  '{degraded_message.map(|message| view!',
]) requireMarker(commentsRenderer, marker, storefrontCommentsListPath);
requireMarker(storefrontDiscussion.replace(/\s+/g, ' '),
  'crate::core::discussion::comments_view(&props.comments, props.comments_page).can_reply',
  storefrontDiscussionPath);
for (const [catalogPath, catalog] of storefrontCatalogs) {
  for (const key of ['readOnly', 'unavailable', 'timeout']) {
    const entry = new RegExp(`^blog-comments-${key} =([^\\r\\n]*)$`, 'm').exec(catalog);
    if (!entry?.[1].trim()) {
      failures.push(`${catalogPath}: missing nonempty Blog comments ${key} disclosure`);
    }
  }
  requireNoMarker(catalog, 'unavailableCached', catalogPath);
  requireNoMarker(catalog, 'timeoutCached', catalogPath);
  requireNoMarker(catalog, 'Showing a recent cached snapshot', catalogPath);
}

for (const marker of [
  'CACHE_PREFIX: &str = "blog-public-comments-snapshot-v1"',
  'SNAPSHOT_TTL: Duration = Duration::from_secs(15 * 60)',
  'MAX_SNAPSHOT_KEYS: u64 = 10_000',
  '.backend(CACHE_PREFIX, SNAPSHOT_TTL, MAX_SNAPSHOT_KEYS)',
  '.set_with_ttl(key, value, SNAPSHOT_TTL)',
  'ensure_cache_service(runtime_ctx)',
  'Arc<dyn PublicCommentsSnapshotStore>',
  'extensions.insert(store)',
]) requireMarker(hostSnapshotAdapter, marker, hostSnapshotAdapterPath);
for (const marker of ['redis::Client', 'RUSTOK_REDIS_URL', 'REDIS_URL']) {
  requireNoMarker(hostSnapshotAdapter, marker, hostSnapshotAdapterPath);
}

for (const marker of [
  '#[path = "blog_public_comments_snapshot.rs"]',
  'mod blog_public_comments_snapshot;',
  'blog_public_comments_snapshot::register(&mut extensions, &runtime_ctx);',
]) requireMarker(hostRuntimeComposition, marker, hostRuntimeCompositionPath);

const directBypasses = [...service.matchAll(/\.comments\s*\.\s*([a-z_]+)\s*\(/g)].map((match) => match[1]);
if (directBypasses.length > 0) {
  failures.push(`${servicePath}: direct CommentsService bypass ${directBypasses.sort().join('|')}`);
}

// Rustfmt may wrap a method chain between the lookup and its result check.
const snapshotPolicyChains = snapshotPolicy.replace(/\s*\n\s*\.(?=await\b|is_some\()/g, '.');
for (const smokeCase of fallbackEvidence?.fallback_smoke?.cases ?? []) {
  for (const marker of smokeCase.source_markers ?? []) requireMarker(service, marker, `${fallbackEvidencePath}:${smokeCase.operation}`);
  for (const marker of smokeCase.typed_error_markers ?? []) requireMarker(service, marker, `${fallbackEvidencePath}:${smokeCase.operation}:error`);
  for (const marker of smokeCase.snapshot_markers ?? []) requireMarker(snapshotPolicyChains, marker, `${fallbackEvidencePath}:${smokeCase.operation}:snapshot`);
  if (!expectedOperations.includes(smokeCase.operation)) failures.push(`${fallbackEvidencePath}: unknown operation ${smokeCase.operation}`);
  if (!(evidence?.fallback_smoke?.degraded_modes ?? []).includes(smokeCase.degraded_mode)) {
    failures.push(`${fallbackEvidencePath}: degraded mode drift for ${smokeCase.operation}`);
  }
}

for (const marker of [
  'blog-comments-consumer-static-matrix.json',
  'blog-comments-runtime-fallback-smoke.json',
  'verify:blog:comments-port-boundary',
  'test:verify:blog:comments-port-boundary',
  'source_verified_no_compile',
  'typed storefront comments availability',
  'CommentService::from_runtime_capabilities',
]) requireMarker(plan, marker, planPath);

for (const marker of [
  'storefront_public_comments_fail_closed_source_ready_maintainer_execution_pending',
  'degraded public-snapshot policy is fail-closed',
  'cachedSnapshot=false',
  'both storefront transports suppress cached items',
  'projection_revision',
  'hide_comment_form',
]) requireMarker(plan, marker, planPath);

if (failures.length > 0) {
  console.error('Blog Comments port boundary verification failed:');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log('Blog Comments consumer, fail-closed degraded reads, and storefront transport boundary is consistent');
