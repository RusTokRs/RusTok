import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

import {
  FbaRegistryValidationError,
  FBA_PROVIDER_REGISTRY_SCHEMA_PATH,
  validateProviderRegistryBaseline,
} from './fba-registry-validation.mjs';

const registryPath = 'crates/modules/rustok-rbac/contracts/rbac-fba-registry.json';
const registry = () => JSON.parse(readFileSync(registryPath, 'utf8'));
const expected = {
  expectedModule: 'rbac',
  expectedContractId: 'rbac.permission_decision',
  allowedStatuses: ['in_progress', 'boundary_ready'],
};

test('accepts the RBAC provider registry against the current shared schema', () => {
  assert.equal(
    FBA_PROVIDER_REGISTRY_SCHEMA_PATH,
    'crates/libs/rustok-fba/contracts/provider-registry.schema.json',
  );
  assert.doesNotThrow(() => validateProviderRegistryBaseline({ registry: registry(), ...expected }));
});

test('accepts only the current Workflow identity against the same schema', () => {
  const workflow = JSON.parse(readFileSync('crates/modules/rustok-workflow/contracts/workflow-fba-registry.json', 'utf8'));
  const validate = () => validateProviderRegistryBaseline({
    ...expected,
    expectedModule: 'workflow',
    expectedContractId: 'workflow.read_projection',
    registry: workflow,
  });
  assert.doesNotThrow(validate);
  workflow.contract_version = `${workflow.contract_id}.v1`;
  assert.throws(validate, (error) => error.message.includes('$.contract_version: property is not allowed'));
});

for (const [module, contractId] of [
  ['region', 'region.read_projection'],
  ['outbox', 'outbox.relay_control'],
]) {
  test(`accepts only the current ${module} registry identity`, () => {
    const entry = JSON.parse(readFileSync(`crates/modules/rustok-${module}/contracts/${module}-fba-registry.json`, 'utf8'));
    const validate = () => validateProviderRegistryBaseline({
      ...expected,
      expectedModule: module,
      expectedContractId: contractId,
      registry: entry,
    });
    assert.doesNotThrow(validate);

    entry.contract_version = `${contractId}.v1`;
    assert.throws(validate, /contract_version: property is not allowed/);

    delete entry.contract_version;
    entry.contract_id = `${contractId}.v1`;
    assert.throws(validate, /contract_id: expected/);
  });
}

test('requires the current identity and rejects a version alias even alongside it', () => {
  const invalid = registry();
  invalid.contract_version = `${invalid.contract_id}.v1`;
  const validate = () => validateProviderRegistryBaseline({ registry: invalid, ...expected });
  assert.throws(validate, (error) => error.message.includes('$.contract_version: property is not allowed'));

  delete invalid.contract_id;
  assert.throws(validate, /missing required property contract_id/);

  invalid.contract_id = `${expected.expectedContractId}.v1`;
  delete invalid.contract_version;
  assert.throws(validate, (error) => error.message.includes('$.contract_id: expected rbac.permission_decision'));
});

test('rejects a provider registry without canonical port context metadata', () => {
  const invalid = registry();
  delete invalid.ports[0].context;

  assert.throws(
    () => validateProviderRegistryBaseline({ registry: invalid, ...expected }),
    (error) =>
      error instanceof FbaRegistryValidationError
      && error.message.includes('$.ports[0]: missing required property context'),
  );
});

test('rejects duplicate provider operations', () => {
  const invalid = registry();
  invalid.ports[0].operations.push('check_permissions');

  assert.throws(
    () => validateProviderRegistryBaseline({ registry: invalid, ...expected }),
    (error) => error instanceof FbaRegistryValidationError && error.message.includes('$.ports[0].operations: values must be unique'),
  );
});

test('rejects contract-test operations that are absent from every provider port', () => {
  const invalid = registry();
  invalid.contract_tests.cases[0].operation = 'resolve_everything';

  assert.throws(
    () => validateProviderRegistryBaseline({ registry: invalid, ...expected }),
    (error) => error instanceof FbaRegistryValidationError && error.message.includes('rbac.resolve_everything is not declared by a provider port'),
  );
});
