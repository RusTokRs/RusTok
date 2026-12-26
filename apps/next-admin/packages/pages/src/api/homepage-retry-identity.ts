/** Caller-owned identity for a logical homepage write, scoped to the active
 * authenticated session. Retain an unknown attempt across a data reload or
 * browser refresh; rotate on changed intent or confirmed success. */
interface PendingHomepageWrite {
  intent: string;
  key: string;
}

const memory = new Map<string, PendingHomepageWrite>();

function pending(slot: string): PendingHomepageWrite | null {
  if (typeof window === 'undefined') return memory.get(slot) ?? null;
  const raw = window.sessionStorage.getItem(slot);
  if (!raw) return null;
  const value: unknown = JSON.parse(raw);
  if (
    typeof value !== 'object' ||
    value === null ||
    !('intent' in value) ||
    !('key' in value) ||
    typeof value.intent !== 'string' ||
    typeof value.key !== 'string' ||
    !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(
      value.key
    )
  ) {
    throw new Error('Homepage operation recovery is unavailable.');
  }
  return { intent: value.intent, key: value.key };
}

export function homepageOperationSlot(
  session: string | null | undefined,
  tenant: string | null | undefined,
  operation: 'assignment' | 'web-routing'
): string {
  if (!session || !tenant)
    throw new Error('Homepage writes require an authenticated tenant session.');
  return `rustok.pages.homepage.pending:${JSON.stringify([session, tenant, operation])}`;
}

export function homepageOperationKey(slot: string, intent: string): string {
  const existing = pending(slot);
  if (existing?.intent === intent) return existing.key;
  const value = { intent, key: crypto.randomUUID() };
  if (typeof window === 'undefined') memory.set(slot, value);
  else window.sessionStorage.setItem(slot, JSON.stringify(value));
  return value.key;
}

export function clearHomepageOperation(slot: string, key: string): void {
  // Do not let a late response clear a new logical command.
  if (pending(slot)?.key !== key) return;
  if (typeof window === 'undefined') memory.delete(slot);
  else window.sessionStorage.removeItem(slot);
}
