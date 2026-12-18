/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

// Match the public Search source slugs used by the Leptos header.
export const SEARCH_SOURCE_PARAM = "source_modules";

export const SEARCH_SOURCE_LABELS = {
  product: "scopeProducts",
  blog: "scopeBlog",
  forum: "scopeForum",
} as const;

export type SearchSourceModule = keyof typeof SEARCH_SOURCE_LABELS;

const sources: SearchSourceModule[] = ["product", "blog", "forum"];

export function visibleSearchSources(enabledModules: readonly string[]): SearchSourceModule[] {
  return sources.filter((source) => enabledModules.includes(source));
}

/** undefined means the whole site; null is an invalid explicit scope, never a wider search. */
export function parseSearchSource(value: string | string[] | undefined): SearchSourceModule | null | undefined {
  if (value === undefined || value === "") return undefined;
  return sources.find((source) => source === value) ?? null;
}
