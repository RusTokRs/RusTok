#!/usr/bin/env node

import { readFileSync } from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const configuredRoot = process.env.RUSTOK_VERIFY_REPO_ROOT?.trim();
const root = configuredRoot
  ? pathToFileURL(`${path.resolve(configuredRoot)}${path.sep}`)
  : new URL('../../', import.meta.url);
const read = (relativePath) => readFileSync(new URL(relativePath, root), 'utf8');
const failures = [];

const requireText = (source, value, label) => {
  if (!source.includes(value)) failures.push(`${label}: missing ${value}`);
};
const forbidText = (source, value, label) => {
  if (source.includes(value)) failures.push(`${label}: forbidden ${value}`);
};
const requireCount = (source, value, expected, label) => {
  const count = source.split(value).length - 1;
  if (count !== expected) failures.push(`${label}: expected ${expected}, found ${count}`);
};

function functionBody(source, functionName) {
  const match = new RegExp(`fn\\s+${functionName}\\s*\\(`).exec(source);
  if (!match) {
    failures.push(`missing function ${functionName}`);
    return '';
  }
  const openBrace = source.indexOf('{', match.index);
  if (openBrace < 0) {
    failures.push(`missing body for ${functionName}`);
    return '';
  }
  let depth = 0;
  for (let index = openBrace; index < source.length; index += 1) {
    if (source[index] === '{') depth += 1;
    if (source[index] === '}') {
      depth -= 1;
      if (depth === 0) return source.slice(openBrace, index + 1);
    }
  }
  failures.push(`unterminated body for ${functionName}`);
  return '';
}

const paths = {
  source: 'crates/modules/rustok-order/src/checkout_order_recovery.rs',
  evidence:
    'crates/modules/rustok-order/contracts/evidence/checkout-order-recovery-identity-conflict-diagnostic-safety-source-review.json',
  doc: 'crates/modules/rustok-order/docs/checkout-order-recovery-identity-conflict-diagnostic-safety.md',
  plan: 'crates/modules/rustok-commerce/docs/implementation-plan.md',
};

const source = read(paths.source);
const portable = read('crates/modules/rustok-order/ports/src/checkout.rs');
for (const marker of [
  'identity.tenant_id != tenant_id',
  'identity.checkout_operation_id != request.checkout_operation_id',
  'identity.order_id != request.expected_order_id',
  'identity.source_cart_id != Some(request.expected_cart_id)',
  '"order.checkout_order_identity_conflict"',
  '"checkout order identity does not match the requested operation"',
  'validate_checkout_order_projection_response(',
]) requireText(source, marker, 'authoritative persisted identity read');
for (const marker of [
  'response.tenant_id != tenant_id', 'response.id != request.expected_order_id',
  'response.status_kind() == OrderStatusKind::Unknown',
]) requireText(portable, marker, 'portable response scope');
for (const obsolete of ['owner_hashes_match', 'legacy_hashes_match', 'recover_existing_checkout(', '.confirm_order(']) {
  forbidText(source, obsolete, 'obsolete recovery writer');
}
if (failures.length) {
  for (const failure of failures) console.error(failure);
  process.exitCode = 1;
} else console.log('Checkout Order projection requires exact persisted identity; obsolete dual hash writer absent');
