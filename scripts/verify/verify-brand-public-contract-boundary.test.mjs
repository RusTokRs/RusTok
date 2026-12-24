import test from "node:test";
import assert from "node:assert/strict";
import { readSources, verifyBrandBoundary } from "./verify-brand-public-contract-boundary.mjs";
const baseline = readSources();
test("actual Brand boundary passes", () => assert.deepEqual(verifyBrandBoundary(baseline), []));
for (const [key,marker,replacement] of [
  ["manifest","dep:rustok-brand-ports","dep:rustok-brand"],
  ["ports","uuid.workspace = true","sea-orm.workspace = true"],
  ["query","selected_brand_read_port","BrandService::new"],
  ["query","active.tenant_id != tenant.id","false"],
  ["query","snapshot.tenant_id != tenant.id","false"],
  ["mutation","selected_brand_write_port","BrandService::new"],
  ["mutation","scoped_caller_idempotency_key","unsafe_key"],
  ["runtime","ctx.data_opt::<BrandWrite>()","native_owner()"],
  ["host","read_override.flatten()","native_owner()"],
  ["owner","PortCallPolicy::write()","PortCallPolicy::read()"],
  ["owner","idempotency::admit(","unsafe_admit("],
  ["owner","idempotency::fail(","unsafe_fail("],
  ["commands","idempotency::complete(&txn, lease, &value)","unsafe_complete(&txn, lease, &value)"],
  ["dto","deserialize_optional_optional","broken_deserialize"],
]) {
  test(`rejects ${key}: ${marker}`, () => {
    assert.ok(baseline[key].includes(marker));
    const changed = {...baseline,[key]:baseline[key].replaceAll(marker,replacement)};
    assert.notDeepEqual(verifyBrandBoundary(changed),[]);
  });
}
