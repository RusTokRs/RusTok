import { isCanonicalSessionId } from '@/shared/api/auth-session';

export type RoleTarget = { id: string; slug: string };
export type UserRoleChoice = RoleTarget & { displayName: string };

export function isUserRoleSlug(value: unknown): value is string {
  return typeof value === 'string' && /^[a-z0-9_-]{2,64}$/.test(value);
}

export function readUserRoleChoices(value: unknown): UserRoleChoice[] {
  if (!Array.isArray(value)) throw new Error('Invalid user role choices');
  const ids = new Set<string>();
  const slugs = new Set<string>();
  return value.map((choice: unknown) => {
    if (!choice || typeof choice !== 'object' || Array.isArray(choice)) {
      throw new Error('Invalid user role choice');
    }
    const { id, slug, displayName } = choice as Record<string, unknown>;
    if (
      !isCanonicalSessionId(id) ||
      !isUserRoleSlug(slug) ||
      typeof displayName !== 'string' ||
      displayName.trim().length === 0 ||
      ids.has(id) ||
      slugs.has(slug)
    ) {
      throw new Error('Invalid user role choice');
    }
    ids.add(id);
    slugs.add(slug);
    return { id, slug, displayName };
  });
}
