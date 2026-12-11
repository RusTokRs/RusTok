# @rustok/rbac-admin

Module-owned Next.js administration package for the RusToK Role-Based Access Control (RBAC) system.

## Overview

This package provides the administration interface for tenant roles, permissions matrix, and role assignments:

- **Roles Management**: View system and custom roles, grant counts, descriptions, and active/dormant status.
- **Permission Matrix**: Inspect exact stored grants (including protected SuperAdmin), preserve existing dormant grants when selecting all available keys, and omit unchanged grant replacements from metadata-only updates. Explicit removal remains possible. Grant changes carry the version opened by the operator; a conflict leaves the draft visible instead of retrying against newer grants.
- **User Role Assignments**: Assign only roles present in the tenant catalog. The generic dialog starts without a role, and row actions bind the selected user and dashboard session. An empty or failed catalog does not produce fallback roles. The selection is pinned to the role UUID. The client confirms success only when the owner acknowledges the exact user, role UUID and slug.
- **System Safeguards**: Protects system built-in roles (`super_admin`, `admin`, `manager`, `customer`) against unauthorized creation and prevents deletion of the core `super_admin` identity. Deletion is bound to the confirmed role UUID and slug, not the current occupant of a reused slug.

## Mutation and loading behavior

The dashboard has one overview loader and retries that whole GraphQL operation
on failure. Empty roles or catalog arrays are valid results. The same overview
loads separate owner hints for role definitions and user assignment; clients
do not derive write visibility from role names or read access. Role dialogs allow
only one submission at a time and stay open while it is pending. An unchanged
edit closes without sending a mutation. Creation requires a matching receipt
with the new role UUID and both edit snapshots before adding a row locally.
The browser does not automatically retry a role mutation after a failed response.

## Architecture

- **Host Integration**: Registers `/dashboard/roles` under the `Access Control` navigation group via `@/modules/registry`.
- **Backend Boundary**: Communicates with the async-graphql API using `graphqlRequest` with tenant and session token propagation.
- **Shared FFA Primitives**: Renders data using `@/widgets/data-table` and `@rustok/next-fluent` i18n catalogs.
