import { productCatalogContractId } from './product-fba-contract.mjs';

const currentIds = new Map([
  ['cart', 'cart.checkout'],
  ['customer', 'customer.read_projection'],
  ['fulfillment', 'fulfillment.shipping_selection'],
  ['inventory', 'inventory.reservation'],
  ['order', 'order.checkout_completion'],
  ['payment', 'payment.checkout'],
  ['pricing', 'pricing.read_projection'],
  ['product', productCatalogContractId],
  ['tax', 'tax.calculation'],
]);

export function currentEcommerceContractId(module) {
  return currentIds.get(module);
}

export function ecommerceProviderContractId(module, registry) {
  return currentEcommerceContractId(module) ?? registry.contract_version;
}

export function matchesEcommerceProviderContract(module, registry, evidence = registry) {
  const current = currentEcommerceContractId(module);
  if (current === undefined) {
    const { contract_version: declared } = registry;
    return typeof declared === 'string' && declared.length > 0 && evidence.contract_version === declared;
  }
  return [registry, evidence].every((entry) =>
    entry.contract_id === current && !Object.hasOwn(entry, 'contract_version'));
}
