#!/usr/bin/env node

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const failures = [];

function walk(directory) {
  const result = [];
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const current = path.join(directory, entry.name);
    if (entry.isDirectory()) result.push(...walk(current));
    else if (entry.isFile() && entry.name === 'Cargo.toml') result.push(current);
  }
  return result;
}

const uiManifests = walk(path.join(root, 'crates')).filter((manifest) =>
  /[\\/](admin|storefront)[\\/]Cargo\.toml$/.test(manifest),
);

for (const manifest of uiManifests) {
  const relative = path.relative(root, manifest).replace(/\\/g, '/');
  const source = fs.readFileSync(manifest, 'utf8');
  for (const clientFeature of ['default', 'hydrate', 'csr']) {
    const features = source.match(new RegExp(`^${clientFeature}\\s*=\\s*\\[([^\\]]*)\\]`, 'm'))?.[1] ?? '';
    if (/"(?:dep:)?(?:rustok-core|rustok-blog|rustok-pages)(?:\/[^"]+)?"\s*(?:,|$)/m.test(features)) {
      failures.push(`${relative}: ${clientFeature} feature enables a backend runtime crate`);
    }
  }

  for (const dependency of ['rustok-core', 'rustok-blog', 'rustok-pages']) {
    const line = source.match(new RegExp(`^${dependency}\\s*=.*$`, 'm'))?.[0];
    if (line && !/optional\s*=\s*true/.test(line)) {
      failures.push(`${relative}: ${dependency} must be optional and SSR-only`);
    }
  }
}

// An optional server event bus is allowed in native adapters. Locale matching
// in the framework-neutral storefront core must not import the backend crate.
for (const module of ['product', 'pricing']) {
  const src = path.join(root, 'crates', 'modules', `rustok-${module}`, 'storefront', 'src');
  const core = path.join(src, 'core');
  const coreSources = [path.join(src, 'core.rs')].filter((file) => fs.existsSync(file));
  function addCoreSources(directory) {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const fullPath = path.join(directory, entry.name);
      if (entry.isDirectory()) addCoreSources(fullPath);
      else if (entry.isFile() && entry.name.endsWith('.rs')) coreSources.push(fullPath);
    }
  }
  if (fs.existsSync(core)) addCoreSources(core);
  for (const file of coreSources) {
    if (/\brustok_core\s*::/.test(fs.readFileSync(file, 'utf8'))) {
      failures.push(`${path.relative(root, file)}: storefront core must not use rustok-core`);
    }
  }
}

if (failures.length > 0) {
  console.error('UI client dependency boundary failed:');
  for (const failure of failures) console.error(`x ${failure}`);
  process.exit(1);
}

console.log(`UI client dependency boundary passed for ${uiManifests.length} UI packages`);
