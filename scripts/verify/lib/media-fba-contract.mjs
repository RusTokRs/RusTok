export const mediaFbaRegistryPath = 'crates/modules/rustok-media/contracts/media-fba-registry.json';
export const mediaReadContractId = 'media.asset_read';
export const mediaWriteContractId = 'media.asset_write';

export function hasMediaContractId(entry, expectedId) {
  return entry?.contract_id === expectedId && !Object.hasOwn(entry, 'contract_version');
}

// Read is the registry's primary identity; write is a distinct capability, not a read alias.
export function matchesMediaDependency(provider, dependency, expectedId) {
  if (!hasMediaContractId(provider, mediaReadContractId) || provider.module !== 'media' ||
      provider.role !== 'provider' || dependency?.module !== 'media' ||
      dependency?.registry !== mediaFbaRegistryPath || !hasMediaContractId(dependency, expectedId)) return false;
  const portName = expectedId === mediaReadContractId ? 'MediaAssetReadPort' :
    expectedId === mediaWriteContractId ? 'MediaAssetWritePort' : null;
  if (!portName || dependency.port !== portName) return false;
  const port = provider.ports?.find((entry) => entry.name === portName);
  if (!port || Object.hasOwn(port, 'contract_version')) return false;
  if (expectedId === mediaReadContractId && Object.hasOwn(port, 'contract_id')) return false;
  if (expectedId === mediaWriteContractId && !hasMediaContractId(port, expectedId)) return false;
  const operations = dependency.operations;
  return Array.isArray(operations) && operations.length > 0 &&
    new Set(operations).size === operations.length &&
    operations.every((operation) => port.operations?.includes(operation));
}
