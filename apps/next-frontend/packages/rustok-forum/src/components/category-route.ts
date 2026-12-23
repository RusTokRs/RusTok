import type { ForumCategoryListItem, ForumTopicListItem } from '../api/forum';
import type { TopicFilterTab } from './topic-feed-selection';

const ROUTE_LOCALE = /^[A-Za-z]{2,8}(?:-[A-Za-z0-9]{1,8})*$/;
const ROUTE_UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function normalizeForumQueryUuid(value: string | null | undefined): string | undefined {
  return value?.length === 36 && ROUTE_UUID.test(value) && value !== '00000000-0000-0000-0000-000000000000'
    ? value.toLowerCase() : undefined;
}

export function normalizeForumTagId(value: string | null | undefined): string | undefined {
  return normalizeForumQueryUuid(value);
}

export type ForumFeedContext = { category?: string | null; tag?: string | null; search?: string | null; tab?: string | null };

export function normalizeForumFeedTab(value: string | null | undefined): TopicFilterTab {
  return value === 'top' || value === 'solved' || value === 'unread' ? value : 'latest';
}
type ForumQueryKey = 'tag' | 'search' | 'category' | 'feedCategory' | 'feedTag' | 'feedSearch' | 'feedTab' | 'tab';

/** Carry UI-only return state without changing the owner topic or reply identity. */
export function forumTopicFeedHref(href: string, context: ForumFeedContext): string {
  const values = feedContextValues(context);
  for (const [key, value] of values) {
    if (value) href = setForumQueryParam(href, key, value);
  }
  return href;
}

/** Rebuild a list route from an admitted index, never a URL supplied by the visitor. */
export function forumFeedReturnHref(indexHref: string, context: ForumFeedContext): string | undefined {
  const [category, tag, search, tab] = feedContextValues(context).map(([, value]) => value);
  if (!category && !tag && !search && !tab) return undefined;
  const href = category ? setForumQueryParam(indexHref, 'category', category) : indexHref;
  return forumFeedHref(href, tag, search, tab);
}

/** Prefer the originating category's current route, not the topic's own category. */
export function forumDiscussionReturnHref(
  indexHref: string,
  categories: ForumCategoryListItem[],
  context: ForumFeedContext,
  fallbackHref?: string,
): string {
  const id = normalizeForumQueryUuid(context.category);
  const source = id ? categories.find((category) => category.id === id) : undefined;
  const path = source ? forumCategoryHref(source.effectiveLocale, source.slug) : undefined;
  return path
    ? forumFeedHref(path, normalizeForumTagId(context.tag), normalizeForumSearch(context.search), context.tab ?? undefined)
    : fallbackHref ?? forumFeedReturnHref(indexHref, context) ?? indexHref;
}

export function forumFeedTabHref(href: string, value: string | null | undefined): string {
  const tab = normalizeForumFeedTab(value);
  return tab === 'latest' ? href : setForumQueryParam(href, 'tab', tab);
}

export function forumTopicShareHref(currentUrl: string): string {
  const url = new URL(currentUrl);
  for (const key of ['feedCategory', 'feedTag', 'feedSearch', 'feedTab']) url.searchParams.delete(key);
  return url.href;
}

function feedContextValues(context: ForumFeedContext): Array<[ForumQueryKey, string | undefined]> {
  const tab = normalizeForumFeedTab(context.tab);
  return [
    ['feedCategory', normalizeForumQueryUuid(context.category)],
    ['feedTag', normalizeForumTagId(context.tag)],
    ['feedSearch', normalizeForumSearch(context.search)],
    ['feedTab', tab === 'latest' ? undefined : tab],
  ];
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

/** Compose the public feed filters on an admitted route, without a topic or page cursor. */
export function forumFeedHref(
  href: string, tag?: string, search?: string, tab?: string,
): string {
  return forumFeedTabHref(forumSearchHref(forumTagHref(href, tag), search), tab);
}

function setForumQueryParam(href: string, key: ForumQueryKey, value: string): string {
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

export function forumTopicHref(topic: { id: string; effectiveLocale: string; slug: string }): string | undefined {
  const { id, effectiveLocale, slug } = topic;
  if (!validForumRouteSegments(effectiveLocale, slug) || !normalizeForumQueryUuid(id)) return undefined;
  const shortId = id.replaceAll('-', '').toLowerCase().slice(0, 16);
  return `/${effectiveLocale}/forum/t/${shortId}/${slug}`;
}

export function forumReplyHref(topic: { id: string; effectiveLocale: string; slug: string }, replyId: string): string | undefined {
  const href = forumTopicHref(topic);
  return href ? `${href}?reply=${encodeURIComponent(replyId)}` : undefined;
}

/** Suggestions are a bounded projection of the already audience-admitted category page,
 * never a new discovery/search surface and never the current discussion.
 */
export function forumRelatedTopics(
  items: ForumTopicListItem[], current: { id: string; categoryId: string }, context: ForumFeedContext,
): Array<{ topic: ForumTopicListItem; href: string }> {
  const seen = new Set([current.id.toLowerCase()]);
  const result: Array<{ topic: ForumTopicListItem; href: string }> = [];
  for (const item of items) {
    if (item.categoryId !== current.categoryId || seen.has(item.id.toLowerCase())) continue;
    const href = forumTopicHref(item);
    if (!href) continue;
    seen.add(item.id.toLowerCase());
    result.push({ topic: item, href: forumTopicFeedHref(href, context) });
    if (result.length === 5) break;
  }
  return result;
}

/** Open a placed new-topic form only from the current viewer's admitted category list.
 * A previewed topic must never supply the category of a new discussion on the index.
 */
export function forumNewTopicTarget(
  items: ForumCategoryListItem[], requestedCategoryId: string | null,
): { categoryId: string | null } | null {
  if (!items.length) return null;
  if (requestedCategoryId === null) return { categoryId: null };
  const id = normalizeForumQueryUuid(requestedCategoryId);
  return id && items.some(item => item.id === id) ? { categoryId: id } : null;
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
  category: ForumCategoryListItem, indexHref: string, tagId?: string, search?: string, tab?: TopicFilterTab,
): string {
  const href = forumCategoryHref(category.effectiveLocale, category.slug) ??
    `${indexHref}?category=${encodeURIComponent(category.id)}`;
  return forumFeedHref(href, tagId, search, tab);
}


export type ForumBreadcrumbItem = {
  id: string;
  label: string;
  lang?: string;
  href?: string;
  current?: boolean;
};

/** Only admitted categories form the trail. Feed state is reused, never topic identity. */
export function forumBreadcrumbTrail(
  indexHref: string,
  indexLabel: string,
  categories: ForumCategoryListItem[],
  categoryId: string | null,
  filters: ForumFeedContext,
  topic?: { id: string; title: string; effectiveLocale: string },
): ForumBreadcrumbItem[] {
  const tag = normalizeForumTagId(filters.tag);
  const search = normalizeForumSearch(filters.search);
  const tab = normalizeForumFeedTab(filters.tab);
  const { ancestors, current } = forumCategoryContext(categories, categoryId);
  const indexCurrent = !categoryId && !topic;
  const items: ForumBreadcrumbItem[] = [{
    id: 'forum',
    label: indexLabel,
    href: indexCurrent ? undefined : forumFeedHref(indexHref, tag, search, tab),
    current: indexCurrent,
  }];
  for (const category of [...ancestors, ...(current ? [current] : [])]) {
    const isCurrent = !topic && category.id === current?.id;
    items.push({
      id: category.id,
      label: category.name,
      lang: category.effectiveLocale,
      href: isCurrent ? undefined : forumCategoryLink(category, indexHref, tag, search, tab),
      current: isCurrent,
    });
  }
  if (topic) {
    items.push({ id: topic.id, label: topic.title, lang: topic.effectiveLocale, current: true });
  }
  return items;
}
