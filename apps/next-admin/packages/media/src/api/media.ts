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
  if (bytes < 0) return '0 B';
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

export async function listMedia(
  opts: GqlOpts = {},
  pagination: { page?: number; perPage?: number; publicImagesOnly?: boolean; filenameSearch?: string } = {}
): Promise<MediaListResponse> {
  const tenantId = requireTenantId(opts);
  const page = Math.max(1, pagination.page ?? 1);
  const limit = Math.min(100, Math.max(1, pagination.perPage ?? 24));
  const filenameSearch = pagination.filenameSearch?.trim();
  const data = await graphqlRequest<
    { tenantId: string; pagination: { offset: number; limit: number }; publicImagesOnly?: boolean; filenameSearch?: string },
    { media: MediaListResponse }
  >(
    MEDIA_LIST_QUERY,
    {
      tenantId,
      pagination: { offset: (page - 1) * limit, limit },
      ...(pagination.publicImagesOnly ? { publicImagesOnly: true } : {}),
      ...(filenameSearch ? { filenameSearch } : {}),
    },
    opts.token,
    opts.tenantSlug,
    { expectedSessionId: opts.expectedSessionId }
  );
  return data.media;
}

export async function mediaUsage(opts: GqlOpts = {}): Promise<MediaUsage> {
  const tenantId = requireTenantId(opts);
  const data = await graphqlRequest<
    { tenantId: string },
    { mediaUsage: MediaUsage }
  >(MEDIA_USAGE_QUERY, { tenantId }, opts.token, opts.tenantSlug, { expectedSessionId: opts.expectedSessionId });
  return data.mediaUsage;
}

export async function deleteMedia(
  id: string,
  opts: GqlOpts = {}
): Promise<boolean> {
  const tenantId = requireTenantId(opts);
  const data = await graphqlRequest<
    { tenantId: string; id: string },
    { deleteMedia: boolean }
  >(DELETE_MEDIA_MUTATION, { tenantId, id }, opts.token, opts.tenantSlug, { expectedSessionId: opts.expectedSessionId });
  return data.deleteMedia;
}
