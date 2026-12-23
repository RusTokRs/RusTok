// Media owns the existing multipart upload. Forum only selects the resulting
// asset after an author-scoped editor read confirms it is an eligible image.
const COVER_MAX_BYTES = 2 * 1024 * 1024;
const IMAGE_TYPES = ['image/png', 'image/jpeg', 'image/webp'];
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const NIL_UUID = '00000000-0000-0000-0000-000000000000';

function isMediaId(value: unknown): value is string {
  return typeof value === 'string' && UUID.test(value) && value !== NIL_UUID;
}

export function acceptsForumCoverFile(file: Pick<File, 'size' | 'type'>): boolean {
  return file.size > 0 && file.size <= COVER_MAX_BYTES && IMAGE_TYPES.includes(file.type);
}

export function readForumCoverUploadId(value: unknown): string {
  if (!value || typeof value !== 'object' ||
      !('id' in value) || !isMediaId(value.id) ||
      !('uploaded_by' in value) || !isMediaId(value.uploaded_by) ||
      !('owner_module' in value) || value.owner_module !== 'forum' ||
      !('mime_type' in value) || typeof value.mime_type !== 'string' ||
      !IMAGE_TYPES.includes(value.mime_type)) {
    throw new Error('Invalid Forum image upload receipt');
  }
  return value.id;
}

export async function uploadForumCoverImage(file: File, token: string, tenant: string): Promise<string> {
  if (!acceptsForumCoverFile(file) || !token || !tenant) throw new Error('Invalid Forum image upload');
  const body = new FormData();
  body.append('file', file, file.name);
  const response = await fetch('/api/media?module=forum', {
    method: 'POST',
    headers: { Authorization: 'Bearer ' + token, 'X-Tenant-Slug': tenant },
    body, mode: 'same-origin', credentials: 'omit', redirect: 'error', cache: 'no-store',
    signal: AbortSignal.timeout(30_000),
  });
  if (response.status !== 201 || response.redirected) throw new Error('Forum image upload was not confirmed');
  return readForumCoverUploadId(await response.json());
}
