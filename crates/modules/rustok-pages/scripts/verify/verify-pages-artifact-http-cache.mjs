#!/usr/bin/env node

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";

const pages = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const read = (relative) => readFileSync(path.join(pages, relative), "utf8");
const controller = read("src/controllers/mod.rs");
const test = read("tests/artifact_http_cache_sqlite.rs");
const route = controller.slice(controller.indexOf("pub async fn get_page_artifact("));
const ownerRead = route.indexOf("load_public_bound_artifact_with_fallback(");
const conditional = route.indexOf("header::IF_NONE_MATCH");

if (ownerRead < 0 || conditional <= ownerRead || !controller.includes('"public, no-cache"')) {
  throw new Error("REST artifact revalidation must follow the Pages owner read");
}

for (const marker of [
  "artifact_http_revalidates_current_visibility_before_returning_a_304",
  "StatusCode::NOT_MODIFIED",
  "page_channel_visibility::ActiveModel",
  "assert_eq!(hidden.status(), StatusCode::NOT_FOUND)",
  "assert_eq!(removed.status(), StatusCode::NOT_FOUND)",
]) {
  if (!test.includes(marker)) throw new Error(`Artifact HTTP fixture missing ${marker}`);
}

console.log("[verify-pages-artifact-http-cache] PASS source_ready=true");
