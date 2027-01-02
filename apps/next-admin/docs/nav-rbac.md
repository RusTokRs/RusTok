# Navigation and RBAC Contract

## Purpose

This document defines the current sidebar/navigation contract in `apps/next-admin`.
Navigation is a UX filter, not a security boundary: server pages, API routes,
GraphQL, and server actions must perform their own access checks.

## Active Files

- `src/shared/config/nav-config.ts` defines host-owned core navigation.
- `src/modules/index.ts` imports module-owned entrypoints and assembles the registry.
- `src/modules/registry.ts` exposes registered module-owned items.
- `src/shared/hooks/use-nav.ts` reads session and module policy;
  `src/shared/config/nav-policy.ts` filters the navigation tree.
- `src/widgets/app-shell/app-sidebar.tsx` groups filtered items into the shell.
- `src/widgets/command-palette/index.tsx` recursively indexes the same filtered items.

## Data Sources

- Users requires an affirmative `auth.users.directory` decision from one
  scoped Auth observation. A list or creation grant allows the page; only a
  list grant loads the directory. The sidebar, command palette, quick action,
  and direct page entry use the same observation, not a role label.
- Legacy role-filtered routes use `session.user.role`. RBAC inspection instead uses the owner-issued `rbacReadAllowed` decision via the browser GraphQL BFF, keyed to the current session/tenant and route observation.
- The same dashboard observation carries the owner’s separate `assignUserRoles` hint for the Users table and profile. A read hint, a role name, or an absent assignment hint cannot enable role assignment. The owner still authorizes each mutation.
- The shared assignment dialog reads the owner’s role choices for the exact
  target in the current session and tenant. An unconfirmed write clears the
  selection and disables assignment until the refreshed catalog loads and
  the operator chooses a role again. Only the read is refreshed automatically.
- Enabled modules are read via the host hook `useEnabledModules()`.
- Module-owned navigation must come from the module/package entrypoint, not from
  a host-owned feature folder.
- Starter-only routes like `billing`, `exclusive`, `workspaces`, and `workspaces/team`
  must not appear in RusTok's public navigation.

The dashboard shell loads module availability through the same-origin browser BFF, not the removed Auth.js bearer projection. Explicit expected-session IDs constrain these requests; changing session or refreshing the dashboard invalidates the previous observation. A missing or failed policy never mounts the restricted shell.

## Role assignment history

The Roles workspace shows a read-only history tab only for a direct session
with both `logs:list` and `users:manage`. The shared grid requests one page
from `rbacRoleAssignmentHistory` in the original tenant/session. It shows
the recorded actor and target IDs, UTC time and exact previous/new roles.
Optional exact UUIDs filter the recorded target and the author of the change,
including deleted accounts. The optional inclusive UTC date bounds combine
with both UUID filters. Applying or clearing changed filters resets pagination; refresh
restarts the applied filters from their newest page. The filters are not
written to the page URL. **Role history** in a user profile is an explicit
handoff to `/dashboard/roles?history_user_id=<uuid>`. The UUID only seeds the
initial filter and opens the history tab if the owner admits that session.
It carries no permission, date range, or page cursor. No current name or
role lookup is used to reinterpret records.

The assignment dialog accepts an empty role-choice response for the selected
user. A malformed or duplicate choice rejects the entire response; the
dialog only enables assignment from a valid, current list.

Role dialogs display details only for recognized GraphQL owner refusals.
Internal, gateway and uncertain failures prompt the operator to check current
role state instead of implying that the write was rolled back.
Create and edit receipts must match the target and include a valid persisted
identity, both edit snapshots and coherent grant lists before updating the
table. Creation must return a custom role.
If a create, edit or delete has no matching receipt, the role catalog is
reread in the same session and tenant without resubmitting. The open form
keeps its draft for review but cannot write again; a new form uses the fresh
catalog. If the read fails, retry the read before opening another role form.
An empty, valid catalog is accepted. Malformed role identities or snapshots,
duplicate rows, incoherent inactive grants, and incomplete capability flags
are read failures and do not unlock a form.

## Filtering

`useFilteredNavItems()` applies two synchronous UX filters:

1. If an item has a `moduleSlug`, it is shown only when that slug is present in the
   enabled modules list. An item without its own slug inherits the registering
   module's slug. An independently enabled child uses its owner slug explicitly
   (for example, `brand` or `product_bundles` in Catalog); the parent must also
   be visible.
2. If an item has `access.role`, the user's role must be at least the specified one
   in the hierarchy `customer < manager < admin < super_admin`.

3. `access.capability: 'rbac.read'` requires an affirmative owner observation; loading, denied, unavailable or changed session scope hides the item. The RBAC module is the only registration for its route; direct route entry performs the same owner observation before loading data.

`access.requireOrg` is currently considered a legacy starter field and hides the item. New
items must not use `requireOrg`, `permission`, `plan`, or `feature` without
updating the actual runtime contract.

Filtering is applied recursively: items and children are checked first, then
empty container items with `url: '#'` are hidden. This prevents showing empty
collapsible sections when all child routes are unavailable by role or disabled by
`moduleSlug`.

## Sidebar Grouping

The shell groups already-filtered items via the `group` field, falling back to
`moduleSlug` for module-owned items:

- `Overview` — `Dashboard`.
- `Management` — collapsible `Access`, `Platform`, `Operations`.
- `Module Plugins` — collapsible module-owned containers `Blog`, `Forum`, `Catalog`, `Workflows`, `Automation`.
- `Account` — `Profile`; `Sign Out` remains in the footer user menu.

Core Next Admin navigation uses `i18nKey` for all host-owned labels.
The sidebar and command palette take localized labels from `messages/en.ftl` and
`messages/ru.ftl`. Module-owned items may pass `i18nKey`, but must not
introduce their own locale fallback-chain above the host/runtime locale.
The command dialog derives its local commands from this same current filtered
registry, not a separately initialized action store. It uses native modal
focus and static CSS, keeps fuzzy local matching and the existing scoped
search gateway. Duplicate key sequences are not dispatched ambiguously.

Active state is computed recursively from the current pathname, so detail routes like
`/dashboard/product/:id` highlight the parent item `/dashboard/product`.

## Adding an Item

A host-owned platform screen is added to `coreNavItems` only when it is genuinely
a host shell responsibility. A module-owned screen must register from the package/module
entrypoint via `registerAdminModule()`.

The Auth package registers Users with `access.capability: 'auth.users.directory'`.
The host does not register a second Users link.

Example module-owned item should live in the module package:

```ts
registerAdminModule({
  id: 'product',
  name: 'Products',
  navItems: [
    {
      title: 'Catalog',
      url: '#',
      i18nKey: 'catalog',
      group: 'modulePlugins',
      icon: 'product',
      moduleSlug: 'product',
      items: [
        {
          title: 'Products',
          url: '/dashboard/product',
          i18nKey: 'products'
        }
      ]
    }
  ]
});
```

## Verification

After navigation changes, run:

- `npm run typecheck` in `apps/next-admin`;
- `node --test apps/next-admin/src/shared/config/nav-policy.test.mjs` from the repository root;
- visual sidebar check for active state and grouping;
- verify that disabled module slugs do not show module-owned items.
- verify command palette: child routes are indexed recursively and named
  in the current language.
