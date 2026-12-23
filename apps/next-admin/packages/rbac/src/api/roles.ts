import { graphqlRequest } from '@/lib/graphql';

export interface GqlOpts {
  token?: string | null;
  tenantSlug?: string | null;
  tenantId?: string | null;
  expectedSessionId?: string | null;
}

// ---------- Types ----------

export interface RoleInfo {
  id?: string | null;
  grantSnapshot: string;
  metadataSnapshot: string;
  slug: string;
  displayName: string;
  description?: string | null;
  isSystem?: boolean;
  permissions: string[];
  /** Grants whose owning module is disabled for this tenant: persisted but not effective. */
  inactivePermissions?: string[];
}

export interface PlatformPermissionItem {
  id: string;
  resource: string;
  action: string;
  description?: string | null;
  /** Owning module slug when a module declares this permission. */
  moduleSlug?: string | null;
  /** Availability for this tenant: 'core' | 'enabled' | 'disabled'. */
  moduleStatus?: string;
}

export interface CreateRoleInput {
  name: string;
  slug: string;
  description?: string | null;
  permissions: string[];
}

export interface UpdateRoleInput {
  slug: string;
  roleId: string;
  name?: string | null;
  description?: string | null;
  permissions?: string[] | null;
  expectedGrantSnapshot?: string;
  expectedMetadataSnapshot?: string;
}

export interface RoleMutationPayload {
  success: true;
  role: RoleInfo & { id: string };
}

export interface DeleteRolePayload {
  success: boolean;
  roleId: string;
  slug: string;
}

export interface AssignUserRoleInput {
  userId: string;
  roleId: string;
  /** Slug of any tenant role (built-in or custom). */
  roleSlug: string;
}

export interface AssignUserRolePayload {
  success: boolean;
  userId: string;
  roleId: string;
  role: string;
}

// ---------- GraphQL ----------

const ROLE_FIELDS = `
    id
    grantSnapshot
    metadataSnapshot
    slug
    displayName
    description
    isSystem
    permissions
    inactivePermissions
`;
const PERMISSION_FIELDS = `
    id
    resource
    action
    description
    moduleSlug
    moduleStatus
`;

export const ROLES_QUERY = `
query Roles {
  roles {
    ${ROLE_FIELDS}
  }
}
`;

export const RBAC_OVERVIEW_QUERY = `
query RbacOverview {
  rbacRoleAssignmentHistoryAllowed
  rbacWriteCapabilities { manageRoleDefinitions assignUserRoles }
  roles { ${ROLE_FIELDS} }
  platformPermissions { ${PERMISSION_FIELDS} }
}
`;

export const CREATE_ROLE_MUTATION = `
mutation CreateRole($input: CreateRoleInput!) {
  createRole(input: $input) {
    success
    role {
      ${ROLE_FIELDS}
    }
  }
}
`;

export const UPDATE_ROLE_MUTATION = `
mutation UpdateRole($input: UpdateRoleInput!) {
  updateRole(input: $input) {
    success
    role {
      ${ROLE_FIELDS}
    }
  }
}
`;

export const DELETE_ROLE_MUTATION = `
mutation DeleteRole($slug: String!, $roleId: UUID!, $expectedGrantSnapshot: String!, $expectedMetadataSnapshot: String!) {
  deleteRole(slug: $slug, roleId: $roleId,
    expectedGrantSnapshot: $expectedGrantSnapshot, expectedMetadataSnapshot: $expectedMetadataSnapshot) {
    success
    roleId
    slug
  }
}
`;

export const ASSIGN_USER_ROLE_MUTATION = `
mutation AssignUserRole($input: AssignUserRoleInput!) {
  assignUserRole(input: $input) {
    success
    userId
    roleId
    role
  }
}
`;

// ---------- API functions ----------

export interface RbacWriteCapabilities {
  manageRoleDefinitions: boolean;
  assignUserRoles: boolean;
}

export interface RbacOverview {
  rbacRoleAssignmentHistoryAllowed: boolean;
  rbacWriteCapabilities: RbacWriteCapabilities;
  roles: RoleInfo[];
  platformPermissions: PlatformPermissionItem[];
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isNonBlank(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0;
}

function readPermissionKeys(value: unknown): Set<string> | null {
  if (!Array.isArray(value) || !value.every(isNonBlank)) return null;
  const keys = new Set(value);
  return keys.size === value.length ? keys : null;
}

// Owner normalization trims the last resource/action separator and treats
// the legacy "*" action as "manage". Compare sets, not transport ordering.
function matchesRequestedGrants(
  role: RoleInfo,
  requested: readonly string[]
): boolean {
  const expected = new Set<string>();
  for (const name of requested) {
    const separator = name.lastIndexOf(':');
    if (separator <= 0) return false;
    const resource = name.slice(0, separator).trim();
    const action = name.slice(separator + 1).trim();
    if (!resource || !action) return false;
    expected.add(resource + ':' + (action === '*' ? 'manage' : action));
  }
  return (
    role.permissions.length === expected.size &&
    role.permissions.every((name) => expected.has(name))
  );
}

function isPersistedRole(value: unknown): value is RoleInfo & { id: string } {
  if (
    !isRecord(value) ||
    !isRoleId(value.id) ||
    !isNonBlank(value.slug) ||
    !isNonBlank(value.grantSnapshot) ||
    !isNonBlank(value.metadataSnapshot) ||
    typeof value.displayName !== 'string' ||
    (value.description != null && typeof value.description !== 'string') ||
    typeof value.isSystem !== 'boolean'
  ) {
    return false;
  }
  const grants = readPermissionKeys(value.permissions);
  const inactive = readPermissionKeys(value.inactivePermissions);
  return (
    !!grants && !!inactive && [...inactive].every((key) => grants.has(key))
  );
}

function isRoleCatalog(value: unknown): value is RoleInfo[] {
  if (!Array.isArray(value)) return false;
  const ids = new Set<string>();
  const slugs = new Set<string>();
  return value.every((role: unknown) => {
    if (!isPersistedRole(role)) return false;
    const id = role.id.toLowerCase();
    if (ids.has(id) || slugs.has(role.slug)) return false;
    ids.add(id);
    slugs.add(role.slug);
    return true;
  });
}

function isPermissionCatalog(
  value: unknown
): value is PlatformPermissionItem[] {
  if (!Array.isArray(value)) return false;
  const ids = new Set<string>();
  return value.every((item: unknown) => {
    if (
      !isRecord(item) ||
      !isNonBlank(item.id) ||
      !isNonBlank(item.resource) ||
      !isNonBlank(item.action) ||
      (item.description != null && typeof item.description !== 'string') ||
      (item.moduleSlug != null && !isNonBlank(item.moduleSlug)) ||
      (item.moduleStatus !== 'core' &&
        item.moduleStatus !== 'enabled' &&
        item.moduleStatus !== 'disabled') ||
      ids.has(item.id)
    ) {
      return false;
    }
    ids.add(item.id);
    return true;
  });
}

export async function loadRbacOverview(
  opts: GqlOpts = {}
): Promise<RbacOverview> {
  const data = await graphqlRequest<undefined, unknown>(
    RBAC_OVERVIEW_QUERY,
    undefined,
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  if (
    !isRecord(data) ||
    !isRoleCatalog(data.roles) ||
    !isPermissionCatalog(data.platformPermissions) ||
    typeof data.rbacRoleAssignmentHistoryAllowed !== 'boolean' ||
    !isRecord(data.rbacWriteCapabilities) ||
    typeof data.rbacWriteCapabilities.manageRoleDefinitions !== 'boolean' ||
    typeof data.rbacWriteCapabilities.assignUserRoles !== 'boolean'
  ) {
    throw new Error('Invalid RBAC overview');
  }
  return {
    roles: data.roles,
    platformPermissions: data.platformPermissions,
    rbacRoleAssignmentHistoryAllowed: data.rbacRoleAssignmentHistoryAllowed,
    rbacWriteCapabilities: {
      manageRoleDefinitions: data.rbacWriteCapabilities.manageRoleDefinitions,
      assignUserRoles: data.rbacWriteCapabilities.assignUserRoles
    }
  };
}

interface DeleteRoleResponse {
  deleteRole: DeleteRolePayload;
}

interface AssignUserRoleResponse {
  assignUserRole: AssignUserRolePayload;
}

const ASSIGNABLE_USER_ROLES_QUERY = `
query AssignableUserRoles($userId: UUID!) {
  assignableUserRoles(userId: $userId) { id slug displayName }
}
`;

export interface AssignableRole {
  id: string;
  slug: string;
  displayName: string;
}

function isAssignableRoleList(value: unknown): value is AssignableRole[] {
  if (!Array.isArray(value)) return false;
  const ids = new Set<string>();
  const slugs = new Set<string>();
  return value.every((role: unknown) => {
    if (
      !isRecord(role) ||
      !isRoleId(role.id) ||
      !isNonBlank(role.slug) ||
      role.slug !== role.slug.trim() ||
      !isNonBlank(role.displayName)
    ) {
      return false;
    }
    const id = role.id.toLowerCase();
    if (ids.has(id) || slugs.has(role.slug)) return false;
    ids.add(id);
    slugs.add(role.slug);
    return true;
  });
}

export async function listAssignableUserRoles(
  userId: string,
  opts: GqlOpts
): Promise<AssignableRole[]> {
  if (!isRoleId(userId)) throw new Error('User ID must be a non-nil UUID');
  const data = await graphqlRequest<{ userId: string }, unknown>(
    ASSIGNABLE_USER_ROLES_QUERY,
    { userId },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  if (!isRecord(data) || !isAssignableRoleList(data.assignableUserRoles)) {
    throw new Error('Invalid assignment role choices');
  }
  return data.assignableUserRoles;
}

export async function listRoles(opts: GqlOpts = {}): Promise<RoleInfo[]> {
  const data = await graphqlRequest<Record<string, never>, unknown>(
    ROLES_QUERY,
    {},
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  if (!isRecord(data) || !isRoleCatalog(data.roles)) {
    throw new Error('Invalid tenant role catalog');
  }
  return data.roles;
}

export async function createRole(
  input: CreateRoleInput,
  opts: GqlOpts = {}
): Promise<RoleMutationPayload> {
  const cleanName = input.name?.trim();
  if (!cleanName) {
    throw new Error('Role name is required');
  }
  const cleanSlug = input.slug?.trim().toLowerCase();
  if (!cleanSlug || cleanSlug.length < 2) {
    throw new Error('Role slug must be at least 2 characters');
  }
  const reserved = ['super_admin', 'admin', 'manager', 'customer'];
  if (reserved.includes(cleanSlug)) {
    throw new Error(`'${cleanSlug}' is a reserved platform built-in role slug`);
  }
  const payload: CreateRoleInput = {
    name: cleanName,
    slug: cleanSlug,
    description: input.description?.trim() || null,
    permissions: input.permissions ?? []
  };
  const data = await graphqlRequest<{ input: CreateRoleInput }, unknown>(
    CREATE_ROLE_MUTATION,
    { input: payload },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  const receipt = isRecord(data) ? data.createRole : undefined;
  if (
    !isRecord(receipt) ||
    receipt.success !== true ||
    !isPersistedRole(receipt.role) ||
    receipt.role.slug !== cleanSlug ||
    receipt.role.isSystem !== false ||
    !matchesRequestedGrants(receipt.role, payload.permissions)
  ) {
    throw new Error('Role creation was not confirmed for the requested slug and grants');
  }
  return { success: true, role: receipt.role };
}

const UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const NIL_UUID = '00000000-0000-0000-0000-000000000000';

function isRoleId(value: unknown): value is string {
  return (
    typeof value === 'string' && UUID_PATTERN.test(value) && value !== NIL_UUID
  );
}

function requireRoleId(value: string): string {
  const roleId = value?.trim().toLowerCase();
  if (!isRoleId(roleId)) {
    throw new Error('Role ID must be a non-nil UUID');
  }
  return roleId;
}

export async function updateRole(
  input: UpdateRoleInput,
  opts: GqlOpts = {}
): Promise<RoleMutationPayload> {
  const cleanSlug = input.slug?.trim().toLowerCase();
  if (!cleanSlug) {
    throw new Error('Role slug is required');
  }
  const cleanName =
    input.name !== undefined ? (input.name?.trim() ?? '') : undefined;
  if (cleanName !== undefined && cleanName.length === 0) {
    throw new Error('Role name cannot be empty');
  }
  const roleId = requireRoleId(input.roleId);
  const permissions =
    cleanSlug === 'super_admin' ? undefined : (input.permissions ?? undefined);
  const grantSnapshot = input.expectedGrantSnapshot;
  if (permissions !== undefined && !grantSnapshot) {
    throw new Error('Reopen the role before changing its permissions');
  }
  const editsMetadata =
    cleanName !== undefined || input.description !== undefined;
  if (editsMetadata && !input.expectedMetadataSnapshot) {
    throw new Error('Reopen the role before changing its name or description');
  }
  const payload: UpdateRoleInput = {
    slug: cleanSlug,
    roleId,
    name: cleanName,
    description:
      input.description !== undefined
        ? input.description === null
          ? null
          : input.description.trim() || null
        : undefined,
    permissions,
    ...(permissions !== undefined && { expectedGrantSnapshot: grantSnapshot }),
    ...(editsMetadata && {
      expectedMetadataSnapshot: input.expectedMetadataSnapshot
    })
  };
  const data = await graphqlRequest<{ input: UpdateRoleInput }, unknown>(
    UPDATE_ROLE_MUTATION,
    { input: payload },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  const receipt = isRecord(data) ? data.updateRole : undefined;
  if (
    !isRecord(receipt) ||
    receipt.success !== true ||
    !isPersistedRole(receipt.role) ||
    receipt.role.slug !== cleanSlug ||
    receipt.role.id.toLowerCase() !== roleId ||
    (permissions !== undefined &&
      !matchesRequestedGrants(receipt.role, permissions))
  ) {
    throw new Error('Role update was not confirmed for the requested identity and grants');
  }
  return { success: true, role: receipt.role };
}

export interface DeleteRoleConfirmation {
  slug: string;
  roleId: string;
  expectedGrantSnapshot: string;
  expectedMetadataSnapshot: string;
}

export async function deleteRole(
  confirmation: DeleteRoleConfirmation,
  opts: GqlOpts = {}
): Promise<DeleteRolePayload> {
  const cleanSlug = confirmation.slug?.trim().toLowerCase();
  if (!cleanSlug) {
    throw new Error('Role slug is required');
  }
  if (cleanSlug === 'super_admin') {
    throw new Error("Cannot delete protected system role 'super_admin'");
  }
  const cleanId = requireRoleId(confirmation.roleId);
  const { expectedGrantSnapshot, expectedMetadataSnapshot } = confirmation;
  if (!expectedGrantSnapshot || !expectedMetadataSnapshot) {
    throw new Error('Reload the role list and confirm deletion again');
  }
  const data = await graphqlRequest<DeleteRoleConfirmation, DeleteRoleResponse>(
    DELETE_ROLE_MUTATION,
    {
      slug: cleanSlug,
      roleId: cleanId,
      expectedGrantSnapshot,
      expectedMetadataSnapshot
    },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  const receipt = data.deleteRole;
  if (
    receipt?.success !== true ||
    receipt.slug !== cleanSlug ||
    typeof receipt.roleId !== 'string' ||
    receipt.roleId.toLowerCase() !== cleanId
  ) {
    throw new Error(
      'Role deletion was not confirmed for the requested identity'
    );
  }
  return receipt;
}

export async function assignUserRole(
  input: AssignUserRoleInput,
  opts: GqlOpts = {}
): Promise<AssignUserRolePayload> {
  const cleanUserId = input.userId?.trim();
  if (!cleanUserId) {
    throw new Error('User ID is required');
  }
  if (!UUID_PATTERN.test(cleanUserId) || cleanUserId === NIL_UUID) {
    throw new Error('User ID must be a valid UUID');
  }
  const cleanRoleSlug = input.roleSlug?.trim().toLowerCase();
  if (!cleanRoleSlug) {
    throw new Error('Role slug is required');
  }
  if (!/^[a-z0-9_-]{2,64}$/.test(cleanRoleSlug)) {
    throw new Error(
      'Role slug must be 2–64 letters, digits, underscores or hyphens'
    );
  }
  const roleId = requireRoleId(input.roleId);
  const payload = {
    userId: cleanUserId,
    roleId,
    roleSlug: cleanRoleSlug
  };
  const data = await graphqlRequest<
    { input: AssignUserRoleInput },
    AssignUserRoleResponse
  >(
    ASSIGN_USER_ROLE_MUTATION,
    { input: payload },
    opts.token,
    opts.tenantSlug,
    { tenantId: opts.tenantId, expectedSessionId: opts.expectedSessionId }
  );
  const result = data.assignUserRole;
  if (
    result?.success !== true ||
    typeof result.userId !== 'string' ||
    result.userId.toLowerCase() !== cleanUserId.toLowerCase() ||
    result.role !== cleanRoleSlug ||
    typeof result.roleId !== 'string' ||
    result.roleId.toLowerCase() !== roleId
  ) {
    throw new Error('Role assignment was not confirmed');
  }
  return result;
}
