/** Compare the exact captured request scope and sequence, never tenant labels alone. */
export function isModuleRefreshCurrent<T extends object>(
  expectedScope: T,
  currentScope: T | null,
  expectedRequest: number,
  currentRequest: number
): boolean {
  return expectedScope === currentScope && expectedRequest === currentRequest;
}
