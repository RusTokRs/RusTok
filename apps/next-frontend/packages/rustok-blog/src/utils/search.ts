import type { BlogPostSummary } from '../api/posts';

export const MAX_SEARCH_PAGE = 100;

export function boundSearchPage(page: number): number {
  return Number.isInteger(page) && page > 0 ? Math.min(page, MAX_SEARCH_PAGE) : 1;
}

export function parseSearchPage(raw: string | string[] | undefined): number {
  if (typeof raw !== 'string') return 1;
  const value = raw.trim();
  if (!/^\+?[0-9]+$/.test(value)) return 1;
  const digits = value.replace(/^\+?0*/, '');
  if (!digits || digits.length > 20) return 1;
  const parsed = BigInt(digits);
  return parsed <= 18_446_744_073_709_551_615n ? boundSearchPage(Number(parsed)) : 1;
}

export function canAdvanceSearchPage(page: number, pageSize: number, total: number): boolean {
  return page < MAX_SEARCH_PAGE && page * pageSize < total;
}

export type IndexedBlogPost = {
  id: string;
  entityType: string;
  sourceModule: string;
  title: string;
  locale: string | null;
  payload: string;
};

// Search owns rank/offset; the Blog projection owns these fields. An invalid
// field is not a missing value, and an unrelated document is never rendered.
export function mapIndexedBlogPost(item: IndexedBlogPost): BlogPostSummary {
  if (item.sourceModule !== 'blog' || item.entityType !== 'blog_post') {
    throw new Error('Blog Search returned a document from another source');
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(item.payload);
  } catch {
    throw new Error('Blog Search returned an invalid document payload');
  }
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) {
    throw new Error('Blog Search returned an invalid document payload');
  }
  const payload = parsed as Record<string, unknown>;
  const str = (key: string): string | null => {
    const value = payload[key];
    if (value === null || value === undefined) return null;
    if (typeof value === 'string') return value;
    throw new Error(`Blog Search returned invalid field: ${key}`);
  };
  const slug = str('slug');
  if (!slug?.trim()) {
    throw new Error('Blog Search returned a post without its canonical slug');
  }
  const tags = payload.tags;
  if (tags != null && (!Array.isArray(tags) || !tags.every((tag) => typeof tag === 'string'))) {
    throw new Error('Blog Search returned invalid tags');
  }
  const authorId = str('author_id');
  const authorName = str('author_name');
  return {
    id: item.id,
    title: item.title,
    slug,
    excerpt: str('excerpt'),
    featuredImageUrl: str('featured_image_url'),
    authorId,
    categoryId: str('category_id'),
    categoryName: str('category_name'),
    tags: tags == null ? [] : tags as string[],
    publishedAt: str('published_at'),
    authorProfile: authorId && authorName?.trim()
      ? { userId: authorId, handle: '', displayName: authorName, tags: [], avatarMediaId: null }
      : null,
  };
}
