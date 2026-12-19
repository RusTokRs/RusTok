import type { PlatformPermissionItem } from './api/roles';

/** Selection only: never replace previously selected dormant or hidden grants. */
export function addAvailablePermissions(
  selected: readonly string[],
  items: readonly PlatformPermissionItem[]
): string[] {
  const next = new Set(selected);
  for (const item of items) {
    if (item.moduleStatus !== 'disabled') next.add(item.id);
  }
  return [...next];
}

/** Omit a grant replacement when the operator changed only metadata. */
export function changedPermissionSet(
  original: readonly string[],
  selected: readonly string[]
): string[] | undefined {
  const previous = new Set(original);
  const next = new Set(selected);
  if (
    previous.size === next.size &&
    [...next].every((id) => previous.has(id))
  ) {
    return undefined;
  }
  return [...next];
}

/** Include active and dormant persisted grants when editing an existing role. */
export function rolePermissionSelection(
  active: readonly string[],
  inactive: readonly string[] = []
): string[] {
  return [...new Set([...active, ...inactive])].sort();
}
