#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const failures = [];
const files = {
  evidence: 'crates/modules/rustok-blog/contracts/evidence/blog-comments-storefront-write-surface.json',
  fallback: 'crates/modules/rustok-blog/contracts/evidence/blog-comments-runtime-fallback-smoke.json',
  blogRegistry: 'crates/modules/rustok-blog/contracts/blog-fba-registry.json',
  commentsRegistry: 'crates/modules/rustok-comments/contracts/comments-fba-registry.json',
  readme: 'crates/modules/rustok-blog/storefront/README.md',
  ui: 'crates/modules/rustok-blog/storefront/src/ui/comment.rs',
  graphql: 'crates/modules/rustok-blog/storefront/src/transport/graphql_adapter.rs',
  native: 'crates/modules/rustok-blog/storefront/src/transport/native_server_adapter.rs',
  facade: 'crates/modules/rustok-blog/storefront/src/transport/mod.rs',
  model: 'crates/modules/rustok-blog/storefront/src/model.rs',
  plan: 'crates/modules/rustok-blog/docs/implementation-plan.md',
};

const absolute = (relativePath) => path.join(repoRoot, relativePath);
const read = (relativePath) => {
  const target = absolute(relativePath);
  if (!fs.existsSync(target)) {
    failures.push(`${relativePath}: missing file`);
    return '';
  }
  return fs.readFileSync(target, 'utf8');
};
const parse = (relativePath) => {
  try {
    return JSON.parse(read(relativePath));
  } catch (error) {
    failures.push(`${relativePath}: invalid JSON: ${error.message}`);
    return null;
  }
};
const need = (source, marker, label) => {
  if (!source.includes(marker)) failures.push(`${label}: missing ${marker}`);
};
const forbid = (source, marker, label) => {
  if (source.includes(marker)) failures.push(`${label}: forbidden ${marker}`);
};
const exactSingle = (value, expected) =>
  Array.isArray(value) && value.length === 1 && value[0] === expected;

const evidence = parse(files.evidence);
const fallback = parse(files.fallback);
const blogRegistry = parse(files.blogRegistry);
const commentsRegistry = parse(files.commentsRegistry);
const readme = read(files.readme);
const selectedPostUiPath = 'crates/modules/rustok-blog/storefront/src/ui/leptos/selected_post_card.rs';
const ui = read(files.ui);
const selectedPostUi = read(selectedPostUiPath);
const graphql = read(files.graphql);
const native = read(files.native);
const facade = read(files.facade);
const model = read(files.model);
const commentService = read('crates/modules/rustok-blog/src/services/comment.rs') + '\n' + read('crates/modules/rustok-blog/src/services/comment/commands.rs');
// The pre-create admission and the post-create revalidation both go through
// ensure_public_comment_creation_allowed (comments mode + public post
// visibility), which itself delegates to ensure_public_post_visible.
const publicVisibilityCheckCount =
  (commentService.match(/ensure_public_comment_creation_allowed\(tenant_id, post_id, public_channel_slug\)/g) ?? []).length;
if (publicVisibilityCheckCount < 2) {
  failures.push('comment service: public visibility must be revalidated after the external create');
}
need(
  commentService,
  'self.ensure_public_post_visible(tenant_id, post_id, public_channel_slug)',
  'comment service',
);
need(
  commentService,
  '"delete-after-public-target-loss"',
  'comment service',
);
need(
  commentService,
  'compensate_created_comment(',
  'comment service',
);
// rustfmt breaks the `if let` across lines; pin the two halves separately.
need(
  commentService,
  'if let Err(compensation_error) =',
  'comment service',
);
need(
  commentService,
  'self.compensate_created_comment(tenant_id, record.id)',
  'comment service',
);
need(
  commentService,
  'Err(revalidation_error) => {',
  'comment service',
);
need(
  commentService,
  'return Err(revalidation_error);',
  'comment service',
);
need(
  commentService,
  'target policy could not be confirmed after comment creation',
  'comment service',
);
need(
  commentService,
  'let system_security = SecurityContext::system();',
  'comment service',
);
need(
  commentService,
  'compensate_created_comment',
  'comment service',
);
if (commentService.includes(
  'compensate_created_comment(tenant_id, &security',
)) {
  failures.push('comment service: compensation must not reuse the caller security context');
}
const plan = read(files.plan);

if (evidence) {
  if (
    evidence.schema_version !== 1 ||
    evidence.module !== 'blog' ||
    evidence.surface !== 'storefront_comments_write_surface' ||
    evidence.owner !== 'rustok-blog-storefront' ||
    evidence.status !== 'source_verified_present' ||
    evidence.actualization !== 'active_storefront_write_surface_source_verified' ||
    evidence.legacy_degraded_mode !== 'hide_comment_form_on_unavailable_or_timeout' ||
    evidence.legacy_registry_semantics !==
      'explicit_provider_absence_policy'
  ) failures.push(`${files.evidence}: identity/status drift`);

  const expectedInventory = {
    readme: files.readme,
    ui: files.ui,
    graphql_transport: files.graphql,
    native_transport: files.native,
    transport_facade: files.facade,
    model: files.model,
    comment_service: 'crates/modules/rustok-blog/src/services/comment.rs',
  };
  for (const [key, expected] of Object.entries(expectedInventory)) {
    if (evidence.source_inventory?.[key] !== expected) {
      failures.push(`${files.evidence}: source_inventory.${key} drift`);
    }
  }
  for (const [key, expected] of [
    ['storefront_responsibility_is_dual_path_read', true],
    ['approved_public_comments_are_read_only_projection', true],
    ['graphql_transport_contains_storefront_query_only', false],
    ['native_transport_contains_storefront_data_read_only', false],
    ['leptos_ui_renders_comments_without_submit_surface', false],
    ['create_comment_surface_present', true],
    ['comment_form_present', true],
    ['textarea_present', false],
    ['submit_handler_present', true],
    ['channel_context_required_for_create', true],
    ['channel_module_state_checked_for_create', true],
    ['missing_channel_context_fails_closed', true],
    ['disabled_channel_fails_closed', true],
    ['post_create_public_visibility_revalidated', true],
    ['visibility_loss_compensation_present', true],
    ['post_create_visibility_failure_compensation_present', true],
    ['compensation_uses_trusted_system_actor', true],
    ['production_behavior_changed', false],
    ['runtime_execution_observed', false],
    ['browser_execution_observed', false],
  ]) {
    if (evidence.source_contract?.[key] !== expected) {
      failures.push(`${files.evidence}: source_contract.${key} must be ${expected}`);
    }
  }
  if (
    evidence.planning_effect?.comment_form_fallback !== 'source_verified' ||
    evidence.planning_effect?.cached_thread_snapshot !== 'withheld_fail_closed' ||
    evidence.planning_effect?.fallback_smoke_status !== 'source_verified_no_compile' ||
    evidence.planning_effect?.new_storefront_write_surface_authorized !== false ||
    !Array.isArray(evidence.execution) ||
    evidence.execution.length !== 0
  ) failures.push(`${files.evidence}: planning/execution drift`);
}

if (fallback) {
  if (fallback.source_contract?.storefront_write_surface_inventory !== files.evidence) {
    failures.push(`${files.fallback}: write-surface inventory path drift`);
  }
  if (
    fallback.storefront_read_degradation?.cached_thread_snapshot !== 'withheld_fail_closed' ||
    fallback.storefront_read_degradation?.comment_form_fallback !== 'source_verified_hide_when_provider_unavailable' ||
    fallback.storefront_read_degradation?.comment_form_fallback_interpretation !==
      'The active storefront write surface is rendered only when Comments is available; unavailable and timeout states preserve the article and explicit read availability.'
  ) failures.push(`${files.fallback}: fallback compatibility marker drift`);
  const writeSurface = fallback.storefront_write_surface ?? {};
  if (
    writeSurface.status !== 'source_verified_present' ||
    writeSurface.inventory !== files.evidence ||
    writeSurface.active_comment_form !== true ||
    writeSurface.active_create_comment_transport !== true ||
    writeSurface.legacy_degraded_mode !== 'hide_comment_form_on_unavailable_or_timeout' ||
    writeSurface.legacy_registry_semantics !==
      'explicit_provider_absence_policy' ||
    writeSurface.comment_form_fallback !== 'source_verified'
  ) failures.push(`${files.fallback}: write-surface actualization drift`);
  if (
    fallback.fallback_smoke?.status !== 'source_verified_no_compile' ||
    fallback.fallback_smoke?.status_scope !== 'degraded_read_runtime_execution_only' ||
    fallback.fallback_smoke?.runtime_evidence !== 'pending' ||
    !Array.isArray(fallback.fallback_smoke?.profiles) ||
    fallback.fallback_smoke?.profiles.length !== 0
  ) failures.push(`${files.fallback}: fallback runtime/profile scope drift`);
  const createCase = fallback.fallback_smoke?.cases?.find(
    (entry) => entry.operation === 'create_comment',
  );
  if (
    !createCase ||
    createCase.degraded_mode !== 'hide_comment_form' ||
    createCase.mode_status !== 'source_verified_no_compile' ||
    !createCase.expected_consumer_behavior?.includes('active storefront has an authenticated create-comment surface')
  ) failures.push(`${files.fallback}: create-comment degraded-mode contract drift`);
}

const blogDependency = blogRegistry?.provider_dependencies?.find(
  (entry) => entry.module === 'comments',
);
const commentsConsumer = commentsRegistry?.consumers?.find(
  (entry) => entry.module === 'blog',
);
for (const [label, value] of [
  ['Blog registry', blogDependency],
  ['Comments registry', commentsConsumer],
]) {
  if (!value?.degraded_modes?.includes('hide_comment_form')) {
    failures.push(`${label}: hide_comment_form mode is missing`);
  }
  if (!value?.degraded_modes?.includes('suppress_cached_thread_items')) {
    failures.push(`${label}: fail-closed cached-thread suppression mode is missing`);
  }
  if (!Array.isArray(value?.fallback_profiles) || value?.fallback_profiles.length !== 0) {
    failures.push(`${label}: legacy fallback profile must be empty array`);
  }
}

for (const marker of [
  'Owns dual-path read access for published posts',
  "Renders the selected post's approved public comments",
  'Owns public comment pagination',
]) need(readme, marker, files.readme);

need(graphql, 'query StorefrontBlog', files.graphql);
need(graphql, 'mutation CreateBlogComment', files.graphql);
need(graphql, 'createBlogComment', files.graphql);
need(native, 'endpoint = "blog/storefront-data"', files.native);
need(native, 'endpoint = "blog/comment-create"', files.native);
need(native, 'Blog is not available for the current channel', files.native);
const nativeCreate =
  native.match(/^async fn create_blog_comment_native\([\s\S]*?^\}/m)?.[0] ?? '';
const nativeTenantCheck =
  /rustok_api::is_tenant_module_enabled\(\s*runtime_ctx\.db\(\),\s*tenant\.id,\s*MODULE_SLUG\s*,?\s*\)\s*\.await/;
const nativeChannelCheck =
  /require_blog_comment_channel_enabled\(\s*&runtime_ctx,\s*tenant\.id,\s*request_context\.as_ref\(\)\s*,?\s*\)\s*\.await\?/;
const nativeCommand = nativeCreate.indexOf('.create_public_comment(');
const nativeTenantGate = nativeCreate.search(nativeTenantCheck);
const nativeChannelGate = nativeCreate.search(nativeChannelCheck);
if (
  nativeTenantGate < 0 ||
  nativeChannelGate < 0 ||
  nativeCommand <= nativeTenantGate ||
  nativeCommand <= nativeChannelGate
) {
  failures.push(`${files.native}: native comment creation must check the Blog tenant and channel before invoking the owner command`);
}
need(facade, 'pub async fn create_comment(', files.facade);
need(facade, 'blog_comment_create', files.facade);
need(ui, 'CommentComposer', files.ui);
need(ui, 'let submit = Action::new_local', files.ui);
need(ui, 'transport::create_comment(', files.ui);
need(selectedPostUi, '<crate::ui::comment::BlogDiscussion props=discussion', selectedPostUiPath);

for (const marker of [
  'storefront_comment_form_active_source_verified',
  'owns the public comment write surface',
  'hide_comment_form',
  'fallback_vocabulary_for_active_storefront_write_surface',
  'comment_form_fallback = source_verified',
  'storefront_public_comments_fail_closed_source_ready_maintainer_execution_pending',
  'cachedSnapshot=false',
  'suppress_cached_thread_items',
]) need(plan, marker, files.plan);

if (failures.length) {
  console.error('[verify-blog-comments-storefront-write-surface] FAIL');
  failures.forEach((failure) => console.error(`- ${failure}`));
  process.exit(Math.min(failures.length, 255));
}

console.log(
  '[verify-blog-comments-storefront-write-surface] PASS write_surface=present comment_form_fallback=source_verified execution=not_run',
);
