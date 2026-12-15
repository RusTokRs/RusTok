import { existsSync, readFileSync } from 'node:fs';

const registryPath = 'crates/modules/rustok-commerce/contracts/commerce-fba-registry.json';

function matchesOperations(entry, operation, operations) {
  if (typeof operation === 'string') {
    return entry.operation === operation && !Object.hasOwn(entry, 'operations');
  }
  return !Object.hasOwn(entry, 'operation') && Array.isArray(entry.operations) &&
    entry.operations.length === operations.length &&
    operations.every((expected, index) => entry.operations[index] === expected);
}

export function verifyCheckoutWorkflowIdentities({ root, owner, workflows }) {
  const readJson = (path) => JSON.parse(readFileSync(new URL(path, root), 'utf8'));
  const registry = readJson(registryPath);
  if (!Array.isArray(registry.workflow_contracts)) throw new Error('Commerce checkout workflow registry is missing');
  const ownerName = owner[0].toUpperCase() + owner.slice(1);
  for (const { file, id, port, operation, operations, profile } of workflows) {
    const path = `crates/modules/rustok-${owner}/contracts/${file}`;
    const contract = readJson(path);
    if (contract.contract_id !== id || Object.hasOwn(contract, 'contract_version') ||
        contract.owner !== owner || contract.consumer !== 'commerce' ||
        contract.port !== port || !matchesOperations(contract, operation, operations)) {
      throw new Error(`${id}: ${ownerName} owner contract identity drift`);
    }
    const retiredPath = path.replace(/\.json$/, '-v1.json');
    if (existsSync(new URL(retiredPath, root))) {
      throw new Error(`${id}: versioned owner file must not remain`);
    }
    const references = registry.workflow_contracts.filter((entry) =>
      entry.port === port || entry.contract_id === id || entry.contract === path ||
      entry.contract === retiredPath || (entry.owner === owner && entry.profile === profile));
    const [reference] = references;
    if (references.length !== 1 || reference.owner !== owner ||
        reference.contract_id !== id || Object.hasOwn(reference, 'contract_version') ||
        reference.contract !== path || reference.port !== port ||
        reference.profile !== profile || !matchesOperations(reference, operation, operations)) {
      throw new Error(`${id}: Commerce must bind exactly one current ${ownerName} workflow contract`);
    }
  }
}
