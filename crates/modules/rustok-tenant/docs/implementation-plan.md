# Implementation plan for `rustok-tenant`

## Core Tenant and application isolation

[Tenant remains required](../../../../DECISIONS/2026-12-26-core-tenant-isolation.md).
The manifest and Distribution already register it as core. Keep that
registration, Root binding and migration chain in both deployment modes.

1. Bind persistence, settings, cache, events, jobs, search and files at the
   platform boundary. Verify an unchanged extension with one project and
   after enabling multi-tenant routing with two projects.
2. Move remaining direct Tenant port usage in ordinary packages into
   platform adapters. Apply the same boundary to CLI and generated templates.
   Keep existing keys, constraints and filters until the replacement covers
   all access paths, including retries and rollback.
3. Verify that a routing failure denies access, revoking one project's grant
   leaves the second operational and changing modes preserves Root identity,
   settings, revisions and command replay.

Pages, Channel, Translation and Translation Admin now consume the
[application language contract](../../../libs/rustok-api/src/locale.rs).
The host adapts the selected authority once during composition. The adapter
validates the response identity before returning the language snapshot.
The remaining three application packages now use platform operations.
Automation resolves a webhook destination, SEO restores the original context
of queued work and Commerce reads the admitted storefront language policy.
The [dependency guard](../../../../scripts/architecture_dependency_guard.py)
rejects direct dependencies on Tenant and its ports in ordinary modules,
including build targets, tests and nested UI and CLI packages. The
[embedded test host](../../../utils/rustok-test-host/README.md) provides
fixtures for AI, Automation, Cart, Commerce, Forum, Order, Pricing Admin,
SEO and Workflow as a development dependency. Forum and SEO use the Modules reader
for stored settings in their SQLite fixtures.

The guard also checks direct SQL and table aliases in the converted backend
source and fixture paths of AI, Automation, Cart, Commerce, Email, Order,
SEO and Workflow, plus Commerce and Pricing admin sources. It rejects explicit `tenant_id`
and `TenantContext` in Automation and Email backend sources and fixtures.
Historical migrations retain their keys. Automation binds draft authoring
through Workflow, Email derives delivery identity through the platform,
AI consumes the language policy and Cart and Order use the transaction's
storage namespace for legacy display languages. Commerce checks the buyer's
module selection through the platform reader using one policy snapshot.

[Forms](../../rustok-forms/docs/README.md) uses the platform's first
[bound table adapter](../../../libs/rustok-api/docs/README.md#bound-tables)
for public intake, per-identity limits, triage and notification context.
The Forms backend no longer declares a partition field in its application
model or passes one to services. The migration still owns the existing
physical column and indexes. The dependency guard covers this source and
its fixtures.

[Profiles](../../rustok-profiles/docs/README.md#storage-binding) now uses
the platform binding for reads, profile and translation writes, tag links,
backfill, the legacy Rust methods and transactional publication. The guard
covers production sources, ports, native storefront and CLI. Shared host
fixtures supply module and account state. The GraphQL receipt, CLI report
and physical constraints remain compatible.

[Blog](../../rustok-blog/docs/architecture.md#storage-binding) now binds owner
queries, writes, projections, scheduled work and preview tokens through
the platform. Host fixtures supply module state. External provider contracts
and existing storage keys retain their wire identities. Runtime verification
of cross-project reads, command replay and revocation remains pending.

This removes direct package edges. Explicit request context and shared-table
predicates remain until the platform can enforce equivalent data isolation.
Runtime verification of these changes is pending.

## Current state

`rustok-tenant` owns tenant identity and validation, tenant lifecycle events,
read-only tenant-module projections, the `TenantReadPort` projection and the
revisioned `TenantLocalePolicyPort` aggregate. The server composes routing,
Cache, provisioning and lifecycle adapters. Modules owns module lifecycle writes.

The current source contract includes:

- English (default) and Russian enabled for newly provisioned tenants; no rewrite of existing locale policies;
- a native Tenant admin language panel backed by the revisioned owner port, with tenant-bound read and manage authorization;

- compare-and-set locale-policy replacement with a required idempotency key,
  canonical non-`und` locales, exactly one enabled default, enabled fallback
  targets and an acyclic fallback graph;
- owner transaction admission before receipt and revision reads, so an identical
  concurrent request can replay its durable receipt without weakening stale-
  revision or key-reuse conflicts; SQLite acquires its writer slot before reading;
- single-statement locale snapshots with canonical tag ordering and validation
  of the shared persisted revision;
- deterministic PostgreSQL races for locale-policy replay and concurrent
  `ensure_tenant`, each using an explicit lock barrier rather than timing;
- incremental backfill for legacy tenants with no locale rows and equivalent
  one-default-locale enforcement for PostgreSQL, SQLite and MySQL;
- mandatory publication in the tenant owner transaction through the selected
  Events publisher, including an explicit Outbox composition for bootstrap;
- typed tenant reads for resolver, installer, storefront and commerce consumers;
- a read-only SQLite `tenant_identity_keys` projection for the static module
  owner's atomic identity checks, preserving native and text storage classes;
  its migration and read-only behavior have a focused SQLite test;
- explicit `--tenant-id` before OAuth CLI credential writes;
- the host-composed `SharedModuleEffectivePolicyReader` for Tenant Admin module
  badges, so its native surface uses the same active-composition,
  co-requisite-aware decision as GraphQL and does not reconstruct enablement
  from tenant rows;
- physical removal of the public low-level tenant-module writer so runtime
  module changes can only use the lifecycle control plane;
- durable generation recovery for tenant and tenant-locale caches, including
  exact, wildcard, gapped, missed-publication, Redis state-loss and generation-
  regression handling.

Tenant Admin, Auth Admin user-list/detail reads and RBAC Admin bootstrap bind the
authenticated tenant to the middleware-resolved tenant before permission
admission. Mismatches return static public denials while both ids remain only in
structured diagnostics. Focused source guards and unit regressions exist, but
same-SHA execution is still required.

The portable [Tenant ports package](../ports/README.md) owns
`TenantReadPort`, `TenantLocalePolicyPort`, their DTOs and the selected
`TenantStorefrontReadBinding`. The runtime reexports identical types and
retains native realization. The host adapts the selected pair into
`rustok_api::StorefrontLanguages`. The active project read admits the request.
The subsequent language snapshot supplies the current default and enabled
locales even if a change commits between reads. The native storefront module-
state adapter extracts `TenantContext` and never accepts a client tenant slug.

The cross-owner trust sweep also found host-global Events/System/Settings
operations that had accepted ordinary tenant `settings:*` or `logs:*`
permissions. Commit `35afdd3a5d4ae74e735a2963e7246e21a3031e5d` (PR #2720)
source-mitigated that exposure through the separate typed
`rustok_api::HostAuthorityContext`: global reads require host `Read`, global
writes require host `Manage`, and mutations are bound to a non-nil operator
actor.

The follow-up merged through PR #2735 as
`1ce83819b077ef6e0df009fd5675f556315ef63a` implements issuance without
trusting tenant OAuth or RBAC. A rejected design that allowlisted tenant OAuth
client ids was removed before merge after the audit confirmed tenant
`settings:manage` can rotate OAuth app secrets. The replacement uses a dedicated
high-entropy `X-RusTok-Host-Token`; deployments store only SHA-256 digests,
explicit read/manage levels and non-nil audit actors in host-owned
`RUSTOK_HOST_AUTHORITY_CREDENTIALS`. Middleware removes and authenticates the
raw header once before downstream dispatch. Native transports receive only the
typed request extension, while HTTP GraphQL consumes the same typed authority
from a request-task-local scope without re-reading the credential; GraphQL
WebSocket remains fail-closed.

The final surface sweep found a separate Iggy Connector native read/write path
that still used tenant `SETTINGS_READ`/`SETTINGS_MANAGE`. The merged PR #2735
moves that path to host `Read`/`Manage`; its mutation uses the host operator for
audit and separately requires authenticated tenant equality with the routed
tenant before accessing tenant-owned connector secrets. Superseded PR #2726 is
historical staging only. Issue #2680 is closed; keep same-SHA compile/unit/source
and live ordinary-tenant denial, host admission, rotation/revocation and
multi-replica parity as release verification gates. These cross-owner findings
do not change the Tenant-owner count.

## FFA/FBA boundary

- FFA status: `in_progress`
- FBA status: `transport_verified`
- Structural shape: `core_transport_ui`
- Provider contract: `TenantReadPort` / `tenant.read_projection` in
  `crates/modules/rustok-tenant/contracts/tenant-fba-registry.json`.
- Static/runtime evidence:
  `crates/modules/rustok-tenant/contracts/evidence/tenant-contract-test-static-matrix.json`
  and `crates/modules/rustok-tenant/contracts/evidence/tenant-runtime-fallback-smoke.json`.
- The admin overview remains a documented native-only exception. No public
  GraphQL/REST tenant-bootstrap UI contract exists.

## Root Tenant administration

Planned under the [settings rollout](../../../../docs/architecture/settings.md#settings-implementation-plan)
and the [accepted Root Tenant decision](../../../../DECISIONS/2026-12-25-root-tenant-module-grants.md).
The [server adapter](../../../../docs/operations/tenant-runtime-profiles.md#root-tenant-administration)
composes Installer evidence, Tenant writes and current Auth/RBAC membership.
The Root API and the existing host operator retain separate authority.
The tenant-local overview and language editor are available in native Leptos.
Both Admin clients now mount the Root workspace against the same REST
operations. Browser and deployed-profile evidence remains open.

### Identity and access

- [x] Bind the installation to exactly one ordinary, permanent Root Tenant
  UUID through Installer and Tenant. Reuse verified installation evidence.
  For upgrades, refuse ambiguous or absent identity until reconciled. Never
  infer Root from ordering, a slug or a user-supplied selector. Protect the
  binding against races, reassignment, deletion and suspension.
  The SQLite and PostgreSQL migration smoke checks rejected reassignment,
  suspension and deletion of the bound identity.
- [x] Use the existing SuperAdmin role. For tenant management, verify the
  active Root session, current [RBAC membership](../../../../DECISIONS/2026-11-27-rbac-membership-revision.md)
  and grants at execution. Bind actor, acting tenant and explicit target to
  the audit record. Deny a customer SuperAdmin, ordinary Root user, stale
  session and forged target even on direct API calls. Never mint broad host
  authority from the role. Preserve existing host operator and recovery flows.
- [ ] Exercise provisioning, transfer, last Root SuperAdmin protection and
  recovery. Specify the initial customer administrator grant explicitly and
  verify that it cannot grant access to another tenant. Keep tenant-local
  language editing under its existing permissions.

### Profile transition

- [ ] Use explicit `single_tenant` for new standalone installations. Preserve
  [existing profile semantics](../../../../docs/operations/tenant-runtime-profiles.md)
  for deployments with omitted configuration. Show only the multi-tenancy
  switch in Root tenant management while fixed. Hide the tenant selector in
  both sign-in forms. Keep the site's existing UUID, users and module choices.
- [ ] Define the deployment-owned apply operation before enabling the switch.
  Distinguish requested and active profiles. Preflight route selection, Root
  reachability and recovery. Apply through coordinated restart or rollout,
  reconcile HTTP, WebSocket sessions, jobs and cache generations on every
  replica, then verify login discovery and routing before admitting customers.
  A failed apply must preserve access to the original site. Block a return
  to single-tenant operation while another tenant or retained work requires it.

### Tenant workspace

- [ ] Compose the same authorized list, create, inspect, pause and resume
  flows in Leptos and Next.js. Both clients use the existing Root operations
  for the paginated list, provisioning and activity changes. The list carries
  the authoritative Root UUID and active profile. Next navigation requires a
  current Root authority response, and both workspaces discard drafts and
  observations on a session scope change. Browser verification of these flows
  and transactional provisioning of identity, languages, role and events
  remains open.
- [ ] Show the [Modules assignment view](../../rustok-modules/docs/implementation-plan.md#tenant-assignment-and-native-settings)
  in a tenant card. Present registered, allowed, enabled and effective
  state with reasons. The optional native module list and grant commands are
  wired on both clients. A lost response leaves the exact grant command
  available for retry. The combined installed-module view, link to the owner
  settings editor and tenant preference cutover to the shared
  [library](../../../libs/rustok-settings/docs/implementation-plan.md) remain open.
- [ ] Distinguish permission to manage available modules, install marketplace
  packages, supply tenant extensions, connect services and run scripts.
  Verify per-installation authorization and withdrawal with Modules and RBAC.
  Hide unsupported actions. Broad tenant permissions alone grant no execution.

**Evidence.** Extend the [two-company smoke](../../../../docs/operations/tenant-runtime-profiles.md#two-company-runtime-smoke)
with a Root session and two customer sessions. Exercise mode changes, stale
permissions, equal module slugs with different grants, disabled tenants,
direct URLs, requests and jobs. Record both Admin results and the existing
host-operator denial checks separately from the new Root commands.

On the SQLite server fixture,
`root_tenant_survives_single_to_multi_profile_transition` commits the Installer
binding, resolves sign-in and requests in the fixed profile, rebuilds the router
in the active multi-tenant profile, resolves each tenant by ID, and rejects a
return to fixed routing after adding a second tenant. The Tenant integration
tests verify that the owner can pause the other tenant. The server authority
test admits the direct Root SuperAdmin and denies a customer SuperAdmin, a
service credential, and the Root actor after membership removal.

## Open results

1. **Execute concurrent tenant provisioning evidence.** Run
   `tenant_ensure_concurrency_postgres` with two independent owner connections
   crossing the absence read before the advisory-lock insert barrier releases.
   **Done when:** one result is `created=true`, one is `created=false`, both
   return the same tenant, and one EN/RU locale seed set plus one `tenant.created` event
   are durable on the same SHA.

2. **Execute concurrent locale-policy replay evidence.** Run
   `locale_policy_concurrency_postgres` with the retained tenant-row barrier.
   **Done when:** identical calls converge on one revision, receipt and event
   set, while different-payload reuse remains a typed conflict on the same SHA.

3. **Execute cache recovery evidence.** Run exact UUID, wildcard, durable-ahead,
   deterministic lag, missed-publication and Redis loss/restoration scenarios.
   **Done when:** compiled and live multi-replica recovery passes on one revision
   without stale locale data beyond the documented reconciliation bound.

4. **Execute cross-backend migration evidence.** Run the source guard, retained
   PostgreSQL legacy-locale fixture and a real MySQL 8 incremental migration with
   an attempted second default row.
   **Done when:** the backfill ordering is proven and MySQL installs
   `default_tenant_guard` and rejects duplicate defaults.

5. **Execute focused trust and compile evidence.** Run Tenant Admin, Auth Admin,
   RBAC Admin, commerce context, storefront, lifecycle-bypass and host-authority
   guards/tests on one reconciled revision.
   **Done when:** formatting, source guards, targeted compile/tests and module
   validation pass without relying on the removed temporary PR workflow.

6. **Collect deployed/native parity.** Exercise representative tenant identities,
   mismatched routes, disabled/not-found tenants, module policy, locale selection,
   static public errors and cache invalidation in a composed host.

7. **Retain host-operator execution evidence.** Keep ordinary tenant requests and
   WebSocket host operations denied; prove the host-owned credential over HTTP
   GraphQL plus Events and Iggy native transports.
   **Done when:** no-header/wrong-token denial, read/manage hierarchy, audit
   identity, Iggy authenticated/resolved tenant secret ownership, overlap
   rotation, revocation and multi-replica parity pass on one reconciled SHA.

8. **Prove deployed company provisioning and isolation.** Use the
   [host operator lifecycle](../../../../docs/operations/tenant-runtime-profiles.md#company-lifecycle)
   to create two companies in one installation. Verify their Admin sessions can
   only read and update their own data, tenant credentials cannot manage
   companies, queued work only changes the target tenant, and a disabled
   company does not block operations on the active one. The opt-in
   [two-company runtime smoke](../../../../docs/operations/tenant-runtime-profiles.md#two-company-runtime-smoke)
   covers HTTP provisioning, sessions, scoped directories and suspension.
   The source-level owner/outbox checks are not worker or multi-replica
   deployment evidence.

9. **Keep ownership closed.** Platform adapters use the typed owner ports.
   Applications consume the operation they need through the host. Never read
   `tenant_locales` directly, select the first active tenant for authority or
   write module state outside Modules.

## Verification

```sh
npm run verify:tenant:fba
npm run verify:tenant:admin-boundary
node scripts/verify/verify-auth-admin-tenant-scope.mjs
node scripts/verify/verify-rbac-admin-tenant-scope.mjs
node scripts/verify/verify-commerce-tenant-locale-boundary.mjs
node scripts/verify/verify-tenant-admin-native-error-safety.mjs
node scripts/verify/verify-tenant-locale-policy-migration.mjs
node scripts/verify/verify-host-global-authority-boundary.mjs
cargo test -p rustok-api host_authority -- --nocapture
cargo test -p rustok-server host_authority --lib -- --nocapture
cargo xtask module validate tenant
cargo xtask module test tenant
cargo xtask module validate commerce
cargo check -p rustok-tenant-admin --features ssr
cargo test -p rustok-tenant-admin --features ssr tenant_admin_scope_requires_matching_tenant -- --nocapture
cargo check -p rustok-auth-admin --features ssr
cargo test -p rustok-auth-admin --features ssr auth_admin_scope_requires_matching_tenant -- --nocapture
cargo check -p rustok-rbac-admin --features ssr
cargo test -p rustok-rbac-admin --features ssr rbac_admin_scope_requires_matching_tenant -- --nocapture
cargo check -p rustok-commerce --all-features
cargo test -p rustok-commerce --test context_service_test -- --nocapture
cargo check -p rustok-events-module
cargo test -p rustok-events-module
cargo check -p rustok-iggy-connector-admin --features ssr
cargo check -p rustok-server --lib
cargo check -p rustok-storefront
cargo test -p rustok-auth-cli oauth_create_app -- --nocapture
cargo test -p rustok-tenant --test tenant_ensure_concurrency_postgres -- --nocapture
cargo test -p rustok-tenant --test locale_policy_concurrency_postgres -- --nocapture
cargo test -p rustok-tenant --test integration tenant_mutations_always_publish_outbox_events -- --nocapture
cargo test -p rustok-tenant tenant_read_port --test integration
cargo test -p rustok-tenant tenant_locale_policy --test integration
cargo test -p rustok-server --test lifecycle_bypass_guard
cargo test -p rustok-server --test tenant_locale_generation_guard
cargo test -p rustok-server tenant_locale_generation --lib
RUSTOK_CACHE_REAL_REDIS_URL=redis://127.0.0.1:6379/ \
RUSTOK_CACHE_REDIS_SERVER_BIN=/usr/bin/redis-server \
  cargo test -p rustok-server tenant_locale_generation --lib -- --ignored --nocapture --test-threads=1
```

The PostgreSQL locale fixture is `tenant-locale-policy-invariants` in
`docs/migrations/backfill-contracts.json`. A real MySQL 8 duplicate-default probe
is still required; source inspection is not a substitute.

## References

- [Commerce tenant-locale owner cutover](../../rustok-commerce/docs/tenant-locale-owner-cutover.md)
- [Host cache contract inventory](../../rustok-cache/docs/host-cache-inventory.md)
- [Events runtime adapter plan](../../rustok-events-module/docs/implementation-plan.md)
- [Host-global operator runbook](../../../../apps/server/docs/host-authority.md)
- [Closed #2680: host-global authority](https://github.com/RusTokRs/RusTok/issues/2680)
- [Closed #2740: Rust-host PostgreSQL role fixture](https://github.com/RusTokRs/RusTok/issues/2740)

## Change rules

1. Keep tenancy business logic, `TenantReadPort` and
   `TenantLocalePolicyPort` in this module.
2. Keep module lifecycle writes behind `ModuleLifecycleService` or
   `ModuleControlPlane`.
3. Treat tenant equality as mandatory before tenant permission admission, but do
   not disguise host-global resources as tenant-owned.
4. Do not infer host authority from a default tenant, first active tenant, OAuth
   application, scope, metadata, wildcard, built-in tenant role or magic UUID.
5. Do not store raw host tokens in tenant rows, OAuth rows, repository files,
   logs, URLs or browser storage.
6. Update this plan and the master verification cursor with every contract or
   status change. Never claim source, compile or live evidence that did not run.

## Verification

- Contract tests cover every public use case.

## Historical release verification handoff

The following is the July 31 snapshot, not the current tracker state.
The browser smoke workflow now creates its role over TCP against the same
PostgreSQL service used for migrations. Issue closure and the workflow source
do not establish execution evidence for the current SHA.

- Cycle: `cycle-001`
- Status: `blocked`
- Last verified at (UTC): `2026-07-31`
- Scope inspected: `tenant owner CRUD and provisioning concurrency; locale-policy CAS/idempotency and migration invariants; lifecycle outbox; cache generation; storefront and commerce owner scope; Tenant/Auth/RBAC Admin authenticated-resolved tenant equality; host-global Events, Iggy, System and Settings authority; tenant OAuth administration; native/HTTP GraphQL/WebSocket composition`
- Findings: `P0=3, P1=11, P2=1, P3=0` (Tenant-owner count; cross-owner issue #2680 is tracked separately with two P0 surfaces and one P1 transport-secret-lifetime defect)
- Fixed in this pass: `Tenant owner and directly related P0/P1/P2 corrections are merged in main through PR #2665; subsequent Channel, Index, Search, Email and Outbox Admin tenant-scope corrections are recorded in the cycle supplement; PR #2720 merged the typed fail-closed host authority contract; PR #2735 merged the host-owned opaque token digest policy, one-shot middleware removal, typed native/HTTP GraphQL admission, WebSocket denial, overlap rotation support, separate Iggy authenticated/resolved tenant secret ownership and host-audited Iggy native control as 1ce83819b077ef6e0df009fd5675f556315ef63a`
- Remaining risks or blockers: `same-SHA formatting, source guard, rustok-server compile/test and module validation are absent; both PostgreSQL races must rerun on the final revision; live Redis recovery, PostgreSQL backfill, real MySQL 8, deployed/native parity and remaining cache/RBAC inspection are required; issue #2680 still needs retained live host credential denial/admission, audit actor, rotation/revocation and replica parity evidence; issue #2740 blocks the available Rust-host evidence path because its PostgreSQL role fixture deterministically targets the wrong service container`
- Evidence: `source files, unit regressions and the operator runbook are merged at 1ce83819b077ef6e0df009fd5675f556315ef63a. On exact PR head a95cb0a768bddde9df985a8538501f8dfea63865, Rust-host workflow run 30644588800 and rerun job 91207769592 both failed before the server build: the role-creation step reported success, while the PostgreSQL service logged Role "rustok_browser" does not exist and the migration smoke reported password authentication failed. The cold migration dependency build did compile rustok-events, rustok-tenant and rustok-iggy-connector, but it did not compile rustok-server and is not sufficient host-authority evidence. CI and Hardening remained pending and Migration Compatibility/Ecommerce Hardening remained queued; none are claimed as passed. Browser E2E retained the known unrelated Next Admin sessionStorage-before-origin failures while Next Frontend passed. Connector-only local execution remains unavailable while github.com DNS resolution fails. Historical PostgreSQL race passes on b88e41d92815f9085467bfed4e0d62f6fc29f5c6 must be rerun.`
- Next action: `the CI owner must correct issue #2740 or provide another allowed exact-SHA execution path; then run the source/unit/compile gates, both Tenant PostgreSQL races, live Redis recovery, migration/backfill/MySQL evidence and retained host-authority parity before revisiting Tenant at the closing gate`
- Resume command: `node scripts/verify/verify-host-global-authority-boundary.mjs && cargo test -p rustok-api host_authority -- --nocapture && cargo test -p rustok-server host_authority --lib -- --nocapture && cargo check -p rustok-events-module && cargo check -p rustok-iggy-connector-admin --features ssr && cargo check -p rustok-server --lib && cargo test -p rustok-tenant --test tenant_ensure_concurrency_postgres -- --nocapture && cargo test -p rustok-tenant --test locale_policy_concurrency_postgres -- --nocapture`

### Permanent tenant identity

Migration 000015 claims each existing and newly inserted tenant UUID in
`tenant_uuid_witnesses`. The claim survives tenant deletion and dependent
cascades. UUID updates and witness deletion/replacement are forbidden;
conflict-do-nothing and rolled-back births consume nothing. SQLite normalizes
UUID text/blob forms and PostgreSQL uses a nonwaiting per-UUID advisory
fence. Slug/domain changes and reuse with a fresh UUID retain their current
contract. On SQLite the natural-key insert guard ignores a duplicate slug or
non-null domain before INSERT OR REPLACE can delete the tenant that owns it.
Pre-cutover deleted IDs and privileged DDL/restore are outside this guarantee.
Regression sources authored; migration execution remains pending.
