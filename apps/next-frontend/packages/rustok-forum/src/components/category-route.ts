import type { ForumCategoryListItem } from '../api/forum';

const ROUTE_LOCALE = /^[A-Za-z]{2,8}(?:-[A-Za-z0-9]{1,8})*$/;
const ROUTE_SLUG = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

export function forumCategoryHref(locale: string, slug: string): string | undefined {
  if (locale !== locale.trim() || slug !== slug.trim() ||
      locale.length > 64 || !ROUTE_LOCALE.test(locale) || slug.length > 255 || !ROUTE_SLUG.test(slug)) {
    return undefined;
  }
  return `/${locale}/forum/c/${slug}`;
}

/** Ancestors are drawn exclusively from the current viewer's category list. */
export function forumCategoryContext(items: ForumCategoryListItem[], id: string | null) {
  const byId = new Map(items.map(item => [item.id, item]));
  const current = id ? byId.get(id) : undefined;
  const ancestors: ForumCategoryListItem[] = [];
  if (!current) return { current, ancestors, children: [] };
  const seen = new Set([current.id]);
  let parentId = current.parentId;
  while (parentId && !seen.has(parentId)) {
    const parent = byId.get(parentId);
    if (!parent) break;
    ancestors.push(parent);
    seen.add(parentId);
    parentId = parent.parentId;
  }
  return {
    current,
    ancestors: ancestors.reverse(),
    children: items.filter(item => item.parentId === current.id && !seen.has(item.id)),
  };
}

export function forumCategoryLink(category: ForumCategoryListItem, indexHref: string): string {
  return forumCategoryHref(category.effectiveLocale, category.slug) ??
    `${indexHref}?category=${encodeURIComponent(category.id)}`;
}
