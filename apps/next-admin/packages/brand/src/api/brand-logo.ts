/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

export function parseBrandLogoMediaId(value: string): string | null {
  const id = value.trim().toLowerCase();
  if (!id) return null;
  if (
    !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(id) ||
    id === '00000000-0000-0000-0000-000000000000'
  )
    throw new Error('Enter a valid Media image UUID for the brand logo.');
  return id;
}

/** Unset preserves the assignment; explicit null clears it. */
export function brandLogoInput(logoMediaId: string | null | undefined) {
  return logoMediaId === undefined
    ? {}
    : { logoMediaId: parseBrandLogoMediaId(logoMediaId ?? '') };
}
