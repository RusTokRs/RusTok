// Keep the public request bound in parity with rustok-blog-storefront.
export const MAX_COMMENTS_PAGE = 10_000;

export function boundCommentsPage(page: number): number {
  return Number.isInteger(page) && page > 0 ? Math.min(page, MAX_COMMENTS_PAGE) : 1;
}

export function parseCommentsPage(raw: string | string[] | undefined): number {
  if (typeof raw !== 'string') return 1;
  const value = raw.trim();
  if (!/^\+?[0-9]+$/.test(value)) return 1;
  const digits = value.replace(/^\+?0*/, '');
  if (!digits) return 1;
  // Bound the conversion before BigInt allocation and match Rust's u64 parser.
  if (digits.length > 20) return 1;
  const parsed = BigInt(digits);
  if (parsed > 18_446_744_073_709_551_615n) return 1;
  return boundCommentsPage(Number(parsed));
}

export function commentsPageNavigation(currentPage: number, total: number, pageSize = 20) {
  const totalPages = Math.min(MAX_COMMENTS_PAGE, Math.max(1, Math.ceil(total / pageSize)));
  const page = total === 0 ? 1 : boundCommentsPage(currentPage);
  return {
    page,
    totalPages,
    previousPage: page > 1 ? Math.min(page - 1, totalPages) : null,
    nextPage: page < totalPages ? page + 1 : null,
  };
}
