/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

export const BRAND_DIRECTORY_SEARCH_LIMIT = 128;

export function parseBrandDirectorySearch(value: unknown): string {
  if (typeof value !== "string") return "";
  const search = value.trim();
  return /[\u0000-\u001f\u007f]/.test(search) ||
    new TextEncoder().encode(search).length > BRAND_DIRECTORY_SEARCH_LIMIT ? "" : search;
}
