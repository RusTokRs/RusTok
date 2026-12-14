export const commentsThreadContractId = 'comments.thread';

export function isCurrentCommentsThreadContract(entry) {
  return entry?.contract_id === commentsThreadContractId &&
    !Object.hasOwn(entry, 'contract_version');
}

export function matchesBlogCommentsOperations(registry, dependency, provider) {
  const declared = dependency?.operations;
  const cases = registry?.contract_tests?.cases?.map((entry) => entry.operation);
  const offered = provider?.ports?.find((entry) => entry.name === dependency?.port)?.operations;
  return Array.isArray(declared) && declared.length > 0 &&
    Array.isArray(cases) && Array.isArray(offered) &&
    new Set(declared).size === declared.length &&
    new Set(cases).size === cases.length &&
    declared.length === cases.length &&
    declared.every((operation) => cases.includes(operation) && offered.includes(operation));
}
