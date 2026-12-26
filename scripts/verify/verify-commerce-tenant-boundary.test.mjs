import test from "node:test";
import assert from "node:assert/strict";
import { readSources, verifyCommerceTenantBoundary } from "./verify-commerce-tenant-boundary.mjs";
const source = readSources();
test("actual Commerce Tenant boundary", () => assert.deepEqual(verifyCommerceTenantBoundary(source), []));
for (const [key, marker, replacement] of [
  ["manifest", "dep:rustok-api", "dep:rustok-tenant"],
  ["ports", "rustok-api.workspace = true", "sea-orm.workspace = true"],
  ["context", "self.storefront_languages.as_ref().ok_or_else(", "native_tenant()"],
  ["context", "bounded_language_read(", "unbounded_read("],
  ["adapter", "if !row.is_active", "if false"],
  ["adapter", "tenant.locale_policy_identity_mismatch", "ignored"],
  ["context", "tenant.locale_policy_duplicate_locale", "tenant.ignored_duplicate"],
  ["runtime", "host.shared_get::<Option<StorefrontLanguages>>()", "host.shared_get::<StorefrontLanguages>()"],
  ["runtime", "return data.storefront_languages.clone()", "return native_tenant()"],
  ["runtime", "ctx.data_opt::<Option<StorefrontLanguages>>()", "ctx.data_opt::<StorefrontLanguages>()"],
  ["host", "shared_get::<Option<TenantBinding>>()", "shared_get::<TenantBinding>()"],
  ["journal", "storefront_languages: legacy_checkout.selected_storefront_languages()", "storefront_languages: None"],
  ["staged", "runtime.selected_storefront_languages()", "None"],
  ["buyer", "StoreContextService::from_host(&scope.host)", "StoreContextService::new(scope.host.db_clone(), region)"],
  ["shop", "shared_get::<Option<Settings>>()", "shared_get::<Settings>()"],
  ["shop", 'settings.settings(tenant_id, "commerce")', "TenantService::new(db).find_tenant_module(tenant_id, \"commerce\")"],
]) {
  test(`refuses ${key}: ${marker}`, () => {
    assert.ok(source[key].includes(marker), "mutation targets actual source");
    assert.notDeepEqual(verifyCommerceTenantBoundary({...source, [key]: source[key].replaceAll(marker, replacement)}), []);
  });
}
