/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

/** Smallest local scroll delta that reveals the active entry. If it is
 * taller than the viewport, align its start and do not oscillate. */
export function tocScrollDelta(
  viewportTop: number,
  viewportBottom: number,
  itemTop: number,
  itemBottom: number,
): number {
  if (![viewportTop, viewportBottom, itemTop, itemBottom].every(Number.isFinite) ||
      viewportTop >= viewportBottom || itemTop >= itemBottom) return 0;
  if (itemTop < viewportTop) return itemTop - viewportTop;
  if (itemBottom > viewportBottom) {
    return Math.min(itemBottom - viewportBottom, itemTop - viewportTop);
  }
  return 0;
}

/** Reveal an owner-rendered entry inside its list without moving page scroll or focus. */
export function revealScrollportItem(list: HTMLElement, selector: string): void {
  if (list.clientHeight === 0 || list.scrollHeight <= list.clientHeight) return;
  const item = list.querySelector<HTMLElement>(selector);
  if (!item) return;
  const top = list.getBoundingClientRect().top + list.clientTop;
  const rect = item.getBoundingClientRect();
  const delta = tocScrollDelta(top, top + list.clientHeight, rect.top, rect.bottom);
  if (delta !== 0) list.scrollTop += delta;
}
