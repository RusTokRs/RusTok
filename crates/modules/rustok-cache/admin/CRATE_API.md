# Crate API: rustok-cache-admin

## Public surface

- `CacheAdmin` renders the localized deployment status and cache health cards.
- `CacheAdminLabels` and `CacheDiagnosticsViewModel` supply presentation facts.
- `fetch_cache_deployment_status` reads the selected backend, deployment source
  and restart requirement as `DeploymentStatus`.
- `fetch_cache_health` reads the existing diagnostics as `GraphqlCacheHealthResponse`.

## Platform Capability Bindings

The module selects native server functions for SSR/hydrate, and GraphQL
`cacheDeploymentStatus` and `cacheHealth` for CSR/headless. Fluent UI copy
comes from the package's English and Russian catalogs.

## Domain Collaborations

Both transports observe the published `CacheService`. Deployment status
requires effective `settings:read` for the routed tenant. The diagnostics
operation keeps its independent host-or-tenant authority rule.

## Minimum Contract Set

### Input DTOs/Commands

Reads use current authentication and tenant context.

### Domain Invariants

The deployment read uses the immutable startup selection. An unreachable
Redis primary remains selected; reachability is part of the health query.
Deployment status contains no backend address, Redis credentials or tenant
settings data.

### Events / Outbox Side Effects

Both operations are reads. They emit no events.

### Errors / Failure Codes

The cards present separate loading and error states. Invalid or unavailable
deployment status is surfaced as a localized error.
