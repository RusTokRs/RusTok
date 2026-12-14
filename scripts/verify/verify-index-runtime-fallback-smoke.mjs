import { existsSync, readFileSync } from 'node:fs';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const exists = (path) => existsSync(new URL(path, root));
const fail = (message) => {
  console.error(`[verify-index-runtime-fallback-smoke] ${message}`);
  process.exit(1);
};

const nativeAdapter = read('crates/modules/rustok-index/admin/src/transport/native_server_adapter.rs');
const owner = read('crates/modules/rustok-index/src/admin_http.rs');
const http = read('apps/server/src/services/app_router/index_http.rs');
const snapshot = read('crates/modules/rustok-index/src/admin_http/snapshot.rs');
const model = read('crates/modules/rustok-index/ports/src/admin_http.rs');
const core = read('crates/modules/rustok-index/admin/src/core.rs');

if (exists('crates/modules/rustok-index/src/ports.rs')) fail('legacy runtime fallback ports must not exist');
for (const table of ['index_content', 'index_products', 'search_index']) {
  if (owner.includes(table) || snapshot.includes(table)) fail(`admin adapter must not read legacy table ${table}`);
}
for (const marker of ['partition_status', 'replay_available', 'can_manage', 'inbox_metrics', 'job_metrics']) {
  if (!snapshot.includes(marker) || !model.includes(marker)) {
    fail(`live Index admin snapshot missing ${marker}`);
  }
}
if (!core.includes('stat_cards')) fail('admin core must expose generic status cards');
if (!nativeAdapter.includes('endpoint = "index/bootstrap"')
    || !model.includes('"/api/fn/index/bootstrap"')
    || !http.includes('.route(BOOTSTRAP_PATH, post(bootstrap))')) {
  fail('native admin bootstrap must remain available to both Axum and Leptos callers');
}

console.log('[verify-index-runtime-fallback-smoke] Index admin is detached from legacy tables and exposes live storage and operator state');
