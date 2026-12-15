/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

/** Column preferences for one table. Order includes all known column IDs. */
export interface GridLayout {
  order: string[];
  hidden: string[];
  widths: Record<string, number>;
}

/** The caller provides a table identity scoped to the effective user and tenant. */
export function gridLayoutStorageKey(key: string): string | null {
  return key.trim() ? `rustok-grid:layout:${key}` : null;
}
