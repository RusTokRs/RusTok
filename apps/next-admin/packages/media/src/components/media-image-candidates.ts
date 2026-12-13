/*
 * Copyright (c) 2026 RusTokRs.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 */

type MediaImageCandidate = {
  id: string;
  tenantId: string;
  mimeType: string;
  publicUrl: string;
};

/** Listing is only a selection hint. The receiving owner validates assignments. */
export function mediaImageCandidates<T extends MediaImageCandidate>(
  items: readonly T[],
  tenantId: string
): T[] {
  return items.filter((item) => {
    if (
      !item ||
      typeof item.id !== 'string' ||
      typeof item.tenantId !== 'string' ||
      typeof item.publicUrl !== 'string' ||
      typeof item.mimeType !== 'string'
    )
      return false;
    const url = item.publicUrl;
    return (
      item.tenantId.toLowerCase() === tenantId.toLowerCase() &&
      /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(item.id) &&
      item.id !== '00000000-0000-0000-0000-000000000000' &&
      item.mimeType.trim().toLowerCase().startsWith('image/') &&
      isMediaPublicUrl(url)
    );
  });
}

/** Owner delivery URLs only; empty/private keys and unsafe schemes are not links. */
export function isMediaPublicUrl(url: string): boolean {
  if (
    typeof url !== 'string' ||
    !url ||
    /[\s\\]/.test(url) ||
    Array.from(url).some((c) => c.charCodeAt(0) < 32 || c.charCodeAt(0) === 127)
  )
    return false;
  if (url.startsWith('/')) return !url.startsWith('//');
  if (!/^https?:\/\//.test(url)) return false;
  try {
    const parsed = new URL(url);
    return !!parsed.hostname && !parsed.username && !parsed.password;
  } catch {
    return false;
  }
}
