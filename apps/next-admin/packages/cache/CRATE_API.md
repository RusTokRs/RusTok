# apps/next-admin/packages/cache / CRATE_API

## Public Surface

- `CacheAdminPage` / `CachePage` render the read-only deployment and diagnostics cards.
- `cacheNavItems` registers the Cache workspace under System.
- `getCacheDeploymentStatus(opts)` calls `cacheDeploymentStatus` and decodes its
  selected backend, deployment source and restart requirement.
- `getCacheHealth(opts)` calls `cacheHealth` for the independent runtime diagnostics.

## Invariants & Boundaries

The deployment read uses the current authenticated tenant scope and the
serving Cache service. It performs no tenant settings reads or writes.
Invalid deployment payloads are surfaced as an error and the diagnostics
request can still settle independently. The page uses the host GraphQL
client, dashboard session scope and English/Russian Fluent catalogs.
