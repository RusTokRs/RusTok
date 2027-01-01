#!/usr/bin/env node

import { readdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const graphqlDir = path.join(root, 'crates/modules/rustok-forum/src/graphql');
const resolvers = new Map(
  readdirSync(graphqlDir)
    .filter((file) => file.endsWith('.rs'))
    .map((file) => [file, readFileSync(path.join(graphqlDir, file), 'utf8')]),
);
const query = resolvers.get('query_runtime.rs');
const mutation = resolvers.get('mutation.rs');

for (const source of resolvers.values()) {
  for (const [, name, signature] of source.matchAll(/async fn (\w+)\(\s*(&self,[\s\S]*?)\)\s*->/g)) {
    if (/\bctx:\s*&Context/.test(signature) && /\b(?:tenant_id|binding_hint|tenantId)\b/.test(signature)) {
      throw new Error(`${name} still exposes a storage selector`);
    }
  }
}

function requireEarlyTenantScope(source, method, before) {
  const start = source.indexOf(`async fn ${method}(`);
  if (start < 0) throw new Error(`missing GraphQL method: ${method}`);
  const end = source.indexOf('\n    async fn ', start + 1);
  const body = source.slice(start, end < 0 ? undefined : end);
  const header = body.slice(0, body.indexOf(') ->'));
  if (/\b(?:tenant_id|binding_hint|tenantId)\b/.test(header)) {
    throw new Error(`${method} still exposes a storage selector`);
  }
  const scope = body.indexOf('rustok_api::StorageScope::graphql(ctx, None)?;');
  const effect = body.indexOf(before);
  if (scope < 0 || effect < 0 || scope > effect) {
    throw new Error(`${method} must use the admitted storage binding before ${before}`);
  }
}

requireEarlyTenantScope(query, 'forum_user_stats', 'UserStatsService::new');
for (const operation of ['set', 'clear']) {
  for (const resource of ['topic_vote', 'reply_vote', 'topic_subscription', 'category_subscription']) {
    requireEarlyTenantScope(mutation, `${operation}_forum_${resource}`, `.${operation}_${resource}(`);
  }
}
console.log('Forum GraphQL fields use request storage. Stats, vote and subscription admission order verified.');
