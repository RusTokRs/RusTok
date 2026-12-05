/**
 * Tracks the latest draft-preview request so a late response cannot replace
 * the result for a newer token, a cleared fragment, or an unmounted page.
 */
export class PreviewRequestGuard {
  private generation = 0;
  private activeKey: string | null = null;

  begin(requestKey: string): number | null {
    const normalized = requestKey.trim();
    if (!normalized || this.activeKey === normalized) return null;
    this.generation += 1;
    this.activeKey = normalized;
    return this.generation;
  }

  isCurrent(generation: number): boolean {
    return this.generation === generation;
  }

  complete(generation: number): void {
    if (this.isCurrent(generation)) this.activeKey = null;
  }

  invalidate(): void {
    this.generation += 1;
    this.activeKey = null;
  }
}

export function tokenFromPreviewHash(hash: string): string | null {
  const raw = hash.startsWith('#') ? hash.slice(1) : hash;
  if (!raw) return null;
  const token = new URLSearchParams(raw).get('token')?.trim();
  return token || null;
}
