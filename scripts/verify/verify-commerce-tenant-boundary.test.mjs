import test from "node:test";
import assert from "node:assert/strict";
import { readSources, verifyCommerceTenantBoundary } from "./verify-commerce-tenant-boundary.mjs";
const source = readSources();
test("actual Commerce Tenant boundary", () => assert.deepEqual(verifyCommerceTenantBoundary(source), []));
for (const [key, marker, replacement] of [
  ["manifest", "dep:rustok-tenant-ports", "dep:rustok-tenant"],
  ["ports", "rustok-api.workspace = true", "sea-orm.workspace = true"],
  ["context", "self.tenant_read.as_ref().ok_or_else(", "native_tenant()"],
  ["context", "bounded_tenant_read(binding.tenant.read_tenant(", "binding.tenant.read_tenant("],
  ["context", "bounded_tenant_read(binding.locales.read_locale_policy(", "binding.locales.read_locale_policy("],
  ["context", "tenant.locale_policy_duplicate_locale", "tenant.ignored_duplicate"],
  ["runtime", "host.shared_get::<Option<TenantRead>>()", "host.shared_get::<TenantRead>()"],
  ["runtime", "return data.tenant_read.clone()", "return native_tenant()"],
  ["runtime", "ctx.data_opt::<Option<TenantRead>>()", "ctx.data_opt::<TenantRead>()"],
  ["host", "shared_get::<Option<TenantBinding>>()", "shared_get::<TenantBinding>()"],
  ["journal", "tenant_read: legacy_checkout.selected_tenant_read_binding()", "tenant_read: None"],
  ["staged", "runtime.selected_tenant_read_binding()", "None"],
  ["buyer", "StoreContextService::from_host(&scope.host)", "StoreContextService::new(scope.host.db_clone(), region)"],
  ["shop", "shared_get::<Option<Settings>>()", "shared_get::<Settings>()"],
  ["shop", 'settings.settings(tenant_id, "commerce")', "TenantService::new(db).find_tenant_module(tenant_id, \"commerce\")"],
]) {
  test(`refuses ${key}: ${marker}`, () => {
    assert.ok(source[key].includes(marker), "mutation targets actual source");
    assert.notDeepEqual(verifyCommerceTenantBoundary({...source, [key]: source[key].replaceAll(marker, replacement)}), []);
  });
}
