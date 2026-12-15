#!/usr/bin/env node

import { fileURLToPath } from 'node:url';
import { verifyCheckoutWorkflowIdentities } from './lib/checkout-workflow-identities.mjs';

const defaultRoot = new URL('../../', import.meta.url);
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
  verifyCheckoutWorkflowIdentities({ root, owner: 'order', workflows });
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
