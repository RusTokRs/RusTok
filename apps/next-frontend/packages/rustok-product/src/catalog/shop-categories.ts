/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import { parsePricingUuid } from "@rustok/pricing-frontend/core";
import type { ProductCatalogCategoryOption } from "../api/types";

const ROOT_LIMIT = 8;
const CHILD_LIMIT = 3;
const SIBLING_LIMIT = 8;

export interface ShopCategoryLink {
  id: string;
  label: string;
  href: string;
}

export interface ShopCategoryCard {
  root: ShopCategoryLink;
  imageUrl: string | null;
  children: ShopCategoryLink[];
}

function categoryId(raw: unknown): string | null {
  if (typeof raw !== "string") return null;
  try {
    return parsePricingUuid(raw);
  } catch {
    return null;
  }
}

function categoryRows(options: ProductCatalogCategoryOption[]) {
  const rows = new Map<string, { label: string; parent: string | null | undefined; imageUrl: string | null } | null>();
  for (const option of options) {
    const id = categoryId(option?.value);
    if (!id) continue;
    const parent = option.parentId === null ? null : categoryId(option.parentId) ?? undefined;
    const name = typeof option.name === "string" ? option.name.trim() : "";
    const label = name || (typeof option.label === "string" ? option.label.trim() : "");
    if (rows.has(id) || !label) {
      rows.set(id, null);
      continue;
    }
    const imageUrl = typeof option.imageUrl === "string" ? option.imageUrl.trim() || null : null;
    rows.set(id, { label, parent, imageUrl });
  }

  return rows;
}

function categoryLink(catalogHref: string, id: string, label: string): ShopCategoryLink {
  return { id, label, href: catalogHref + "?" + new URLSearchParams({ category_id: id }) };
}

type CategoryRows = ReturnType<typeof categoryRows>;

function walkCategoryAncestors(rows: CategoryRows, id: string) {
  const visited = new Set([id]);
  const ancestors: { id: string; label: string }[] = [];
  const row = rows.get(id);
  if (!row) return { ancestors: null, visited };
  let parent = row.parent;
  while (parent !== null) {
    if (parent === undefined || visited.has(parent)) return { ancestors: null, visited };
    visited.add(parent);
    const ancestor = rows.get(parent);
    if (!ancestor) return { ancestors: null, visited };
    ancestors.push({ id: parent, label: ancestor.label });
    parent = ancestor.parent;
  }
  return { ancestors: ancestors.reverse(), visited };
}

/** Resolve catalog navigation from the already admitted category directory. */
export function catalogCategoryNavigation(options: ProductCatalogCategoryOption[], requestedId: unknown) {
  const id = categoryId(requestedId);
  if (!id) return null;
  const rows = categoryRows(options);
  const row = rows.get(id);
  if (!row) return null;
  const { ancestors, visited } = walkCategoryAncestors(rows, id);
  const children: { id: string; label: string }[] = [];
  const siblings: { id: string; label: string }[] = [];
  if (!ancestors) return { current: { id, label: row.label }, ancestors: [], children, siblings };
  for (const [childId, child] of rows) {
    if (child?.parent === id && !visited.has(childId)) children.push({ id: childId, label: child.label });
  }
  // A declared child still makes this a branch even if that child's own row
  // is unusable. Do not infer leaf navigation from failed child validation.
  const hasDeclaredChildren = options.some((option) => categoryId(option?.parentId) === id);
  if (row.parent && !hasDeclaredChildren) {
    for (const [siblingId, sibling] of rows) {
      if (siblingId !== id && sibling?.parent === row.parent) {
        siblings.push({ id: siblingId, label: sibling.label });
        if (siblings.length === SIBLING_LIMIT) break;
      }
    }
  }
  return { current: { id, label: row.label }, ancestors, children, siblings };
}

/** Resolve an exact canonical category from the complete admitted directory. */
export function findShopCategoryLink(catalogHref: string, options: ProductCatalogCategoryOption[], requestedId: string): ShopCategoryLink | null {
  const id = categoryId(requestedId);
  if (!id) return null;
  const rows = categoryRows(options);
  const row = rows.get(id);
  if (!row || !walkCategoryAncestors(rows, id).ancestors) return null;
  return categoryLink(catalogHref, id, row.label);
}

/** Preserve the owner directory's order. Missing parents, malformed rows and
 * duplicate identities never turn into inferred roots or child links. */
export function buildShopCategoryCards(
  catalogHref: string,
  options: ProductCatalogCategoryOption[],
): ShopCategoryCard[] {
  const rows = categoryRows(options);
  const roots = new Map<string, ShopCategoryCard>();
  for (const [id, row] of rows) {
    if (!row || row.parent !== null) continue;
    roots.set(id, { root: categoryLink(catalogHref, id, row.label), imageUrl: row.imageUrl, children: [] });
    if (roots.size === ROOT_LIMIT) break;
  }
  for (const [id, row] of rows) {
    if (!row?.parent) continue;
    const root = roots.get(row.parent);
    if (root && root.children.length < CHILD_LIMIT) root.children.push(categoryLink(catalogHref, id, row.label));
  }
  return Array.from(roots.values());
}
