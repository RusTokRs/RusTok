#!/usr/bin/env node
// Derives the `rustok-server` cargo feature set that compiles exactly the modules a `modules.toml`
// manifest declares, and checks the default feature list against it.
//
// `modules.toml` is the canonical source of module composition. The server validates the manifest
// against the *compiled* registry at startup (`validate_registry_vs_manifest`): a module whose
// package declares a `[crate] entry_type` must be in the registry, and a registry entry the
// manifest does not declare is rejected. So the default feature list has to cover exactly the
// modules the repository's own manifest declares. When it did not, `cargo build -p rustok-server`
// produced a binary that exited during startup with `MissingInRegistry`, which is what made every
// step of the "Rust-hosted Browser Smoke" job after its build unreachable.
//
// Usage:
//   node scripts/ci/modules-manifest-features.mjs --print      # feature list, for CI
//   node scripts/ci/modules-manifest-features.mjs --check      # compare with the Cargo.toml default
//   node scripts/ci/modules-manifest-features.mjs --print --manifest <path>
//
// Exit code: 0 when the check passes (or for --print), 1 when the default list and the manifest
// disagree, 2 on a usage or read error.

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const read = (relativePath) => readFileSync(path.join(repoRoot, relativePath), 'utf8');

/// The `[modules]` table of a manifest, as `slug -> inline table body`.
///
/// The table is one `key = { ... }` per line; anything else is a comment or a section header.
/// Parsing it here rather than with a TOML library keeps this script dependency-free, which is
/// what lets CI run it before any install step.
export function manifestModules(source) {
  const lines = source.split(/\r?\n/);
  const start = lines.findIndex((line) => line.trim() === '[modules]');
  if (start < 0) throw new Error('manifest has no [modules] table');
  const modules = new Map();
  for (const line of lines.slice(start + 1)) {
    const trimmed = stripComment(line).trim();
    if (trimmed.startsWith('[')) break;
    if (!trimmed) continue;
    const match = /^([A-Za-z0-9_-]+)\s*=\s*\{(.*)\}\s*$/.exec(trimmed);
    if (!match) throw new Error(`expected an inline module entry: ${trimmed}`);
    if (modules.has(match[1])) throw new Error(`duplicate module entry: ${match[1]}`);
    modules.set(match[1], match[2]);
  }
  return modules;
}

// Only the repository's documented single-line module tables and Cargo feature arrays
// are consumed here. Preserve strings while stripping comments and skipping list values.
const stripComment = (line) =>
  line.replace(/"(?:\\.|[^"\\])*"|'[^']*'|#.*$/g, (token) =>
    token.startsWith('#') ? '' : token,
  );

function inlineFields(body) {
  const fields = new Map();
  const entries = /(?:^|,)\s*([A-Za-z0-9_-]+)\s*=\s*("(?:\\.|[^"\\])*"|'[^']*'|\[(?:"(?:\\.|[^"\\])*"|'[^']*'|[^\]"'])*\]|[^,\s]+)/g;
  for (const [, name, value] of body.matchAll(entries)) fields.set(name, value);
  return fields;
}

const unquote = (value) => value.replace(/^(['"])(.*)\1$/, '$2');
const featureName = (slug) => `mod-${slug}`;

/// The declared package, not a directory guessed from the slug, owns its registry entry.
function packageHasEntryType(packagePath) {
  const source = readFileSync(path.resolve(repoRoot, packagePath, 'rustok-module.toml'), 'utf8');
  const lines = source.split(/\r?\n/).map((line) => stripComment(line).trim());
  const start = lines.indexOf('[crate]');
  if (start < 0) return false;
  for (const line of lines.slice(start + 1)) {
    if (line.startsWith('[')) break;
    if (/^entry_type\s*=\s*(?:"[^"]+"|'[^']+')$/.test(line)) return true;
  }
  return false;
}

/// Every slug the manifest declares, whatever its runtime mode.
///
/// The registry contract is about the manifest map, so a `mod-*` feature that compiles a declared
/// module — an extension included — is consistent rather than unexpected.
export function manifestSlugs(source) {
  return new Set(manifestModules(source).keys());
}

/// Features required by workspace packages with a static registry entry.
export function requiredFeatures(manifestSource, serverFeatureNames) {
  const required = new Set();
  const missingFeature = [];
  const packageErrors = [];
  for (const [slug, body] of manifestModules(manifestSource)) {
    const fields = inlineFields(body);
    if (unquote(fields.get('source') ?? '"path"') !== 'path') continue;
    const packagePath = unquote(fields.get('path') ?? '');
    if (!packagePath) {
      packageErrors.push({ slug, reason: 'path source has no package path' });
      continue;
    }
    let hasEntryType;
    try {
      hasEntryType = packageHasEntryType(packagePath);
    } catch (error) {
      packageErrors.push({ slug, reason: error.message });
      continue;
    }
    // Required kernel modules register unconditionally; extensions have their own seam.
    if (!hasEntryType || fields.get('required') === 'true'
        || unquote(fields.get('runtime') ?? '') === 'extension') continue;
    const feature = featureName(slug);
    if (serverFeatureNames.has(feature)) required.add(feature);
    else missingFeature.push(slug);
  }
  return { required, missingFeature, packageErrors };
}

/// Parse the package-local Cargo feature arrays used by host boundary checks.
export function cargoFeatureGraph(source) {
  const lines = source.split(/\r?\n/).map(stripComment);
  const start = lines.findIndex((line) => line.trim() === '[features]');
  if (start < 0) throw new Error('Cargo.toml has no [features] table');
  const featureLines = [];
  for (const line of lines.slice(start + 1)) {
    if (/^\s*\[\[?[A-Za-z0-9_.'"-]+\]\]?\s*$/.test(line)) break;
    featureLines.push(line);
  }
  const graph = new Map();
  for (const [, name, body] of featureLines.join('\n').matchAll(/^([A-Za-z0-9_-]+)\s*=\s*\[([^\]]*)\]/gm)) {
    graph.set(name, [...body.matchAll(/"([^"]+)"|'([^']+)'/g)].map((match) => match[1] ?? match[2]));
  }
  return graph;
}

/// Follow package-local aliases the same way Cargo reaches the effective roots.
/// Dependency features (including weak edges) are not aliases in this package.
export function serverFeatures(source) {
  const graph = cargoFeatureGraph(source);
  if (!graph.has('default')) throw new Error('apps/server/Cargo.toml has no default feature list');
  const effective = new Set();
  const pending = [...graph.get('default')];
  while (pending.length) {
    const feature = pending.pop();
    if (effective.has(feature)) continue;
    if (!graph.has(feature)) {
      if (feature.startsWith('mod-')) throw new Error(`unknown local module feature: ${feature}`);
      continue;
    }
    effective.add(feature);
    pending.push(...graph.get(feature));
  }
  return { declared: new Set(graph.keys()), effective };
}

export function compare(manifestSource, serverSource) {
  const { declared, effective } = serverFeatures(serverSource);
  const { required, missingFeature, packageErrors } = requiredFeatures(manifestSource, declared);
  const slugs = manifestSlugs(manifestSource);
  return {
    required,
    missingFeature,
    packageErrors,
    missingFromDefault: [...required].filter((feature) => !effective.has(feature)).sort(),
    absentFromManifest: [...effective]
      .filter((feature) => feature.startsWith('mod-'))
      .map((feature) => feature.slice('mod-'.length))
      .filter((slug) => !slugs.has(slug))
      .sort(),
  };
}

function parseArgs(argv) {
  const usage = (message) => {
    if (message) console.error(message);
    console.error(
      'usage: node scripts/ci/modules-manifest-features.mjs [--print|--check] [--manifest <path>]',
    );
    process.exit(2);
  };
  let mode = null;
  let manifest = path.join(repoRoot, 'modules.toml');
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === '--print' || argument === '--check') {
      if (mode) usage('choose one of --print and --check');
      mode = argument.slice(2);
    } else if (argument === '--manifest') {
      const value = argv[(index += 1)];
      if (!value) usage('--manifest requires a path');
      manifest = path.isAbsolute(value) ? value : path.join(repoRoot, value);
    } else if (argument === '--help' || argument === '-h') {
      usage();
    } else {
      usage(`unknown argument: ${argument}`);
    }
  }
  if (!mode) usage('choose one of --print and --check');
  return { mode, manifest };
}

function main() {
  const { mode, manifest: manifestPath } = parseArgs(process.argv.slice(2));
  let manifestSource;
  try {
    manifestSource = readFileSync(manifestPath, 'utf8');
  } catch (error) {
    console.error(`cannot read ${manifestPath}: ${error.message}`);
    process.exit(2);
  }
  let result;
  try {
    result = compare(manifestSource, read('apps/server/Cargo.toml'));
  } catch (error) {
    console.error(`[modules-manifest-features] ${error.message}`);
    process.exit(2);
  }
  if (result.packageErrors.length) {
    for (const { slug, reason } of result.packageErrors) {
      console.error(`[modules-manifest-features] ${slug}: ${reason}`);
    }
    process.exit(2);
  }

  if (mode === 'print') {
    // A stable order keeps CI logs and cache keys identical between runs.
    console.log(
      [...result.required].sort().join(',') +
        (result.missingFeature.length
          ? `\n# manifest modules without a declared feature: ${result.missingFeature.join(', ')}`
          : ''),
    );
    process.exit(0);
  }

  const failures = [];
  for (const slug of result.missingFeature) {
    failures.push(
      `manifest module \`${slug}\` declares a runtime entry but apps/server has no ` +
        `\`${featureName(slug)}\` feature; the binary cannot include it`,
    );
  }
  for (const feature of result.missingFromDefault) {
    failures.push(
      `\`${feature}\` is required by modules.toml and is not in the apps/server default feature ` +
        'list; `cargo build -p rustok-server` produces a binary that fails ' +
        '`validate_registry_vs_manifest` at startup',
    );
  }
  for (const slug of result.absentFromManifest) {
    failures.push(
      `\`${featureName(slug)}\` is in the apps/server default feature list and modules.toml does ` +
        'not declare the module; startup validation rejects it as `UnexpectedInRegistry`',
    );
  }
  if (failures.length) {
    console.error('[modules-manifest-features] FAIL');
    failures.forEach((failure) => console.error(`- ${failure}`));
    process.exit(1);
  }
  console.log(
    `[modules-manifest-features] PASS manifest_modules=${result.required.size} ` +
      'default_features_match=true',
  );
}

// Run only as a script: the tests import this module, and a test runner's `argv` is not its CLI.
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
