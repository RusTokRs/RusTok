#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const query = readFileSync(path.join(root, 'crates/modules/rustok-forum/src/graphql/query_runtime.rs'), 'utf8');
const mutation = readFileSync(path.join(root, 'crates/modules/rustok-forum/src/graphql/mutation.rs'), 'utf8');

function requireEarlyTenantScope(source, method, before) {
  const start = source.indexOf(`async fn ${method}(`);
  if (start < 0) throw new Error(`missing GraphQL method: ${method}`);
  const end = source.indexOf('\n    async fn ', start + 1);
  const body = source.slice(start, end < 0 ? undefined : end);
  const scope = body.indexOf(method.endsWith('_vote') || method.endsWith('_subscription')
    ? 'super::engagement_storage(ctx, binding_hint)?;'
    : 'resolve_tenant_scope(tenant, Some(tenant_id))?;');
  const effect = body.indexOf(before);
  if (scope < 0 || effect < 0 || scope > effect) {
    throw new Error(`${method} must bind tenantId to the request before ${before}`);
  }
}

requireEarlyTenantScope(query, 'forum_user_stats', 'UserStatsService::new');
for (const operation of ['set', 'clear']) {
  for (const resource of ['topic_vote', 'reply_vote', 'topic_subscription', 'category_subscription']) {
    requireEarlyTenantScope(mutation, `${operation}_forum_${resource}`, `.${operation}_${resource}(`);
  }
}
console.log('forum GraphQL stats, vote and subscription scope verification passed');
