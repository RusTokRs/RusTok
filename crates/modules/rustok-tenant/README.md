# rustok-tenant

## Purpose

Tenant is a [required core module](../../../DECISIONS/2026-12-26-core-tenant-isolation.md).
Single-tenant and multi-tenant deployments share it. The platform selects
the project before dispatch so application authors can use one contract.

`rustok-tenant` owns the identity and lifecycle of an isolated customer
workspace in one RusToK installation. A workspace can contain multiple users
and delivery channels. It is not a storefront.

`apps/server` selects the tenant before applying tenant-bound authentication
and dispatch. Auth and RBAC own credentials and permissions. Existing data
owners must retain their isolation checks, including in workers, until the
platform enforces equivalent isolation.
[`rustok-channel`](../rustok-channel/README.md) selects the website, mobile app,
sales channel, or other delivery surface **within** the selected tenant. A
Tenant routing domain is not a list of the tenant's storefront domains.

## Responsibilities

- Register `TenantModule` and the application-facing `WebhookRouteFactory`
  and `JobContextFactory`. Webhooks require an active, exact route. Jobs
  restore their original identity, including inactive projects, without
  granting permission to resume execution.
- Adapt a selected storefront binding into `rustok_api::StorefrontLanguages`.
  A missing binding stays unavailable even when general language reads work.
- Manage tenant creation, reads, metadata updates and active state, including routing-domain lookup. There is no hard-delete command.
- Own concurrent-idempotent installer/bootstrap tenant provisioning through
  `TenantService::ensure_tenant`.
- Own the revisioned enabled/default/fallback locale-policy aggregate, including
  canonical tags, exactly one enabled default, valid enabled fallbacks, and
  cycle prevention.
- Publish tenant lifecycle and locale-policy events through the selected Events
  publisher in the same owner transaction.
- Publish the typed `tenants:*` and `modules:*` RBAC surface.
- Keep tenant admin read flows aligned with tenant-scoped RBAC checks for both tenant and module permissions.
- Keep tenant admin native transport on `rustok_api::HostRuntimeContext`, not a host-wide `AppContext`.

## Interactions

- Depends on `rustok-core` for module contracts and permission vocabulary.
- Hosts compose publishing commands with `TenantService::with_event_bus`.
  `TenantService::new` supports reads. Event-producing writes fail and roll
  back if no transactional publisher was supplied.
- Used by `apps/server` tenant middleware, tenant admin flows, installer provisioning,
  and module lifecycle orchestration.
- Tenant resolver invariants for `header`/`host`/`subdomain` resolution and disabled/not-found
  semantics are covered in `apps/server/tests/tenant_resolver_invariants_test.rs`.
- Exposes `TenantReadPort` (`tenant.read_projection`) for transport-neutral read projections by tenant id, slug, or domain with shared `rustok_api::PortContext`/`PortError` deadline semantics.
- Publishes `TenantLocalePolicyPort` to the platform. The host binds
  `application_locale_policy_port` for Pages, Channel and Translation. It
  checks project identity before exposing language settings. Tenant language
  configuration is a Tenant admin command guarded by `tenants:manage`.
  Its revision and idempotency receipts prevent conflicting updates.
- `apps/server` locale middleware consumes `TenantLocalePolicyPort`; it does not
  query `tenant_locales` directly.
  The selected Tenant projection provides the tenant-wide authoring set.
  [Channel publication policy](../rustok-channel/docs/implementation-plan.md#channel-language-policy-gap)
  narrows delivery to its own subset/default without owning or mutating Tenant
  languages; adding a Tenant locale does not widen explicit channels.
- The `apps/server` resolver supplies the selector, generation and owner port. One runtime `CacheService` handles storage and coalescing for every tenant profile.
- Installer/bootstrap calls to `TenantService::ensure_tenant` use the same creation
  transaction and `tenant.created` event contract as ordinary tenant creation;
  concurrent unique-slug losers replay the committed tenant.
- Tenant provisioning/deprovisioning flows in the host use `TenantReadPort` for read-fact inspection/verification and are expected to invalidate tenant cache keys
  (`uuid` / `slug` / `host`) to avoid stale resolver state beyond TTL windows.
- Exposes the module-owned Leptos tenant overview and the Root workspace in
  both Leptos and Next Admin.
- Declares permissions via `rustok-core::Permission`.
- `apps/server` enforces those permissions through `RbacService` and GraphQL/REST RBAC guards.
- Runtime module enable/disable is owned by `ModuleLifecycleService` / `ModuleControlPlane`,
  which apply policy, dependency checks, hooks and journaling. `TenantService` exposes
  no low-level module-state writer; only read projections remain public.

## Entry points

- `TenantModule`
- `TenantService`
- `TenantReadPort` / `TenantReadRequest` / `TenantReadSelector`
- `TenantLocalePolicyPort` / `TenantLocalePolicyProjection`
- `ReplaceTenantLocalePolicyRequest`
- `CreateTenantInput`
- `UpdateTenantInput`

## Docs

- [CRATE_API.md](CRATE_API.md)
- [Module docs](./docs/README.md)
- [Platform docs index](../../../docs/index.md)

### Permanent tenant identity

Migration 000015 claims each existing and newly inserted tenant UUID in
`tenant_uuid_witnesses`. The claim survives tenant deletion and dependent
cascades. UUID updates and witness deletion/replacement are forbidden;
conflict-do-nothing and rolled-back births consume nothing. SQLite normalizes
UUID text/blob forms and PostgreSQL uses a nonwaiting per-UUID advisory
fence. Slug/domain changes through the owner UPDATE path retain their current
contract. SQLite's BEFORE INSERT natural-key guard uses RAISE(IGNORE) for an
existing slug or non-NULL domain, so INSERT OR REPLACE cannot delete the
existing tenant or cascade its data; conflict-do-nothing remains a no-op.
A fresh UUID may reuse a slug/domain only after the old tenant is actually
deleted. TenantService intentionally exposes no hard-delete workflow: normal
lifecycle uses deactivation, while cross-owner physical deletion remains a
separate owner-coordinated maintenance capability. Pre-cutover deleted IDs
and privileged DDL/restore are outside this guarantee. Regression source is
authored; migration execution remains pending.


## Portable owner contracts

The [Tenant ports package](ports/README.md) publishes the original tenant read
projection and revisioned locale policy. The runtime reexports those same types
and composes their native implementations. No database dependency is present in
the portable package. Deployment requirements remain unchanged.
