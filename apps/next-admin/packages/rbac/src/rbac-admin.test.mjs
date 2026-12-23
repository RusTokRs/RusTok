/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { compileFunction } from 'node:vm';

// Load api/roles.ts by injecting mock graphqlRequest
const apiSource = readFileSync(
  new URL('./api/roles.ts', import.meta.url),
  'utf8'
);
const cleanApiSource = stripTypeScriptTypes(
  apiSource
    .replace("import { graphqlRequest } from '@/lib/graphql';", '')
    .replaceAll('export ', '')
);

const createApiModule = (mockGraphqlRequest) => {
  const exports = {};
  compileFunction(
    `${cleanApiSource}\nObject.assign(exports, {
      ROLES_QUERY,
      RBAC_OVERVIEW_QUERY,
      CREATE_ROLE_MUTATION,
      UPDATE_ROLE_MUTATION,
      DELETE_ROLE_MUTATION,
      ASSIGN_USER_ROLE_MUTATION,
      listRoles,
      loadRbacOverview,
      listAssignableUserRoles,
      createRole,
      updateRole,
      deleteRole,
      assignUserRole
    });`,
    ['graphqlRequest', 'exports']
  )(mockGraphqlRequest, exports);
  return exports;
};

// The presenter accepts the shared client's typed errors, not arbitrary Error objects.
const mutationErrorSource = readFileSync(
  new URL('./api/mutation-error.ts', import.meta.url),
  'utf8'
);
const { roleMutationFailureDetail, GraphqlError, AdminGraphqlGatewayError } =
  (() => {
    class GraphqlError extends Error {}
    class AdminGraphqlGatewayError extends GraphqlError {}
    const exports = {};
    compileFunction(
      stripTypeScriptTypes(
        mutationErrorSource
          .replace(
            "import { AdminGraphqlGatewayError, GraphqlError } from '@/lib/graphql';",
            ''
          )
          .replace('export function', 'function')
      ) + '\nexports.roleMutationFailureDetail = roleMutationFailureDetail;',
      ['AdminGraphqlGatewayError', 'GraphqlError', 'exports']
    )(AdminGraphqlGatewayError, GraphqlError, exports);
    return { ...exports, GraphqlError, AdminGraphqlGatewayError };
  })();

// Load nav.ts by stripping type import
const navSource = readFileSync(new URL('./nav.ts', import.meta.url), 'utf8');
const cleanNavSource = stripTypeScriptTypes(
  navSource
    .replace("import type { NavItem } from '@/types';", '')
    .replace("import { RBAC_ROLES_PATH } from '@/shared/lib/rbac-history-route';", '')
    .replaceAll('export ', '')
);
const routeSource = readFileSync(
  new URL('../../../src/shared/lib/rbac-history-route.ts', import.meta.url), 'utf8'
);
const rolesPath = /export const RBAC_ROLES_PATH = '([^']+)'/.exec(routeSource)?.[1];
assert.ok(rolesPath, 'the shared role history route must publish the RBAC path');
const navModule = {};
compileFunction(`${cleanNavSource}\nnavModule.rbacNavItems = rbacNavItems;`, [
  'navModule', 'RBAC_ROLES_PATH'
])(navModule, rolesPath);
const { rbacNavItems } = navModule;

test('role dialogs show owner refusals but not private or unconfirmed errors', () => {
  const marker = 'internal service detail';
  const ownerError = (code, detail = marker, outcome) =>
    Object.assign(new GraphqlError(detail), { code, outcome });
  for (const code of [
    'BAD_USER_INPUT',
    'CONFLICT',
    'NOT_FOUND',
    'PERMISSION_DENIED'
  ]) {
    assert.equal(
      roleMutationFailureDetail(ownerError(code, 'Reload the role')),
      'Reload the role'
    );
  }
  for (const hidden of [
    new Error(marker),
    ownerError('INTERNAL_ERROR'),
    ownerError(undefined),
    ownerError('CONFLICT', marker, 'unknown'),
    ownerError('BAD_USER_INPUT', '  '),
    Object.assign(new AdminGraphqlGatewayError(marker), {
      code: 'BAD_USER_INPUT'
    }),
    { code: 'PERMISSION_DENIED', message: marker }
  ]) {
    assert.equal(roleMutationFailureDetail(hidden), null);
  }
});

test('rbacNavItems specifies correct dashboard route, shortcut, and owner read capability', () => {
  assert.equal(rbacNavItems.length, 1);
  const root = rbacNavItems[0];
  assert.equal(root.title, 'Access Control');
  assert.deepEqual(root.access, { capability: 'rbac.read' });
  assert.equal(root.items.length, 1);
  const sub = root.items[0];
  assert.equal(sub.title, 'Roles & Permissions');
  assert.equal(sub.url, '/dashboard/roles');
  assert.deepEqual(sub.shortcut, ['r', 'p']);
});

test('GraphQL queries and mutations expose required RBAC schema types and operations', () => {
  const api = createApiModule(async () => ({}));
  assert.match(api.ROLES_QUERY, /query Roles/);
  assert.match(
    api.ROLES_QUERY,
    /slug[\s\S]+displayName[\s\S]+permissions[\s\S]+inactivePermissions/
  );
  assert.match(api.RBAC_OVERVIEW_QUERY, /query RbacOverview/);
  assert.match(
    api.RBAC_OVERVIEW_QUERY,
    /resource[\s\S]+action[\s\S]+moduleSlug[\s\S]+moduleStatus/
  );
  assert.match(
    api.CREATE_ROLE_MUTATION,
    /mutation CreateRole\(\$input: CreateRoleInput!\)/
  );
  assert.match(
    api.UPDATE_ROLE_MUTATION,
    /mutation UpdateRole\(\$input: UpdateRoleInput!\)/
  );
  assert.match(
    api.DELETE_ROLE_MUTATION,
    /mutation DeleteRole\(\$slug: String!, \$roleId: UUID!, \$expectedGrantSnapshot: String!, \$expectedMetadataSnapshot: String!\)/
  );
  assert.match(
    api.ASSIGN_USER_ROLE_MUTATION,
    /mutation AssignUserRole\(\$input: AssignUserRoleInput!\)/
  );
});

const persistedRoleReceipt = (patch = {}) => ({
  id: '11111111-1111-4111-8111-111111111111',
  slug: 'editor',
  displayName: 'Editor',
  isSystem: false,
  grantSnapshot: 'grant-snapshot',
  metadataSnapshot: 'metadata-snapshot',
  permissions: [],
  inactivePermissions: [],
  ...patch
});

test('createRole validates input bounds and rejects reserved system role slugs', async () => {
  let capturedVars = null;
  const api = createApiModule(async (query, vars) => {
    capturedVars = vars;
    return {
      createRole: {
        success: true,
        role: persistedRoleReceipt({
          slug: vars.input.slug,
          displayName: vars.input.name,
          permissions: vars.input.permissions
        })
      }
    };
  });

  // Rejects empty or whitespace name
  await assert.rejects(
    async () =>
      api.createRole({ name: '', slug: 'moderator', permissions: [] }),
    /Role name is required/
  );
  await assert.rejects(
    async () =>
      api.createRole({ name: '   ', slug: 'moderator', permissions: [] }),
    /Role name is required/
  );

  // Rejects short slug
  await assert.rejects(
    async () => api.createRole({ name: 'Editor', slug: 'e', permissions: [] }),
    /Role slug must be at least 2 characters/
  );

  // Rejects reserved built-in slugs
  for (const reserved of ['super_admin', 'admin', 'manager', 'customer']) {
    await assert.rejects(
      async () =>
        api.createRole({ name: 'My Role', slug: reserved, permissions: [] }),
      new RegExp(`'${reserved}' is a reserved platform built-in role slug`)
    );
  }

  // Successfully normalizes valid input
  const res = await api.createRole({
    name: '  Content Moderator  ',
    slug: '  CONTENT_MODERATOR  ',
    description: '  Handles forum flags  ',
    permissions: ['forum:read', 'forum:moderate']
  });

  assert.equal(res.success, true);
  assert.deepEqual(capturedVars, {
    input: {
      name: 'Content Moderator',
      slug: 'content_moderator',
      description: 'Handles forum flags',
      permissions: ['forum:read', 'forum:moderate']
    }
  });
});

test('createRole only accepts an owner receipt for a persisted role matching the requested slug', async () => {
  const role = persistedRoleReceipt();
  for (const createRole of [
    null,
    { success: false, role },
    { success: true },
    ...[
      { slug: 'another-role' },
      { id: '00000000-0000-0000-0000-000000000000' },
      { grantSnapshot: '' },
      { metadataSnapshot: undefined },
      { permissions: ['users:read', 'users:read'] },
      { inactivePermissions: undefined },
      { isSystem: true }
    ].map((patch) => ({ success: true, role: { ...role, ...patch } }))
  ]) {
    const api = createApiModule(async () => ({ createRole }));
    await assert.rejects(
      () => api.createRole({ name: 'Editor', slug: 'editor', permissions: [] }),
      /Role creation was not confirmed/
    );
  }
});

test('target-specific role choices preserve empty results and reject incoherent rows', async () => {
  const userId = 'ffffffff-ffff-4fff-8fff-ffffffffffff';
  const role = {
    id: 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
    slug: 'editor',
    displayName: 'Editor'
  };
  const opts = {
    tenantSlug: 'acme',
    tenantId: 'tenant',
    expectedSessionId: 'session'
  };
  const read = (choices) =>
    createApiModule(async (_query, variables, _token, tenant, scope) => {
      assert.deepEqual(variables, { userId });
      assert.equal(tenant, 'acme');
      assert.deepEqual(scope, {
        tenantId: 'tenant',
        expectedSessionId: 'session'
      });
      return { assignableUserRoles: choices };
    }).listAssignableUserRoles(userId, opts);
  assert.deepEqual(await read([]), []);
  assert.deepEqual(await read([role]), [role]);

  for (const malformed of [
    null,
    [null],
    [{ ...role, id: '00000000-0000-0000-0000-000000000000' }],
    [{ ...role, slug: ' editor' }],
    [{ ...role, displayName: ' ' }],
    [role, { ...role, id: role.id.toUpperCase(), slug: 'moderator' }],
    [role, { ...role, id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb' }]
  ]) {
    await assert.rejects(
      () => read(malformed),
      /Invalid assignment role choices/
    );
  }
  const api = createApiModule(async () =>
    assert.fail('must not dispatch for a nil target')
  );
  await assert.rejects(
    () =>
      api.listAssignableUserRoles('00000000-0000-0000-0000-000000000000', opts),
    /User ID must be a non-nil UUID/
  );
});

test('assignment catalog preserves an authoritative empty list and rejects malformed reads', async () => {
  const catalog = (roles) => createApiModule(async () => ({ roles }));
  assert.deepEqual(await catalog([]).listRoles(), []);
  for (const malformed of [undefined, null, {}, 'admin']) {
    await assert.rejects(
      () => catalog(malformed).listRoles(),
      /Invalid tenant role catalog/
    );
  }
});

test('RBAC overview accepts an authoritative empty catalog without a second read', async () => {
  let calls = 0;
  const api = createApiModule(async (query) => {
    assert.equal(query, api.RBAC_OVERVIEW_QUERY);
    calls += 1;
    return {
      roles: [],
      platformPermissions: [],
      rbacRoleAssignmentHistoryAllowed: false,
      rbacWriteCapabilities: {
        manageRoleDefinitions: false,
        assignUserRoles: false
      }
    };
  });
  assert.deepEqual(await api.loadRbacOverview(), {
    roles: [],
    platformPermissions: [],
    rbacRoleAssignmentHistoryAllowed: false,
    rbacWriteCapabilities: {
      manageRoleDefinitions: false,
      assignUserRoles: false
    }
  });
  assert.equal(calls, 1);
  const view = readFileSync(
    new URL('./components/rbac-view.tsx', import.meta.url),
    'utf8'
  );
  assert.doesNotMatch(view, /listRoles|listPlatformPermissions|useEffect/);
});

test('RBAC overview does not infer assignment from role-definition management', async () => {
  const api = createApiModule(async () => ({
    roles: [],
    platformPermissions: [],
    rbacRoleAssignmentHistoryAllowed: false,
    rbacWriteCapabilities: {
      manageRoleDefinitions: true,
      assignUserRoles: false
    }
  }));
  assert.deepEqual((await api.loadRbacOverview()).rbacWriteCapabilities, {
    manageRoleDefinitions: true,
    assignUserRoles: false
  });
});

test('RBAC overview rejects malformed role rows, permissions and write flags', async () => {
  const role = {
    id: '11111111-1111-4111-8111-111111111111',
    slug: 'support',
    displayName: 'Support',
    isSystem: false,
    grantSnapshot: 'grants',
    metadataSnapshot: 'metadata',
    permissions: ['users:read'],
    inactivePermissions: []
  };
  const receipt = {
    roles: [role],
    platformPermissions: [
      {
        id: 'users:read',
        resource: 'users',
        action: 'read',
        moduleStatus: 'core'
      }
    ],
    rbacRoleAssignmentHistoryAllowed: false,
    rbacWriteCapabilities: {
      manageRoleDefinitions: true,
      assignUserRoles: false
    }
  };
  const overview = (payload) =>
    createApiModule(async () => payload).loadRbacOverview();
  assert.deepEqual(await overview(receipt), receipt);
  for (const override of [
    { roles: [null] },
    { roles: [{ ...role, id: '00000000-0000-0000-0000-000000000000' }] },
    { roles: [{ ...role, grantSnapshot: ' ' }] },
    { roles: [{ ...role, inactivePermissions: undefined }] },
    { roles: [{ ...role, inactivePermissions: ['settings:manage'] }] },
    { roles: [role, { ...role, slug: 'moderator' }] },
    { roles: [role, { ...role, id: '22222222-2222-4222-8222-222222222222' }] },
    {
      platformPermissions: [
        ...receipt.platformPermissions,
        ...receipt.platformPermissions
      ]
    },
    {
      platformPermissions: [
        { ...receipt.platformPermissions[0], moduleStatus: 'unknown' }
      ]
    },
    { rbacRoleAssignmentHistoryAllowed: undefined },
    {
      rbacWriteCapabilities: {
        manageRoleDefinitions: true,
        assignUserRoles: 'true'
      }
    }
  ]) {
    await assert.rejects(
      () => overview({ ...receipt, ...override }),
      /Invalid RBAC overview/
    );
  }
});

test('updateRole validates slug and preserves super_admin permission immutability', async () => {
  let capturedVars = null;
  const api = createApiModule(async (query, vars) => {
    capturedVars = vars;
    return {
      updateRole: {
        success: true,
        role: persistedRoleReceipt({
          id: vars.input.roleId,
          slug: vars.input.slug,
          displayName: vars.input.name ?? '',
          permissions: vars.input.permissions ?? []
        })
      }
    };
  });

  await assert.rejects(
    async () => api.updateRole({ slug: '   ' }),
    /Role slug is required/
  );

  // When updating super_admin, permissions MUST be undefined to prevent revoking root permissions
  await api.updateRole({
    slug: 'super_admin',
    roleId: '11111111-1111-4111-8111-111111111111',
    name: 'Root Administrator',
    expectedMetadataSnapshot: 'opened-metadata',
    permissions: [] // Attempting to clear permissions
  });
  assert.equal(capturedVars.input.permissions, undefined);
  assert.equal(capturedVars.input.name, 'Root Administrator');

  // Normal custom role update preserves permissions
  await api.updateRole({
    slug: 'moderator',
    roleId: '11111111-1111-4111-8111-111111111111',
    name: 'Lead Moderator',
    expectedMetadataSnapshot: 'opened-metadata',
    permissions: ['content:delete'],
    expectedGrantSnapshot:
      '11111111-1111-4111-8111-111111111111:9223372036854775807'
  });
  assert.deepEqual(capturedVars.input.permissions, ['content:delete']);
  assert.equal(
    capturedVars.input.expectedGrantSnapshot,
    '11111111-1111-4111-8111-111111111111:9223372036854775807'
  );
  await assert.rejects(
    () =>
      api.updateRole({
        slug: 'moderator',
        roleId: '11111111-1111-4111-8111-111111111111',
        permissions: []
      }),
    /Reopen the role/
  );
});

test('updateRole rejects blank name and preserves explicit null description clearing', async () => {
  let capturedVars = null;
  const api = createApiModule(async (_query, vars) => {
    capturedVars = vars;
    return {
      updateRole: {
        success: true,
        role: persistedRoleReceipt({
          id: vars.input.roleId,
          slug: vars.input.slug,
          displayName: vars.input.name ?? '',
          permissions: vars.input.permissions ?? []
        })
      }
    };
  });

  await assert.rejects(
    async () => api.updateRole({ slug: 'editor', name: '   ' }),
    /Role name cannot be empty/
  );

  await api.updateRole({
    slug: 'editor',
    roleId: '11111111-1111-4111-8111-111111111111',
    name: '  Content Editor  ',
    expectedMetadataSnapshot: 'opened-metadata',
    description: '   '
  });
  assert.deepEqual(capturedVars?.input, {
    slug: 'editor',
    roleId: '11111111-1111-4111-8111-111111111111',
    name: 'Content Editor',
    description: null,
    permissions: undefined,
    expectedMetadataSnapshot: 'opened-metadata'
  });
});

test('updateRole requires the opened metadata snapshot when clearing a description', async () => {
  const roleId = '123e4567-e89b-12d3-a456-426614174000';
  const api = createApiModule(async () =>
    assert.fail('must not send an unbound edit')
  );
  await assert.rejects(
    () => api.updateRole({ slug: 'editor', roleId, description: null }),
    /Reopen the role/
  );
});

test('updateRole rejects missing identity or a receipt for a different role', async () => {
  const roleId = '123e4567-e89b-12d3-a456-426614174000';
  let calls = 0;
  const api = createApiModule(async () => {
    calls += 1;
    return { updateRole: { success: true, role: persistedRoleReceipt() } };
  });
  await assert.rejects(
    () => api.updateRole({ slug: 'editor', name: 'Updated' }),
    /Role ID must be/
  );
  assert.equal(calls, 0);
  await assert.rejects(
    () =>
      api.updateRole({
        slug: 'editor',
        roleId,
        name: 'Updated',
        expectedMetadataSnapshot: 'opened-metadata'
      }),
    /not confirmed/
  );
  assert.equal(calls, 1);
});

test('roles-page fails closed without hardcoded fallback permissions and permissions-table is localized', async () => {
  const { readFileSync } = await import('node:fs');
  const rolesPageSource = readFileSync(
    new URL('./pages/roles-page.tsx', import.meta.url),
    'utf8'
  );
  assert.equal(rolesPageSource.includes('FALLBACK_SYSTEM_ROLES'), false);
  assert.equal(rolesPageSource.includes('content:manage'), false);

  const assignDialogSource = readFileSync(
    new URL('./components/assign-role-dialog.tsx', import.meta.url),
    'utf8'
  );
  assert.equal(assignDialogSource.includes("t('btn.cancel')"), false);
  assert.equal(assignDialogSource.includes("t('btn-cancel')"), true);
});

test('updateRole does not apply a matching identity without a complete owner receipt', async () => {
  const role = persistedRoleReceipt();
  const draft = {
    slug: role.slug,
    roleId: role.id,
    name: 'Updated',
    expectedMetadataSnapshot: 'opened'
  };
  for (const patch of [
    { grantSnapshot: ' ' },
    { metadataSnapshot: undefined },
    { inactivePermissions: ['users:manage'] },
    { permissions: null },
    { isSystem: undefined }
  ]) {
    const api = createApiModule(async () => ({
      updateRole: { success: true, role: { ...role, ...patch } }
    }));
    await assert.rejects(
      () => api.updateRole(draft),
      /Role update was not confirmed/
    );
  }
});

test('deleteRole binds the requested identity and protects super_admin', async () => {
  const roleId = '123e4567-e89b-12d3-a456-426614174000';
  const intent = {
    slug: 'custom_role',
    roleId,
    expectedGrantSnapshot: 'opened-grants',
    expectedMetadataSnapshot: 'opened-metadata'
  };
  let capturedVars = null;
  const api = createApiModule(async (_query, vars) => {
    capturedVars = vars;
    return {
      deleteRole: { success: true, slug: vars.slug, roleId: vars.roleId }
    };
  });

  await assert.rejects(
    () => api.deleteRole({ ...intent, slug: '' }),
    /Role slug is required/
  );
  for (const slug of ['super_admin', '  SUPER_ADMIN  ']) {
    await assert.rejects(
      () => api.deleteRole({ ...intent, slug }),
      /Cannot delete protected system role/
    );
  }
  for (const invalid of [
    '',
    'not-a-uuid',
    '00000000-0000-0000-0000-000000000000'
  ]) {
    await assert.rejects(
      () => api.deleteRole({ ...intent, roleId: invalid }),
      /Role ID must be a non-nil UUID/
    );
  }
  await assert.rejects(
    () => api.deleteRole({ ...intent, expectedMetadataSnapshot: '' }),
    /confirm deletion again/
  );
  assert.equal(capturedVars, null);

  const res = await api.deleteRole({ ...intent, roleId: roleId.toUpperCase() });
  assert.equal(res.success, true);
  assert.deepEqual(capturedVars, intent);

  for (const deleteRole of [
    { ...res, success: false },
    { ...res, slug: 'other' },
    { ...res, roleId: '11111111-1111-4111-8111-111111111111' }
  ]) {
    const unconfirmed = createApiModule(async () => ({ deleteRole }));
    await assert.rejects(() => unconfirmed.deleteRole(intent), /not confirmed/);
  }
});

test('assignUserRole validates the user, role UUID and role slug', async () => {
  const roleId = '11111111-1111-4111-8111-111111111111';
  let capturedVars = null;
  const api = createApiModule(async (query, vars) => {
    capturedVars = vars;
    return {
      assignUserRole: {
        success: true,
        userId: vars.input.userId,
        roleId: vars.input.roleId,
        role: vars.input.roleSlug
      }
    };
  });

  await assert.rejects(
    async () => api.assignUserRole({ userId: '', roleSlug: 'manager' }),
    /User ID is required/
  );

  await assert.rejects(
    async () =>
      api.assignUserRole({ userId: 'not-a-valid-uuid', roleSlug: 'manager' }),
    /User ID must be a valid UUID/
  );

  await assert.rejects(
    async () =>
      api.assignUserRole({
        userId: '123e4567-e89b-12d3-a456-426614174000',
        roleSlug: '   '
      }),
    /Role slug is required/
  );

  await assert.rejects(
    () =>
      api.assignUserRole({
        userId: '00000000-0000-0000-0000-000000000000',
        roleSlug: 'manager'
      }),
    /User ID must be a valid UUID/
  );
  for (const roleSlug of ['a', 'role:manager', 'x'.repeat(65)]) {
    await assert.rejects(
      () =>
        api.assignUserRole({
          userId: '123e4567-e89b-12d3-a456-426614174000',
          roleSlug
        }),
      /Role slug must be/
    );
  }
  await assert.rejects(
    () =>
      api.assignUserRole({
        userId: '123e4567-e89b-12d3-a456-426614174000',
        roleSlug: 'manager'
      }),
    /Role ID must be/
  );
  assert.equal(capturedVars, null);

  const validUuid = '123e4567-e89b-12d3-a456-426614174000';
  const res = await api.assignUserRole({
    userId: `  ${validUuid}  `,
    roleId,
    roleSlug: '  MANAGER  '
  });

  assert.equal(res.success, true);
  assert.deepEqual(capturedVars, {
    input: {
      userId: validUuid,
      roleId,
      roleSlug: 'manager'
    }
  });
});

test('assignUserRole requires exact positive owner acknowledgement', async () => {
  const userId = '123e4567-e89b-12d3-a456-426614174000';
  const roleSlug = 'custom-editor';
  const roleId = '11111111-1111-4111-8111-111111111111';
  const receipt = { success: true, userId, roleId, role: roleSlug };
  for (const assignUserRole of [
    null,
    {},
    { ...receipt, success: false },
    { ...receipt, userId: undefined },
    { ...receipt, userId: '11111111-1111-4111-8111-111111111111' },
    { ...receipt, role: 'another-role' },
    { ...receipt, roleId: '22222222-2222-4222-8222-222222222222' }
  ]) {
    const api = createApiModule(async () => ({ assignUserRole }));
    await assert.rejects(
      () => api.assignUserRole({ userId, roleId, roleSlug }),
      /Role assignment was not confirmed/
    );
  }
  const api = createApiModule(async () => ({ assignUserRole: receipt }));
  assert.deepEqual(
    await api.assignUserRole({
      userId: userId.toUpperCase(),
      roleId,
      roleSlug
    }),
    receipt
  );
});

// Exercise the transport-independent selection helpers without rendering React.
const selectionSource = stripTypeScriptTypes(
  readFileSync(new URL('./permission-selection.ts', import.meta.url), 'utf8')
    .replace("import type { PlatformPermissionItem } from './api/roles';", '')
    .replaceAll('export ', '')
);
const selection = {};
compileFunction(
  selectionSource +
    '\nObject.assign(selection, { addAvailablePermissions, changedPermissionSet, rolePermissionSelection });',
  ['selection']
)(selection);

test('select all preserves existing dormant grants and does not add new dormant grants', () => {
  const selected = ['posts:read', 'old:hidden'];
  const catalog = [
    { id: 'posts:read', moduleStatus: 'disabled' },
    { id: 'posts:manage', moduleStatus: 'disabled' },
    { id: 'users:read', moduleStatus: 'enabled' }
  ];
  assert.deepEqual(selection.addAvailablePermissions(selected, catalog), [
    'posts:read',
    'old:hidden',
    'users:read'
  ]);
});

test('metadata-only role edits omit grant replacement; intentional removal remains explicit', () => {
  assert.equal(
    selection.changedPermissionSet(['a', 'b'], ['b', 'a', 'a']),
    undefined
  );
  assert.deepEqual(selection.changedPermissionSet(['a'], []), []);
  assert.deepEqual(selection.changedPermissionSet(['a'], ['b']), ['b']);
});

test('role edit selection preserves dormant persisted grants until explicitly removed', () => {
  const persisted = selection.rolePermissionSelection(
    ['catalog:read'],
    ['users:create', 'catalog:read']
  );
  assert.deepEqual(persisted, ['catalog:read', 'users:create']);
  assert.equal(selection.changedPermissionSet(persisted, persisted), undefined);
  assert.deepEqual(
    selection.changedPermissionSet(persisted, ['catalog:read']),
    ['catalog:read']
  );

  const editDialog = readFileSync(
    new URL('./components/edit-role-dialog.tsx', import.meta.url),
    'utf8'
  );
  assert.match(
    editDialog,
    /rolePermissionSelection\(\s*role\.permissions,\s*role\.inactivePermissions\s*\?\?\s*\[\]\s*\)/
  );
  const rolesTable = readFileSync(
    new URL('./components/roles-table.tsx', import.meta.url),
    'utf8'
  );
  assert.match(
    rolesTable,
    /rolePermissionSelection\([\s\S]*?role\.inactivePermissions \?\? \[\]/
  );
});

test('protected role matrix displays persisted selections, not synthetic all-checked state', () => {
  const matrix = readFileSync(
    new URL('./components/permission-matrix.tsx', import.meta.url),
    'utf8'
  );
  assert.match(matrix, /const isChecked = selectedSet\.has\(item\.id\)/);
  assert.doesNotMatch(matrix, /isSuperAdmin \|\| selectedSet\.has/);
});

test('RBAC navigation and direct route consume the owner read capability, not a session role or bearer', () => {
  const host = new URL('../../../src/', import.meta.url);
  const nav = readFileSync(new URL('shared/hooks/use-nav.ts', host), 'utf8');
  const route = readFileSync(
    new URL('app/dashboard/roles/page.tsx', host),
    'utf8'
  );
  const provider = readFileSync(
    new URL('shared/lib/rbac-read-access.tsx', host),
    'utf8'
  );
  const page = readFileSync(
    new URL('./pages/roles-page.tsx', import.meta.url),
    'utf8'
  );
  assert.match(nav, /useRbacReadAccess\(\).status === 'allowed'/);
  assert.doesNotMatch(route, /rustokToken|user\?\.role/);
  assert.match(provider, /rbacReadAllowed/);
  assert.match(page, /access.status !== 'allowed'/);
  assert.match(
    page,
    /key=\{JSON.stringify\(\[access.scope.key, initialHistoryUser\]\)\}/
  );
});

test('RBAC overview and mutations carry the frozen browser tenant and session intent', async () => {
  const calls = [];
  const api = createApiModule(async (...args) => {
    calls.push(args);
    return {
      roles: [],
      platformPermissions: [],
      rbacRoleAssignmentHistoryAllowed: false,
      rbacWriteCapabilities: {
        manageRoleDefinitions: true,
        assignUserRoles: true
      },
      createRole: { success: true, role: persistedRoleReceipt() },
      updateRole: { success: true, role: persistedRoleReceipt() },
      deleteRole: {
        success: true,
        slug: 'editor',
        roleId: '11111111-1111-4111-8111-111111111111'
      },
      assignUserRole: {
        success: true,
        userId: '11111111-1111-4111-8111-111111111111',
        roleId: '11111111-1111-4111-8111-111111111111',
        role: 'editor'
      }
    };
  });
  const opts = {
    tenantSlug: 'tenant',
    tenantId: 'tenant-id',
    expectedSessionId: 'session-id'
  };
  await api.loadRbacOverview(opts);
  await api.listRoles(opts);
  await api.createRole(
    { name: 'Editor', slug: 'editor', permissions: [] },
    opts
  );
  await api.updateRole(
    {
      slug: 'editor',
      roleId: '11111111-1111-4111-8111-111111111111',
      name: 'Editor',
      expectedMetadataSnapshot: 'opened-metadata'
    },
    opts
  );
  await api.deleteRole(
    {
      slug: 'editor',
      roleId: '11111111-1111-4111-8111-111111111111',
      expectedGrantSnapshot: 'opened-grants',
      expectedMetadataSnapshot: 'opened-metadata'
    },
    opts
  );
  await api.assignUserRole(
    {
      userId: '11111111-1111-4111-8111-111111111111',
      roleId: '11111111-1111-4111-8111-111111111111',
      roleSlug: 'editor'
    },
    opts
  );
  assert.equal(calls.length, 6);
  for (const call of calls) {
    assert.equal(call[2], undefined);
    assert.equal(call[3], 'tenant');
    assert.deepEqual(call[4], {
      tenantId: 'tenant-id',
      expectedSessionId: 'session-id'
    });
  }
});

test('role submissions reject a second write immediately and skip state updates after unmount', async () => {
  const hookSource = stripTypeScriptTypes(
    readFileSync(
      new URL(
        '../../../src/shared/hooks/use-admin-submission.ts',
        import.meta.url
      ),
      'utf8'
    )
      .replace("import * as React from 'react';", '')
      .replace('export function', 'function')
  );
  const renderedStates = [];
  let unmount;
  const React = {
    useState: (value) => [value, (next) => renderedStates.push(next)],
    useRef: (current) => ({ current }),
    useEffect: (effect) => {
      unmount = effect();
    }
  };
  const hook = compileFunction(hookSource + '\nreturn useAdminSubmission();', [
    'React'
  ])(React);
  let finish;
  const write = hook.submit(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      })
  );
  assert.equal(hook.pending.current, true);
  await hook.submit(() => assert.fail('a second write must not start'));
  finish();
  await write;
  assert.equal(hook.pending.current, false);
  assert.deepEqual(renderedStates, [true, false]);

  let finishAfterUnmount;
  const laterWrite = hook.submit(
    () =>
      new Promise((resolve) => {
        finishAfterUnmount = resolve;
      })
  );
  unmount();
  finishAfterUnmount();
  await laterWrite;
  assert.equal(hook.pending.current, false);
  assert.equal(hook.mounted.current, false);
  assert.deepEqual(renderedStates, [true, false, true]);
});

test('both Users entry points use a single role dialog after the owner capability is observed', () => {
  const auth = new URL('../../auth/src/users/components/', import.meta.url);
  const cell = readFileSync(
    new URL('users-table/cell-action.tsx', auth),
    'utf8'
  );
  const detail = readFileSync(new URL('user-detail-view.tsx', auth), 'utf8');
  const dialog = readFileSync(new URL('user-role-dialog.tsx', auth), 'utf8');
  const access = readFileSync(
    new URL('../../../src/shared/lib/rbac-read-access.tsx', import.meta.url),
    'utf8'
  );

  assert.match(access, /rbacWriteCapabilities\s*\{\s*assignUserRoles\s*\}/);
  assert.match(access, /assignUserRoles\s*===\s*true/);
  for (const entry of [cell, detail]) {
    assert.match(entry, /canAssignUserRoles/);
    assert.match(entry, /<UserRoleDialog/);
    assert.doesNotMatch(entry, /listRoles\(|assignUserRole\(/);
  }
  assert.match(dialog, /access\.scope\?\.key\s*!==\s*scope\.key/);
  assert.match(dialog, /expectedSessionId=\{scope\.sessionId\}/);
  assert.match(dialog, /defaultUserId=\{userId\}/);
  assert.match(cell, /onAssigned=\{onRoleAssigned\}/);
  assert.doesNotMatch(cell, /router\.refresh/);
});

test('a fresh-only admin query does not expose choices from a previous read', async () => {
  const { JSDOM } = await import('jsdom');
  const { createElement, act } = await import('react');
  const { useAdminQuery } =
    await import('../../../src/shared/hooks/use-admin-query.ts');
  const dom = new JSDOM('<div id="root"></div>');
  const globals = {
    window: dom.window,
    document: dom.window.document,
    IS_REACT_ACT_ENVIRONMENT: true
  };
  const descriptors = Object.fromEntries(
    Object.keys(globals).map((key) => [
      key,
      Object.getOwnPropertyDescriptor(globalThis, key)
    ])
  );
  Object.assign(globalThis, globals);
  let root;
  try {
    const { createRoot } = await import('react-dom/client');
    root = createRoot(document.getElementById('root'));
    const requests = [];
    const load = () =>
      new Promise((resolve, reject) => requests.push({ resolve, reject }));
    let reload;
    function Probe() {
      const query = useAdminQuery(load, { retainResultOnReload: false });
      reload = query.reload;
      const { result } = query;
      const text =
        result.status === 'ready' ? result.data.join(',') : result.status;
      return createElement('output', null, text);
    }
    const output = () => document.querySelector('output').textContent;

    await act(async () => root.render(createElement(Probe)));
    assert.equal(output(), 'loading');
    await act(async () => requests[0].resolve(['old-role']));
    assert.equal(output(), 'old-role');

    await act(async () => reload());
    assert.equal(
      output(),
      'loading',
      'previous choices must not remain actionable'
    );
    await act(async () => reload());
    await act(async () => requests[1].resolve(['superseded-role']));
    assert.equal(
      output(),
      'loading',
      'late responses cannot reactivate the catalog'
    );
    await act(async () => requests[2].reject(new Error('read denied')));
    assert.equal(output(), 'error');

    await act(async () => reload());
    assert.equal(
      output(),
      'loading',
      'a retry clears the previous error while loading'
    );
    await act(async () => requests[3].resolve(['current-role']));
    assert.equal(output(), 'current-role');
  } finally {
    if (root) await act(async () => root.unmount());
    for (const [key, descriptor] of Object.entries(descriptors)) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else delete globalThis[key];
    }
    dom.window.close();
  }
});

test('definition dialogs block replay and refresh only the scoped read catalog', () => {
  const view = readFileSync(
    new URL('./components/rbac-view.tsx', import.meta.url),
    'utf8'
  );
  const refresh = view
    .split('function refreshCatalog()')[1]
    .split('function handleUnconfirmed()')[0];
  assert.match(
    refresh,
    /loadRbacOverview\(\{\s*token,\s*tenantSlug,\s*tenantId,\s*expectedSessionId\s*\}\)/
  );
  assert.match(refresh, /if \(!recovery.mounted.current\) return/);
  assert.doesNotMatch(
    refresh,
    /(createRole|updateRole|deleteRole|setSelectedRole|onAuthorityChanged)\(/
  );
  assert.match(
    view,
    /function handleUnconfirmed\(\) \{\s*setDraftBlocked\(true\);\s*refreshCatalog\(\);/
  );
  for (const name of ['create', 'edit', 'delete']) {
    const dialog = readFileSync(
      new URL(`./components/${name}-role-dialog.tsx`, import.meta.url),
      'utf8'
    );
    assert.match(dialog, /if \(pending.current \|\| writeBlocked/);
    assert.match(dialog, /onUnconfirmed\(\)/);
  }
});


test('role mutations reject the correct identity with an incorrect committed grant set', async () => {
  const role = persistedRoleReceipt({ permissions: ['users:read'] });
  const api = createApiModule(async () => ({
    createRole: { success: true, role },
    updateRole: { success: true, role }
  }));
  await assert.rejects(() => api.createRole({
    name: 'Editor', slug: 'editor', permissions: ['users:update']
  }), /Role creation was not confirmed/);
  await assert.rejects(() => api.updateRole({
    slug: 'editor', roleId: role.id, permissions: [],
    expectedGrantSnapshot: 'opened'
  }), /Role update was not confirmed/);
  const canonical = createApiModule(async () => ({
    updateRole: { success: true, role: { ...role, permissions: ['users:manage', 'pages:read'] } }
  }));
  assert.equal((await canonical.updateRole({
    slug: 'editor', roleId: role.id, permissions: [' pages:read ', 'users:*', 'users:manage'],
    expectedGrantSnapshot: 'opened'
  })).success, true);
});

test('unconfirmed catalog refresh withdraws history and assignment authority until reread', () => {
  const view = readFileSync(new URL('./components/rbac-view.tsx', import.meta.url), 'utf8');
  const refresh = view.split('function refreshCatalog()')[1].split('function handleUnconfirmed()')[0];
  assert.match(refresh, /setHistoryAllowed\(false\)/);
  assert.match(refresh, /setHistoryAllowed\(current\.rbacRoleAssignmentHistoryAllowed\)/);
  assert.match(view, /historyAllowed && !catalogBlocked && \(/);
  assert.match(view, /open=\{assignUserRoles && !catalogBlocked && assignDialogOpen\}/);
});
