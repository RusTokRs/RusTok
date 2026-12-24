#!/usr/bin/env node
// Brand FBA: selected owner capabilities and receipt transaction invariants.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
export const files = {
  manifest: "crates/modules/rustok-commerce/Cargo.toml",
  ports: "crates/modules/rustok-brand/ports/Cargo.toml",
  contract: "crates/modules/rustok-brand/ports/src/lib.rs",
  dto: "crates/modules/rustok-brand/ports/src/dto.rs",
  owner: "crates/modules/rustok-brand/src/services/brand/public_ports.rs",
  commands: "crates/modules/rustok-brand/src/services/brand/commands.rs",
  query: "crates/modules/rustok-commerce/src/graphql/product_catalog.rs",
  mutation: "crates/modules/rustok-commerce/src/graphql/mutations/catalog.rs",
  runtime: "crates/modules/rustok-commerce/src/graphql_runtime.rs",
  host: "apps/server/src/services/commerce_provider_runtime.rs",
};
export const readSources = () => Object.fromEntries(Object.entries(files).map(([key,file]) => [key,fs.readFileSync(path.join(root,file),"utf8")]));
export function verifyBrandBoundary(source) {
  const problems = [];
  const need = (key, marker) => { if (!source[key].includes(marker)) problems.push(`${key}: missing ${marker}`); };
  const forbid = (key, marker) => { if (source[key].includes(marker)) problems.push(`${key}: forbidden ${marker}`); };
  const manifest = source.manifest.split("[dev-dependencies]")[0];
  if (!manifest.includes("dep:rustok-brand-ports") || /rustok-brand\s*=|dep:rustok-brand"/.test(manifest)) problems.push("Commerce must import only public Brand ports in normal builds");
  for (const marker of ["sea-orm", "rustok-core", "rustok-brand ="]) forbid("ports",marker);
  for (const key of ["query","mutation","runtime"]) { forbid(key,"BrandService::new"); forbid(key,"rustok_brand::"); }
  for (const marker of ["BrandReferenceReadPort<Tx>","BrandCatalogReadPort","BrandCatalogWritePort","BrandDirectorySnapshot","BrandReferenceAdmission"]) need("contract",marker);
  for (const marker of ["get_brand(", "get_brand_by_slug(", "list_brands(", "validate_brand_ids(", "get_brands_batch(", "list_brands_for_category(", "storefront_directory("]) {
    need("contract",marker); need("query",marker);
  }
  for (const marker of ["selected_brand_read_port", "brand_read_mismatch", "active.tenant_id != tenant.id", "snapshot.tenant_id != tenant.id", "valid_brand_batch"]) need("query",marker);
  for (const marker of ["selected_brand_write_port","scoped_caller_idempotency_key","idempotency_key: Option<String>","valid_brand_scope","selected_brand_write"]) need("mutation",marker);
  for (const marker of ["brand_read_port: Option<BrandRead>","brand_write_port: Option<BrandWrite>","selected_brand_read_from_host", "selected_brand_write_from_host", "ctx.data_opt::<BrandRead>()", "ctx.data_opt::<BrandWrite>()"]) need("runtime",marker);
  for (const marker of ["registry.contains(\"brand\")", "let custom = read_override.is_some() || write_override.is_some()", "read_override.flatten()", "write_override.flatten()", "with_shared_value(reference)", ".with_event_bus(events, None)"]) need("host",marker);
  for (const marker of ["PortCallPolicy::write()", "Permission::PRODUCTS_MANAGE", "idempotency::admit(", "idempotency::Admission::Replay", "idempotency::fail(", "create_brand_with_receipt", "update_brand_with_receipt", "delete_brand_with_receipt"]) need("owner",marker);
  for (const marker of ["idempotency::complete(&txn, lease, &value)", "txn.rollback().await?", "txn.commit().await?", "finish_brand_transaction(txn, result, receipt).await", "self.publish_lifecycle("]) need("commands",marker);
  if (source.commands.indexOf("idempotency::complete(&txn, lease, &value)") > source.commands.indexOf("txn.commit().await?", source.commands.indexOf("async fn finish_brand_transaction"))) problems.push("receipt must complete before mutation commit");
  for (const marker of ["deserialize_optional_optional","skip_serializing_if = \"Option::is_none\"","pub logo_media_id: Option<Option<Uuid>>"]) need("dto",marker);
  return problems;
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const problems = verifyBrandBoundary(readSources());
  if (problems.length) { console.error(problems.join("\n"));process.exitCode = 1; }
  else console.log("Brand public contract boundary passed.");
}
