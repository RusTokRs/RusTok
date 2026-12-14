import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import {
  matchesMediaDependency, mediaFbaRegistryPath, mediaReadContractId, mediaWriteContractId,
} from './media-fba-contract.mjs';

const read = (path) => JSON.parse(readFileSync(path, 'utf8'));
const provider = read(mediaFbaRegistryPath);
for (const module of ['seo', 'ai-media', 'product']) {
  const registry = module === 'product' ? 'product-media-consumer' : `${module}-fba`;
  const dependencies = read(`crates/modules/rustok-${module}/contracts/${registry}-registry.json`).provider_dependencies;
  const ids = module === 'product' ? [mediaReadContractId, mediaWriteContractId] : [mediaReadContractId];

  test(`${module} requests exactly its current Media capabilities`, () => {
    assert.equal(dependencies.length, ids.length);
    for (const id of ids) {
      const dependency = dependencies.find((entry) => entry.contract_id === id);
      assert.ok(matchesMediaDependency(provider, dependency, id));
      assert.ok(!matchesMediaDependency(provider, { ...dependency, contract_version: `${id}.v1` }, id));
      assert.ok(!matchesMediaDependency(provider, { ...dependency, operations: ['unpublished_operation'] }, id));
      const wrongPort = id === mediaReadContractId ? 'MediaAssetWritePort' : 'MediaAssetReadPort';
      assert.ok(!matchesMediaDependency(provider, { ...dependency, port: wrongPort }, id));

      const staleProvider = structuredClone(provider);
      if (id === mediaReadContractId) staleProvider.contract_id = `${id}.v1`;
      else staleProvider.ports.find((entry) => entry.name === dependency.port).contract_id = `${id}.v1`;
      assert.ok(!matchesMediaDependency(staleProvider, { ...dependency, contract_id: `${id}.v1` }, id));
    }
  });
}
