import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, sep } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

import { verifyPaymentCheckoutWorkflowContracts } from './verify-payment-checkout-workflow-contracts.mjs';

const repository = new URL('../../', import.meta.url);
const registryPath = 'crates/modules/rustok-commerce/contracts/commerce-fba-registry.json';
const ownerPath = 'crates/modules/rustok-payment/contracts/';
const compensationPath = ownerPath + 'payment-checkout-compensation.json';
const executionPath = ownerPath + 'payment-checkout-execution.json';

function withFixture(mutate, check) {
  const rootPath = mkdtempSync(join(tmpdir(), 'rustok-payment-workflow-id-'));
  const read = (file) => JSON.parse(readFileSync(new URL(file, repository), 'utf8'));
  const write = (file, data) => {
    const target = join(rootPath, file);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, JSON.stringify(data));
  };
  try {
    const registry = read(registryPath);
    const compensation = read(compensationPath);
    const execution = read(executionPath);
    const compensationBinding = registry.workflow_contracts.find((entry) => entry.port === compensation.port);
    const executionBinding = registry.workflow_contracts.find((entry) => entry.port === execution.port);
    mutate({ registry, compensation, execution, compensationBinding, executionBinding, write });
    write(registryPath, registry);
    write(compensationPath, compensation);
    write(executionPath, execution);
    check(() => verifyPaymentCheckoutWorkflowContracts({ root: pathToFileURL(rootPath + sep) }));
  } finally {
    rmSync(rootPath, { recursive: true, force: true });
  }
}

test('Payment checkout links separate current compensation and execution contracts', () => {
  withFixture(() => {}, (verify) => assert.doesNotThrow(verify));
});

for (const [label, mutate, message] of [
  ['versioned compensation ID', ({ compensation }) => { compensation.contract_id += '.v1'; },
    /checkout_compensation: Payment owner contract identity drift/],
  ['duplicate execution version field', ({ executionBinding }) => { executionBinding.contract_version = executionBinding.contract_id; },
    /checkout_execution: Commerce must bind exactly one current Payment workflow contract/],
  ['versioned execution path', ({ executionBinding }) => { executionBinding.contract = executionPath.replace(/\.json$/, '-v1.json'); },
    /checkout_execution: Commerce must bind exactly one current Payment workflow contract/],
  ['duplicate compensation binding', ({ registry, compensationBinding }) => { registry.workflow_contracts.push({ ...compensationBinding }); },
    /checkout_compensation: Commerce must bind exactly one current Payment workflow contract/],
  ['incorrect execution operation', ({ executionBinding }) => { executionBinding.operations.pop(); },
    /checkout_execution: Commerce must bind exactly one current Payment workflow contract/],
  ['competing singular operation', ({ executionBinding }) => { executionBinding.operation = executionBinding.operations[0]; },
    /checkout_execution: Commerce must bind exactly one current Payment workflow contract/],
  ['old execution file alias', ({ write, execution }) => { write(executionPath.replace(/\.json$/, '-v1.json'), execution); },
    /checkout_execution: versioned owner file must not remain/],
]) {
  test(`Payment checkout rejects ${label}`, () => {
    withFixture(mutate, (verify) => assert.throws(verify, message));
  });
}
