#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const observer = "scripts/verify/verify-event-dlq-duplicate-alert-server-observer.mjs";
const runtime = "scripts/verify/verify-iggy-dlq-duplicate-alert-runtime.mjs";
const inspection = "scripts/verify/verify-iggy-dlq-duplicate-inspection.mjs";
const scripts = [observer, runtime, inspection];
const connector = "crates/modules/rustok-iggy-connector/src";
const events = "crates/modules/rustok-events-module/src/event_dlq_duplicate_alert_observer.rs";

// Copy the literal source inputs of the three scripts into an isolated fixture.
// Baseline execution ensures every input is present before a mutation is tested.
function fixture() {
  const root = mkdtempSync(join(tmpdir(), "dlq-observer-guard-"));
  const files = new Set(scripts);
  for (const script of scripts) {
    const source = readFileSync(resolve(repo, script), "utf8");
    for (const [, path] of source.matchAll(/["']((?:crates|apps|scripts)\/[^"'\n]+)["']/g)) {
      const absolute = resolve(repo, path);
      if (existsSync(absolute) && statSync(absolute).isFile()) files.add(path);
    }
  }
  for (const path of files) {
    const target = resolve(root, path);
    mkdirSync(dirname(target), { recursive: true });
    copyFileSync(resolve(repo, path), target);
  }
  return root;
}

function run(root, script) {
  return spawnSync(process.execPath, [resolve(root, script)], { encoding: "utf8" });
}

test("current observer, runtime and inspection source contracts pass", () => {
  const root = fixture();
  try {
    for (const script of scripts) {
      const result = run(root, script);
      assert.equal(result.status, 0, result.stderr);
    }
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

for (const [label, script, path, before, after, fragment] of [
  ["bundled session bypasses loopback validation", observer, connector + "/session.rs",
    "BundledConnector::bundled_address(config)?", "skip_validation(config)?",
    "must validate bundled loopback/port"],
  ["bundled session accepts mismatched port", observer, connector + "/lib.rs",
    "port != config.bundled.tcp_port", "port == config.bundled.tcp_port",
    "connector owns bundled address validation"],
  ["inactive observer stops using the admitted config resolver", observer, events,
    "let Some(iggy_config) = config()", "let Some(iggy_config) = bad_config()",
    "before resolving the shared observer configuration"],
  ["observer no longer clears stale evaluation on shutdown", runtime, events,
    "publisher.mark_unavailable()", "publisher.mark_available()",
    "must clear stale runtime evaluation after stopping"],
  ["inspection switches from manual commit", inspection, connector + "/session.rs",
    "commit: CommitPolicy::Manual", "commit: CommitPolicy::Auto",
    "non-committing poll"],
  ["fixed scanner gains a publishing path", observer,
    "crates/modules/rustok-iggy/src/dlq_duplicate_external_scan.rs",
    "summarize_dlq_duplicates(observations)", "session.publish_to_partition(observations)",
    "observer and scanner sources"],
]) {
  test(label, () => {
    const root = fixture();
    try {
      const target = resolve(root, path);
      const original = readFileSync(target, "utf8");
      const changed = original.replace(before, after);
      assert.notEqual(changed, original, "negative fixture must change the source");
      writeFileSync(target, changed);
      const result = run(root, script);
      assert.equal(result.status, 1, result.stderr);
      assert.ok(result.stderr.includes(fragment), result.stderr);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });
}
