# @rustok/rbac-admin — Canonical API Specification

## 1. Package Overview

`@rustok/rbac-admin` provides the module-owned Next.js administration interface for the RusToK Role-Based Access Control (RBAC) platform. It manages tenant roles, platform permission matrices, dormant grant policies, and user role assignments over the unified `rustok-rbac` async-graphql backend schema.

- **Package Name**: `@rustok/rbac-admin`
- **Location**: `apps/next-admin/packages/rbac`
- **Owner**: `rustok-rbac` module frontend surface
- **Status**: Stable / Verified

## 2. Public API Surface

### Exported Components & Pages

- `RolesPage` (default export & alias `RolesAdminPage`): Client component observing the owner read hint and loading a combined tenant overview through the cookie-backed BFF. It renders no editor until both projections succeed and binds operations to the observed tenant and session.
- `RbacView`: Client container managing tab switching (Roles, Permissions Table), dialog states, and the already-loaded catalog.
- `RolesTable`: Data table displaying roles, system vs custom badges, permission totals, inactive counts, and expansion drawers.
- `PermissionsTable`: Filterable matrix table displaying all platform permissions, associated modules, and granted roles.
- `PermissionMatrix`: Interactive permission selector grouped by resource/module with search, select-all, and dormant grant safeguards.
- `CreateRoleDialog`: Dialog for defining new custom roles with name-derived slug generator and reserved slug protection.
- `EditRoleDialog`: Dialog for updating role names, descriptions, and custom permission sets (system super_admin permissions protected).
- `DeleteRoleDialog`: Confirmation dialog for role removal with hard protection for `super_admin`.
- `AssignRoleDialog`: Dialog for assigning roles to user UUIDs with strict format verification and optional catalog loading/retry state. The success callback receives the checked owner receipt.

### Navigation

- `rbacNavItems: NavItem[]`: Declares `/dashboard/roles` under the `Access Control` navigation group with `['r', 'p']` keyboard shortcut and `{ capability: 'rbac.read' }` owner read hint. The host observes `rbacReadAllowed` through the same-origin BFF; direct route entry uses the same observation and actual role/catalog reads remain server-authorized.

### API & Data Fetching

- `ROLES_QUERY`: GraphQL query returning all roles with active and dormant permission lists.
- `RBAC_OVERVIEW_QUERY`: Loads roles the platform permission catalog with module status, and the two owner-issued write-visibility hints in one GraphQL operation.
- `CREATE_ROLE_MUTATION`: GraphQL mutation to create custom roles.
- `UPDATE_ROLE_MUTATION`: GraphQL mutation to update role metadata and permission grants.
- `DELETE_ROLE_MUTATION`: GraphQL mutation to delete a role by slug.
- `ASSIGN_USER_ROLE_MUTATION`: GraphQL mutation to associate a user account with a role.
- `listRoles(opts)`: Queries tenant roles with session auth context; an invalid catalog is an error, not an empty or synthetic list.
- `loadRbacOverview(opts)`: Requires both arrays in the response; a successful empty result is not refetched.
- `createRole(input, opts)`: Validates name, slug (min 2 chars, non-reserved), and requires a matching successful creation receipt with the persisted UUID and both snapshots.
- `updateRole(input, opts)`: Requires the selected role UUID and slug, the opened metadata snapshot when changing name or description, and the opened grant snapshot when replacing permissions. Accepts only a matching update receipt.
- `deleteRole(confirmation, opts)`: Requires the confirmed slug, UUID, grant snapshot and metadata snapshot. Protects `super_admin` and accepts only a matching deletion receipt.
- `assignUserRole(input, opts)`: Validates the user UUID, selected role UUID and canonical slug, then requires a successful owner response matching all three.

## 3. Dependencies & Architecture Boundaries

- **Direct Dependencies**: `react: ^19.2.0`, `next: ^15.0.0` (peer / host).
- **Host Integration**: Registered in the Next.js admin registry via `registerAdminModule({ id: 'rbac', name: 'Access Control', navItems: rbacNavItems })`.
- **Backend Boundary**: Communicates with the `rustok-rbac` async-graphql schema via `graphqlRequest`.

## 4. Invariants & Security

- **Super Admin Immutability & Protection**: The `super_admin` role cannot be deleted via `deleteRole` or have its permissions revoked via `updateRole`.
- **Reserved Built-in Slugs**: Custom roles cannot use reserved system slugs (`super_admin`, `admin`, `manager`, `customer`).
- **Dormant Grant Integrity**: Permissions belonging to disabled tenant modules (`moduleStatus === 'disabled'`) can be removed from a role but cannot be newly granted while the module remains disabled. Select-all adds available keys without dropping existing dormant keys. Protected-role inspection shows actual stored selections. Metadata-only edits omit unchanged permission sets; source regressions are not yet executed.
- **Fail-Closed Input Validation**: Non-empty role names and slugs (>= 2 characters), as well as RFC 4122 UUID validation on user assignments, are enforced at the API boundary before issuing network requests.

## 5. Verification & Testing

- **Contract Tests**: `packages/rbac/src/rbac-admin.test.mjs` executed via `npm --prefix apps/next-admin run test:rbac`.
- **Existing and authored coverage** (new navigation regressions not executed):
  - `rbacNavItems` routing, access hint (`capability: 'rbac.read'`), and shortcuts (`r, p`).
  - GraphQL documents (`ROLES_QUERY`, `RBAC_OVERVIEW_QUERY`, mutations).
  - `createRole` input sanitization, length rules, and reserved slug rejection.
  - `deleteRole` protection against deleting `super_admin`.
  - `assignUserRole` UUID validation and parameter propagation.
  - `updateRole` parameter handling and `super_admin` permission immutability.

Creation and explicit grant replacement acknowledgements must return the exact
requested canonical permission set (including dormant grants); a matching role
identity alone is insufficient. During unconfirmed-write catalog recovery,
assignment history and role assignment are withheld until the original
tenant/session catalog has been verified again.
