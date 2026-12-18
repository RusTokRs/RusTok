/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

/** RSS is a locale-prefixed XML endpoint, not an editorial homepage alias. */
export function blogFeedHref(locale: string): string {
  return `/${encodeURIComponent(locale)}/blog/feed.xml`;
}
