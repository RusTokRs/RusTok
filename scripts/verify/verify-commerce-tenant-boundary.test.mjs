import test from "node:test";
import assert from "node:assert/strict";
import { readSources, verifyCommerceTenantBoundary } from "./verify-commerce-tenant-boundary.mjs";
const source = readSources();
test("actual Commerce Tenant boundary", () => assert.deepEqual(verifyCommerceTenantBoundary(source), []));
for (const [key, marker, replacement] of [
  ["manifest", "dep:rustok-api", "dep:rustok-tenant"],
  ["ports", "rustok-api.workspace = true", "sea-orm.workspace = true"],
  ["context", "self.channel_locales.as_deref().ok_or_else(", "native_tenant()"],
  ["context", "selected.read_locale_policy(context, channel_id)", "selected.read_locale_policy(context, page_channel)"],
  ["channel", "if !self.is_active", "if false"],
  ["channel", "self.verify_scope(tenant, channel, slug)?", "Ok(())?"],
  ["channel", "if !policy.locales.contains(locale)", "if false"],
  ["runtime", "host.shared_get::<Option<SharedChannelLocalePolicyPort>>()", "host.shared_get::<SharedChannelLocalePolicyPort>()"],
  ["runtime", "return data.channel_locales.clone()", "return native_tenant()"],
  ["runtime", "ctx.data_opt::<Option<SharedChannelLocalePolicyPort>>()", "ctx.data_opt::<SharedChannelLocalePolicyPort>()"],
  ["httpPatch", "command.expected_default_locale_revision = revision", "command.expected_default_locale_revision = None"],
  ["cart", "command.expected_default_locale_revision = revision", "command.expected_default_locale_revision = None"],
  ["cartOwner", "proof.configuration.revision == revision", "true"],
  ["host", "shared_get::<Option<TenantBinding>>()", "shared_get::<TenantBinding>()"],
  ["plan", ".resolve_prepared_checkout_context(tenant_id, cart)", ".resolve_context(tenant_id, input)"],
  ["plan", "StoreContextService::with_selected_ports(None, region_read_port)", "StoreContextService::with_selected_ports(storefront_languages, region_read_port)"],
  ["buyer", "StoreContextService::from_host(&scope.host)", "StoreContextService::new(scope.host.db_clone(), region)"],
  ["shop", "shared_get::<Option<Settings>>()", "shared_get::<Settings>()"],
  ["shop", 'settings.settings(tenant_id, "commerce")', "TenantService::new(db).find_tenant_module(tenant_id, \"commerce\")"],
]) {
  test(`refuses ${key}: ${marker}`, () => {
    assert.ok(source[key].includes(marker), "mutation targets actual source");
    assert.notDeepEqual(verifyCommerceTenantBoundary({...source, [key]: source[key].replaceAll(marker, replacement)}), []);
  });
}
