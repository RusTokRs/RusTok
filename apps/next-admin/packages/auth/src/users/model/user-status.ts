export const USER_DIRECTORY_STATUSES = [
  'ACTIVE',
  'INACTIVE',
  'BANNED'
] as const;

export function parseUserDirectoryStatus(raw: string | null) {
  const status = raw?.trim().toUpperCase();
  return USER_DIRECTORY_STATUSES.find((value) => value === status);
}
