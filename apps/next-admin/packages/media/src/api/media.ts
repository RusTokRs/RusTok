import { graphqlRequest } from '@/lib/graphql';

export interface GqlOpts {
  token?: string | null;
  expectedSessionId?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
}

// Types matching the rustok-media GraphQL schema (camelCase).
export interface MediaItem {
  id: string;
  tenantId: string;
  ownerModule: string;
  filename: string;
  originalName: string;
  mimeType: string;
  size: number;
  publicUrl: string;
  width: number | null;
  height: number | null;
  createdAt: string;
}

export interface MediaListResponse {
  items: MediaItem[];
  total: number;
}

export interface MediaUsage {
  fileCount: number;
  totalBytes: number;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024)
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

export const MEDIA_LIST_QUERY = `
query MediaList($tenantId: UUID!, $pagination: PaginationInput!, $publicImagesOnly: Boolean! = false, $filenameSearch: String) {
  media(tenantId: $tenantId, pagination: $pagination, publicImagesOnly: $publicImagesOnly, filenameSearch: $filenameSearch) {
    items {
      id tenantId ownerModule filename originalName mimeType size
      publicUrl width height createdAt
    }
    total
  }
}
`;

export const MEDIA_USAGE_QUERY = `
query MediaUsage($tenantId: UUID!) {
  mediaUsage(tenantId: $tenantId) { fileCount totalBytes }
}
`;

export const DELETE_MEDIA_MUTATION = `
mutation DeleteMedia($tenantId: UUID!, $id: UUID!) {
  deleteMedia(tenantId: $tenantId, id: $id)
}
`;

function requireTenantId(opts: GqlOpts): string {
  if (!opts.tenantId) {
    throw new Error('Media queries require a tenant id in the session');
  }
  return opts.tenantId;
}

interface MediaPagination {
  page?: number;
  perPage?: number;
  publicImagesOnly?: boolean;
  filenameSearch?: string;
}

function normalizePagination(pagination: MediaPagination) {
  const requestedPage = pagination.page ?? 1;
  const requestedLimit = pagination.perPage ?? 24;
  if (
    !Number.isSafeInteger(requestedPage) ||
    !Number.isSafeInteger(requestedLimit)
  ) {
    throw new Error('Invalid Media pagination');
  }
  const page = Math.max(1, requestedPage);
  const limit = Math.min(100, Math.max(1, requestedLimit));
  const offset = (page - 1) * limit;
  if (!Number.isSafeInteger(offset + limit)) {
    throw new Error('Invalid Media pagination');
  }
  return { page, limit, offset };
}

export async function listMedia(
  opts: GqlOpts = {},
  pagination: MediaPagination = {}
): Promise<MediaListResponse> {
  const tenantId = requireTenantId(opts);
  const { limit, offset } = normalizePagination(pagination);
  const filenameSearch = pagination.filenameSearch?.trim();
  const data = await graphqlRequest<
    {
      tenantId: string;
      pagination: { offset: number; limit: number };
      publicImagesOnly?: boolean;
      filenameSearch?: string;
    },
    { media: MediaListResponse }
  >(
    MEDIA_LIST_QUERY,
    {
      tenantId,
      pagination: { offset, limit },
      ...(pagination.publicImagesOnly ? { publicImagesOnly: true } : {}),
      ...(filenameSearch ? { filenameSearch } : {})
    },
    opts.token,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId }
  );
  const library = data.media;
  if (
    !Array.isArray(library?.items) ||
    !Number.isSafeInteger(library.total) ||
    library.total < 0 ||
    library.items.length > limit ||
    library.items.some(
      (item) =>
        !item ||
        typeof item.id !== 'string' ||
        !item.id ||
        typeof item.tenantId !== 'string' ||
        item.tenantId.toLowerCase() !== tenantId.toLowerCase()
    )
  ) {
    throw new Error('Invalid Media library response');
  }
  return library;
}

/** Correct an out-of-range request with one fresh owner read, keeping the same filters. */
export async function loadMediaPage(
  opts: GqlOpts,
  pagination: MediaPagination
): Promise<{ page: number; library: MediaListResponse }> {
  const { page, limit, offset } = normalizePagination(pagination);
  const library = await listMedia(opts, {
    ...pagination,
    page,
    perPage: limit
  });
  if (page > 1 && offset >= library.total) {
    return {
      page: 1,
      library: await listMedia(opts, { ...pagination, page: 1, perPage: limit })
    };
  }
  return { page, library };
}

export async function mediaUsage(opts: GqlOpts = {}): Promise<MediaUsage> {
  const tenantId = requireTenantId(opts);
  const data = await graphqlRequest<
    { tenantId: string },
    { mediaUsage: MediaUsage }
  >(MEDIA_USAGE_QUERY, { tenantId }, opts.token, opts.tenantSlug, {
    expectedSessionId: opts.expectedSessionId
  });
  const usage = data.mediaUsage;
  if (
    !usage ||
    !Number.isSafeInteger(usage.fileCount) ||
    usage.fileCount < 0 ||
    !Number.isSafeInteger(usage.totalBytes) ||
    usage.totalBytes < 0
  ) {
    throw new Error('Invalid Media usage response');
  }
  return usage;
}

export async function deleteMedia(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const tenantId = requireTenantId(opts);
  const data = await graphqlRequest<
    { tenantId: string; id: string },
    { deleteMedia: boolean }
  >(DELETE_MEDIA_MUTATION, { tenantId, id }, opts.token, opts.tenantSlug, {
    expectedSessionId: opts.expectedSessionId
  });
  if (typeof data.deleteMedia !== 'boolean') {
    throw new Error('Invalid Media deletion response');
  }
  return data.deleteMedia;
}

type MediaPreviewItem = Pick<
  MediaItem,
  'id' | 'tenantId' | 'mimeType' | 'filename' | 'originalName' | 'publicUrl'
>;

/** Authenticated Media-owner read for one selected asset. */
export async function getMediaItem(
  opts: GqlOpts,
  id: string
): Promise<MediaPreviewItem | null> {
  const tenantId = requireTenantId(opts);
  if (!opts.expectedSessionId || !opts.tenantSlug)
    throw new Error('A dashboard Media scope is required.');
  const { mediaItem } = await graphqlRequest<
    { tenantId: string; id: string },
    { mediaItem: MediaPreviewItem | null }
  >(
    `query MediaItemPreview($tenantId: UUID!, $id: UUID!) {
    mediaItem(tenantId: $tenantId, id: $id) { id tenantId mimeType filename originalName publicUrl }
  }`,
    { tenantId, id },
    undefined,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId }
  );
  if (
    mediaItem !== null &&
    (!mediaItem ||
      mediaItem.id !== id ||
      mediaItem.tenantId !== tenantId ||
      typeof mediaItem.originalName !== 'string' ||
      typeof mediaItem.filename !== 'string')
  ) {
    throw new Error('Unexpected Media item response.');
  }
  return mediaItem;
}
