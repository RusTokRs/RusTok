#!/usr/bin/env node

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";

const pages = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (relative) => readFileSync(path.join(pages, relative), "utf8");
const native = read("storefront/src/transport/native_server_adapter.rs");
const fixture = read("storefront/tests/native_storefront_server_fn_sqlite.rs");

const selectedPage = native.indexOf("get_public_by_slug_with_locale_fallback(");
const artifact = native.indexOf("load_public_bound_artifact_with_fallback(");
const directory = native.indexOf("list_public_visible_with_locale_fallback(");
if (selectedPage < 0 || artifact <= selectedPage || directory <= artifact
  || native.includes("storefront_pages_cache_key(")
  || native.includes("generation_snapshot(")) {
  throw new Error("Native Pages must resolve the selected page, its artifact and the live directory");
}

for (const marker of [
  "native_storefront_reuses_bound_artifacts_and_sees_republication_without_events",
  'assert!(second.contains("source-v2"))',
  "assert_ne!(second_key, first_key)",
  "assert_eq!(read_failure_cache.generation_reads, 0)",
]) {
  if (!fixture.includes(marker)) throw new Error(`Native Pages fixture missing ${marker}`);
}

console.log("[verify-pages-native-storefront-cache] PASS source_ready=true");
