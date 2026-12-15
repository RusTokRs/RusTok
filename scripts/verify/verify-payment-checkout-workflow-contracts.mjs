#!/usr/bin/env node

import { fileURLToPath } from 'node:url';
import { verifyCheckoutWorkflowIdentities } from './lib/checkout-workflow-identities.mjs';

const defaultRoot = new URL('../../', import.meta.url);
const workflows = [
  {
    file: 'payment-checkout-compensation.json',
    id: 'payment.checkout_compensation',
    port: 'CheckoutPaymentCompensationPort',
    operation: 'compensate_checkout_payment',
    profile: 'checkout_compensation_orchestration',
  },
  {
    file: 'payment-checkout-execution.json',
    id: 'payment.checkout_execution',
    port: 'CheckoutPaymentExecutionPort',
    operations: [
      'prepare_checkout_collection',
      'authorize_checkout_collection',
      'capture_checkout_collection',
      'read_checkout_collection',
    ],
    profile: 'checkout_payment_execution',
  },
];

export function verifyPaymentCheckoutWorkflowContracts({ root = defaultRoot } = {}) {
  verifyCheckoutWorkflowIdentities({ root, owner: 'payment', workflows });
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    verifyPaymentCheckoutWorkflowContracts();
    console.log('Payment checkout execution and compensation contract identities verified');
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
