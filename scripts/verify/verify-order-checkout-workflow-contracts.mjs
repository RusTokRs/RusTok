#!/usr/bin/env node

import { existsSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const defaultRoot = new URL('../../', import.meta.url);
const registryPath = 'crates/modules/rustok-commerce/contracts/commerce-fba-registry.json';
const ownerPath = 'crates/modules/rustok-order/contracts/';
const workflows = [
  {
    file: 'order-checkout-compensation.json',
    id: 'order.checkout_compensation',
    port: 'CheckoutOrderCompensationPort',
    operation: 'compensate_checkout_order',
    profile: 'checkout_compensation_orchestration',
  },
  {
    file: 'order-checkout-payment-settlement.json',
    id: 'order.checkout_payment_settlement',
    port: 'CheckoutOrderPaymentSettlementPort',
    operation: 'settle_checkout_payment',
    profile: 'checkout_payment_settlement',
  },
];

export function verifyOrderCheckoutWorkflowContracts({ root = defaultRoot } = {}) {
  const readJson = (path) => JSON.parse(readFileSync(new URL(path, root), 'utf8'));
  const registry = readJson(registryPath);
  if (!Array.isArray(registry.workflow_contracts)) throw new Error('Commerce checkout workflow registry is missing');
  for (const { file, id, port, operation, profile } of workflows) {
    const path = ownerPath + file;
    const contract = readJson(path);
    if (contract.contract_id !== id || Object.hasOwn(contract, 'contract_version') ||
        contract.owner !== 'order' || contract.consumer !== 'commerce' ||
        contract.port !== port || contract.operation !== operation) {
      throw new Error(`${id}: Order owner contract identity drift`);
    }
    const retiredPath = path.replace(/\.json$/, '-v1.json');
    if (existsSync(new URL(retiredPath, root))) {
      throw new Error(`${id}: versioned owner file must not remain`);
    }
    const references = registry.workflow_contracts.filter((entry) =>
      entry.port === port || entry.contract_id === id || entry.contract === path ||
      entry.contract === retiredPath ||
      (entry.owner === 'order' && entry.profile === profile));
    const [reference] = references;
    if (references.length !== 1 || reference.owner !== 'order' ||
        reference.contract_id !== id || Object.hasOwn(reference, 'contract_version') ||
        reference.contract !== path || reference.port !== port ||
        reference.operation !== operation || reference.profile !== profile) {
      throw new Error(`${id}: Commerce must bind exactly one current Order workflow contract`);
    }
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    verifyOrderCheckoutWorkflowContracts();
    console.log('Order checkout compensation and payment settlement contract identities verified');
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
