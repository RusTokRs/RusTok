/**
 * Tracks the latest draft-preview request so a late response cannot replace
 * the result for a newer token, a cleared fragment, or an unmounted page.
 */
export class PreviewRequestGuard {
  private generation = 0;
  private activeToken: string | null = null;

  begin(token: string): number | null {
    const normalized = token.trim();
    if (!normalized || this.activeToken === normalized) return null;
    this.generation += 1;
    this.activeToken = normalized;
    return this.generation;
  }

  isCurrent(generation: number): boolean {
    return this.generation === generation;
  }

  complete(generation: number): void {
    if (this.isCurrent(generation)) this.activeToken = null;
  }

  invalidate(): void {
    this.generation += 1;
    this.activeToken = null;
  }
}

export function tokenFromPreviewHash(hash: string): string | null {
  const raw = hash.startsWith('#') ? hash.slice(1) : hash;
  if (!raw) return null;
  const token = new URLSearchParams(raw).get('token')?.trim();
  return token || null;
}
