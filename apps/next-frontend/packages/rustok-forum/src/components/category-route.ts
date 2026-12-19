import type { ForumCategoryListItem } from '../api/forum';

const ROUTE_LOCALE = /^[A-Za-z]{2,8}(?:-[A-Za-z0-9]{1,8})*$/;
const ROUTE_UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function normalizeForumTagId(value: string | null | undefined): string | undefined {
  return value?.length === 36 && ROUTE_UUID.test(value) && value !== '00000000-0000-0000-0000-000000000000'
    ? value.toLowerCase() : undefined;
}

/** Carry only the validated tag on an already admitted local route. */
export function forumTagHref(href: string, value: string | null | undefined): string {
  const tagId = normalizeForumTagId(value);
  return tagId ? setForumQueryParam(href, 'tag', tagId) : href;
}

/** Mirror the Forum owner's 200-code-point budget after lowercasing. */
export function normalizeForumSearch(value: string | null | undefined): string | undefined {
  const search = value?.trim();
  return search && [...search.toLowerCase()].length <= 200 ? search : undefined;
}

export function forumSearchHref(href: string, value: string | null | undefined): string {
  const search = normalizeForumSearch(value);
  return search ? setForumQueryParam(href, 'search', search) : href;
}

function setForumQueryParam(href: string, key: 'tag' | 'search', value: string): string {
  const fragment = href.indexOf('#');
  const path = fragment < 0 ? href : href.slice(0, fragment);
  const suffix = fragment < 0 ? '' : href.slice(fragment);
  const query = path.indexOf('?');
  const params = new URLSearchParams(query < 0 ? '' : path.slice(query + 1));
  params.set(key, value);
  return `${query < 0 ? path : path.slice(0, query)}?${params}${suffix}`;
}

const ROUTE_SLUG = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

function validForumRouteSegments(locale: string, slug: string): boolean {
  return locale === locale.trim() && slug === slug.trim() &&
    locale.length <= 64 && ROUTE_LOCALE.test(locale) && slug.length <= 255 && ROUTE_SLUG.test(slug);
}

export function forumCategoryHref(locale: string, slug: string): string | undefined {
  return validForumRouteSegments(locale, slug) ? `/${locale}/forum/c/${slug}` : undefined;
}

export function forumReplyHref(topic: { id: string; effectiveLocale: string; slug: string }, replyId: string): string | undefined {
  const { id, effectiveLocale, slug } = topic;
  if (!validForumRouteSegments(effectiveLocale, slug) ||
      !ROUTE_UUID.test(id)) return undefined;
  const shortId = id.replaceAll('-', '').toLowerCase().slice(0, 16);
  return `/${effectiveLocale}/forum/t/${shortId}/${slug}?reply=${encodeURIComponent(replyId)}`;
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

export function forumCategoryLink(
  category: ForumCategoryListItem, indexHref: string, tagId?: string, search?: string,
): string {
  const href = forumCategoryHref(category.effectiveLocale, category.slug) ??
    `${indexHref}?category=${encodeURIComponent(category.id)}`;
  return forumSearchHref(forumTagHref(href, tagId), search);
}
