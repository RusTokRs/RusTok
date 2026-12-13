#!/usr/bin/env node

import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = process.env.RUSTOK_VERIFY_REPO_ROOT
  ? path.resolve(process.env.RUSTOK_VERIFY_REPO_ROOT)
  : path.resolve(scriptDir, '../..');
const failures = [];

function repoPath(relativePath) {
  return path.join(repoRoot, relativePath);
}

function readRepo(relativePath) {
  return readFileSync(repoPath(relativePath), 'utf8');
}

function readJson(relativePath) {
  return JSON.parse(readRepo(relativePath));
}

function fail(message) {
  failures.push(message);
}

function assertExists(relativePath) {
  if (!existsSync(repoPath(relativePath))) fail(`${relativePath}: missing required file`);
}

function assertContains(text, marker, label) {
  if (!text.includes(marker)) fail(`${label}: missing ${marker}`);
}

function assertNotContains(text, marker, label) {
  if (text.includes(marker)) fail(`${label}: forbidden ${marker}`);
}

const evidencePath = 'crates/modules/rustok-blog/contracts/evidence/blog-ai-richtext-boundary.json';
const planPath = 'crates/modules/rustok-blog/docs/implementation-plan.md';
const registryPath = 'crates/modules/rustok-blog/contracts/blog-fba-registry.json';
const selfTestPath = 'scripts/verify/verify-blog-ai-richtext-boundary.test.mjs';
const packagePath = 'package.json';

for (const requiredPath of [
  evidencePath,
  planPath,
  registryPath,
  selfTestPath,
  packagePath,
]) {
  assertExists(requiredPath);
}

const evidence = readJson(evidencePath);
if (
  evidence.schema_version !== 2 ||
  evidence.module !== 'blog' ||
  evidence.surface !== 'ai_blog_draft_richtext_boundary' ||
  evidence.status !== 'source_contract'
) {
  fail('evidence identity drift');
}
if (
  evidence.guardrail !== 'scripts/verify/verify-blog-ai-richtext-boundary.mjs' ||
  evidence.guardrail_test !== selfTestPath
) {
  fail('evidence guardrail path drift');
}

const ai = 'crates/modules/rustok-ai';
const blog = 'crates/modules/rustok-blog';
const distribution = 'crates/modules/rustok-distribution';
const expectedSources = {
  ai_handler: `${ai}/src/direct.rs`,
  distribution_binding: `${distribution}/src/ai_blog.rs`,
  blog_editorial_port: `${blog}/src/ports/editorial_draft.rs`,
  blog_writer: `${blog}/src/services/post/commands/editorial.rs`,
  blog_guards: `${blog}/src/services/post/commands.rs`,
};
for (const [key, sourcePath] of Object.entries(expectedSources)) {
  const descriptor = evidence.sources?.[key];
  if (descriptor?.path !== sourcePath) fail(`evidence ${key} path drift`);
  if (!existsSync(repoPath(sourcePath))) {
    assertExists(sourcePath);
    continue;
  }
  const source = readRepo(sourcePath).split('#[cfg(test)]', 1)[0];
  for (const marker of descriptor?.required_markers ?? []) {
    assertContains(source, marker, sourcePath);
  }
  for (const marker of descriptor?.forbidden_markers ?? []) {
    assertNotContains(source, marker, sourcePath);
  }
}
if (evidence.runtime_test !== `${distribution}/src/ai_blog_tests.rs`) fail('runtime test path drift');
assertExists(`${distribution}/src/ai_blog_tests.rs`);
if (existsSync(repoPath(`${ai}/src/rustok_blog.rs`))) fail('obsolete AI Blog owner shim');
assertNotContains(readRepo(`${ai}/Cargo.toml`), 'rustok-blog', 'AI dependency manifest');
assertNotContains(readRepo(`${blog}/Cargo.toml`), 'rustok-ai', 'Blog dependency manifest');
assertNotContains(
  readRepo('crates/modules/rustok-distribution/Cargo.toml'),
  'rustok-ai?/mod-blog',
  'distribution dependency manifest',
);

const packageJson = readJson(packagePath);
if (
  packageJson.scripts?.['verify:blog:ai-richtext-boundary'] !==
  'node scripts/verify/verify-blog-ai-richtext-boundary.mjs'
) {
  fail('package verifier command drift');
}
if (
  packageJson.scripts?.['test:verify:blog:ai-richtext-boundary'] !==
  `node ${selfTestPath}`
) {
  fail('package self-test command drift');
}
if (
  !packageJson.scripts?.['verify:blog:fba']?.includes(
    'verify:blog:ai-richtext-boundary',
  )
) {
  fail('Blog FBA aggregate does not include AI richtext boundary verifier');
}
if (
  !packageJson.scripts?.['test:verify:blog:fba']?.includes(
    'test:verify:blog:ai-richtext-boundary',
  )
) {
  fail('Blog FBA self-test aggregate does not include AI richtext boundary fixture');
}

const registry = readJson(registryPath);
const gate = registry.verification_chain?.source_gates?.ai_richtext_boundary;
if (
  registry.schema_version !== 16 ||
  gate?.package_script !== 'verify:blog:ai-richtext-boundary' ||
  gate?.test_package_script !== 'test:verify:blog:ai-richtext-boundary' ||
  gate?.verifier !== 'scripts/verify/verify-blog-ai-richtext-boundary.mjs' ||
  gate?.self_test !== selfTestPath ||
  gate?.evidence !== evidencePath
) {
  fail('Blog FBA registry AI richtext source-gate drift');
}

const plan = readRepo(planPath);
for (const marker of [
  evidencePath,
  'scripts/verify/verify-blog-ai-richtext-boundary.mjs',
  'scripts/verify/verify-blog-ai-richtext-boundary.test.mjs',
  'AI Blog draft binding',
  '35.',
]) {
  assertContains(plan, marker, `${planPath}: audited AI richtext plan`);
}
if (failures.length > 0) {
  console.error('Blog AI richtext boundary verification failed:');
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log(
  '[verify-blog-ai-richtext-boundary] AI Blog drafts retain a canonical owner-only richtext boundary',
);
