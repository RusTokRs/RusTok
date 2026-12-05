/**
 * Builds the localized storefront route for a one-time Blog preview token.
 * The bearer credential stays in the URL fragment and is never sent in HTTP requests.
 */
export function buildBlogPreviewPath(locale: string, token: string): string {
  const normalizedLocale = locale.trim();
  const normalizedToken = token.trim();
  if (!normalizedLocale) {
    throw new Error('A locale is required for a Blog preview route');
  }
  if (!normalizedToken) {
    throw new Error('A preview token is required');
  }
  return `/${encodeURIComponent(normalizedLocale)}/blog/preview#token=${encodeURIComponent(normalizedToken)}`;
}
