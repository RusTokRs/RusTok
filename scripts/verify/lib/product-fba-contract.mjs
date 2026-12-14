export const productCatalogContractId = 'product.catalog_read';

export function isCurrentProductCatalogContract(entry) {
  return entry?.contract_id === productCatalogContractId &&
    !Object.hasOwn(entry, 'contract_version');
}
