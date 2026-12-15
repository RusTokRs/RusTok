import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, sep } from 'node:path';
import { pathToFileURL } from 'node:url';
import test from 'node:test';

import { verifyOrderCheckoutWorkflowContracts } from './verify-order-checkout-workflow-contracts.mjs';

const repository = new URL('../../', import.meta.url);
const registryPath = 'crates/modules/rustok-commerce/contracts/commerce-fba-registry.json';
const ownerPath = 'crates/modules/rustok-order/contracts/';
const compensationPath = ownerPath + 'order-checkout-compensation.json';
const settlementPath = ownerPath + 'order-checkout-payment-settlement.json';

function withFixture(mutate, check) {
  const rootPath = mkdtempSync(join(tmpdir(), 'rustok-order-workflow-id-'));
  const read = (file) => JSON.parse(readFileSync(new URL(file, repository), 'utf8'));
  const write = (file, data) => {
    const target = join(rootPath, file);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, JSON.stringify(data));
  };
  try {
    const registry = read(registryPath);
    const compensation = read(compensationPath);
    const settlement = read(settlementPath);
    const compensationBinding = registry.workflow_contracts.find((entry) => entry.port === compensation.port);
    const settlementBinding = registry.workflow_contracts.find((entry) => entry.port === settlement.port);
    mutate({ registry, compensation, settlement, compensationBinding, settlementBinding, write });
    write(registryPath, registry);
    write(compensationPath, compensation);
    write(settlementPath, settlement);
    check(() => verifyOrderCheckoutWorkflowContracts({ root: pathToFileURL(rootPath + sep) }));
  } finally {
    rmSync(rootPath, { recursive: true, force: true });
  }
}

test('Order checkout links separate current compensation and settlement contracts', () => {
  withFixture(() => {}, (verify) => assert.doesNotThrow(verify));
});

for (const [label, mutate, message] of [
  ['versioned compensation ID', ({ compensation }) => { compensation.contract_id += '.v1'; },
    /checkout_compensation: Order owner contract identity drift/],
  ['duplicate settlement version field', ({ settlementBinding }) => { settlementBinding.contract_version = settlementBinding.contract_id; },
    /checkout_payment_settlement: Commerce must bind exactly one current Order workflow contract/],
  ['versioned settlement path', ({ settlementBinding }) => { settlementBinding.contract = settlementPath.replace(/\.json$/, '-v1.json'); },
    /checkout_payment_settlement: Commerce must bind exactly one current Order workflow contract/],
  ['duplicate compensation binding', ({ registry, compensationBinding }) => { registry.workflow_contracts.push({ ...compensationBinding }); },
    /checkout_compensation: Commerce must bind exactly one current Order workflow contract/],
  ['incorrect settlement operation', ({ settlementBinding }) => { settlementBinding.operation = 'compensate_checkout_order'; },
    /checkout_payment_settlement: Commerce must bind exactly one current Order workflow contract/],
  ['old settlement file alias', ({ write, settlement }) => { write(settlementPath.replace(/\.json$/, '-v1.json'), settlement); },
    /checkout_payment_settlement: versioned owner file must not remain/],
]) {
  test(`Order checkout rejects ${label}`, () => {
    withFixture(mutate, (verify) => assert.throws(verify, message));
  });
}
