# `rustok-tenant` Documentation

`rustok-tenant` — canonical tenancy module of the platform. It defines the tenant
domain contract for independent customer workspaces sharing one deployment.
The host resolves a workspace; Channel selects a delivery surface within it.
A tenant identifier selects a scope, not permission to access it. Auth/RBAC and
each serving or background owner must enforce that scope independently.

For [single-site deployments](../../../../docs/operations/tenant-runtime-profiles.md#production-single-tenant)
the same owner enforces active status.
The host pins the installation UUID and skips request-based routing. Both
profiles use the [same CacheService path](../../../../apps/server/docs/CACHE_STAMPEDE_PROTECTION.md)
for generation-checked resolution. [Channel owns language policy](../../../../DECISIONS/2027-01-01-channel-owned-language-policy.md);
Tenant locale storage, commands and cache described below are current-runtime
evidence pending the coordinated ownership cutover. Changing a Channel
language does not require a new installation or a login form field.

## Root Tenant

Tenant stores one permanent installation binding. Installer establishes it
on verified completion or reconciles unique completed installation evidence.
The selected tenant remains active and its UUID survives runtime profile
changes. The tenant owner rejects suspension and the schema protects the
binding and its referenced row.

The [Root administration API](../../../../docs/operations/tenant-runtime-profiles.md#root-tenant-administration)
uses a current direct Root Tenant SuperAdmin session. Tenant owns identity
and lifecycle. Auth and RBAC own the principal, and Modules owns native
module grants and their effective policy.

Leptos mounts Root administration in the Tenant module after browser
authentication. Next Admin mounts it at `/dashboard/tenant` and exposes its
navigation entry after the Root API confirms access. The workspace shows the
active deployment profile and, in multi-tenant mode, tenant provisioning,
activity and native module assignments. Profile changes use the deployment
procedure in the runtime profile guide.

## Purpose

- publish the canonical tenant identity, lifecycle and tenant-module read surfaces;
- keep tenant-aware domain logic inside the module;
- keep `apps/server` in the middleware/cache adapter layer role, not as owner of the tenancy domain.

## Scope

- tenant and tenant-module entities/DTOs/read services;
- owner-service creation, reads, metadata and active-state updates, module-state
  projections and tenant settings. These methods do not imply tenant-admin
  authority to manage other companies or a hard-delete endpoint;
- schema guard for tenant settings (object JSON + depth/key/payload limits);
- transactional publication of tenant lifecycle and locale-policy
  events from every owner mutation, including installer/bootstrap tenant creation;
- concurrent-idempotent `ensure_tenant`: a losing unique-slug insert re-reads and
  returns the committed tenant rather than leaking a DB error. A supplied
  nonblank canonical domain must agree with the existing row on either replay
  path; reuse never renames a tenant or rewrites its domain;
- explicit tenant creation resolves both unique violations and empty SQLite
  `INSERT … RETURNING` results from the natural-key guard after rolling back its
  savepoint. A duplicate slug or domain returns the corresponding owner conflict;
- incremental locale-policy migration that seeds one enabled default row for any
  legacy tenant created before `tenant_locales` existed, before new invariants are installed;
- cross-backend locale-policy constraints: PostgreSQL and SQLite use filtered unique
  indexes, while MySQL uses a generated nullable tenant UUID plus a unique index so
  every supported backend rejects multiple default locales for one tenant;
- tenant-scoped business rules consumed by other platform modules;
- invariants of the multi-tenant model: `tenant_id`, tenant filtering and tenant-scoped module enablement.

## Integration

- SQLite exposes the read-only `tenant_identity_keys(id)` database projection
  for transactionally matching a stored tenant key without exposing tenant
  attributes. It preserves the exact storage class and does not grant authority
  or replace `TenantReadPort`. The static module owner uses it to reject
  ambiguous or orphaned module state in the same SQLite snapshot. A separate
  SQLite `NOCASE` index supports case-insensitive lookup of supported UUID
  text forms without changing the exact key required by foreign keys. Applying
  `m20261103_000003_tenant_identity_index` installs this index.

- `apps/server` owns only the middleware resolution entry point, cache infrastructure and runtime bootstrap around the tenant resolver path;
- Host payment-provider recovery enumerates all tenants through
  `TenantService::list_tenant_statuses_after`. Only the UUID and observed
  active state cross the owner boundary. Disabled tenants remain eligible for
  settlement of durable effects admitted before deactivation; this projection
  never authorizes traffic or new payments.
- Host artifact delivery enumeration uses `TenantService::list_active_tenant_ids_after`:
  the owner filters active tenants in the database, selects only IDs, and returns
  at most 100 strictly ascending UUIDs after an exclusive cursor. SQLite's
  partial index `idx_tenants_active_uuid_cursor` matches the normalized UUID
  key used for sorting and resuming across TEXT and BLOB rows; it does not
  rewrite tenant IDs or change foreign-key storage. PostgreSQL keeps native UUID
  ordering. It is a live
  projection, not a snapshot or authorization decision. Activation behind the
  cursor is observed on the next sweep; administrative offset pagination uses a stable timestamp/UUID ordering and
  returns an empty page for out-of-range offsets. Each call reads its total
  and page rows from one snapshot, but successive calls do not freeze the
  target list across pages.
- tenant context is resolved by `uuid`, `slug` or `host` before entering business logic; the module-owned `TenantReadPort` covers read projection lookup by id/slug/domain for host resolver/provisioning consumers; `apps/server` resolver uses this port on the cache-miss path instead of raw entity lookup, installer seeding uses the owner provisioning command; final verification
  uses the same slug projection against the caller-owned transaction so the
  tenant and its Auth/RBAC checks observe a common database snapshot;
- SQLite tenant metadata reads by UUID, slug, domain and default-active lookup,
  plus the administrative list and provisioning reuse, decode stored BLOB,
  hyphenated TEXT and compact TEXT UUIDs as typed values. UUID lookup uses the
  case-insensitive identity index and rejects duplicate encodings of the same
  UUID rather than picking a row. Normalization belongs to the SELECT list:
  it does not rewrite keys or change foreign-key comparisons. SQLite Tenant
  metadata updates and locale-policy replacement bind the exact stored parent
  key for each write, including locale rows and idempotency receipts.
- Tenant create/update and domain lookup share the host resolver's ASCII hostname
  validator. Case and one final DNS root dot do not create a distinct domain
  claim. Blank create input stores no domain; on update an omitted field
  preserves the claim, while a supplied blank value clears it. Malformed
  nonblank input fails validation instead of querying a different host;
- Update compares the validated patch under the tenant write fence. Empty and
  equivalent patches return the locked snapshot without advancing `updated_at`
  or emitting `tenant.updated`; a real change still commits atomically with
  its lifecycle event. A PostgreSQL row-lock race fixture checks one event
  for two concurrent equivalent updates;
- Events owns delivery selection. The host supplies its transactional publisher to Tenant for lifecycle and locale-policy writes. The installer resolves the database publisher through Events before seeding the tenant;
- `TenantService::new` supports readers. `TenantService::with_event_bus` admits event-producing writes. A missing or failing publisher rolls back the mutation and any locale receipt;
- installer/bootstrap callers delegate tenant creation to `ensure_tenant`; its owner-side replay keeps independent provisioning calls idempotent without host-local retries;
- tenant admin overview checks `tenants:(read|list|manage)` after matching authenticated and resolved tenants. The optional module list separately requires `modules:(read|list|manage)`; without those permissions it is omitted, not reported as disabled;
- tenant admin native server-function transport consumes host-provided `rustok_api::HostRuntimeContext` for DB access and the shared owner-issued effective-policy reader; it must not import a host-wide `AppContext` or reconstruct availability from tenant rows. Availability
  and the source badge are read from the same owner-issued policy snapshot;
- Redis/in-memory cache semantics and cross-instance invalidation belong to the host cache layer, but must remain synchronized with the module contract;
- The [host operator lifecycle](../../../../docs/operations/tenant-runtime-profiles.md#company-lifecycle)
  uses host authority, not the tenant admin surface. Creating a company
  composes Tenant, Auth, RBAC and the owner outbox in one transaction.
  Active-state changes publish the normal tenant event; serving replicas
  reconcile their routing caches via the host generation pipeline.
- Module enablement and static settings writes go through
  `ModuleLifecycleService` / `ModuleControlPlane`, which own policy checks,
  lifecycle revisions and receipts. `TenantService` exposes no low-level
  module-state or module-settings writer; SEO defaults use the host-composed
  lifecycle path rather than editing the tenant module row directly;
- The read-only tenant-module override projection matches both native and
  supported text tenant UUIDs in SQLite without changing stored keys. It
  preserves an unset enablement intent, and a duplicate logical override
  fails instead of returning an arbitrary row or applying feature defaults.
  These reads do not replace the Modules effective-policy or admission ports.
- PostgreSQL Pages writes obtain a nonblocking shared Modules slug gate
  before reading tenant-module settings, including the absent-override case.
  The settings query runs after admission at READ COMMITTED; SQLite callers
  retain their existing early write reservation;
- locale-policy writes lock the tenant before looking up the durable receipt or
  comparing revisions. PostgreSQL/MySQL lock the parent row; SQLite reserves
  its writer slot with a zero-row statement before resolving the exact parent
  key, so the fence itself cannot fire row-update triggers. Identical concurrent commands replay the
  winner in one transaction; new stale commands still conflict. Replay
  verifies that the stored response matches the requested tenant, next
  revision, default and locale entries. Later changes do not invalidate an
  exact historical replay, and existing response ordering is preserved.
  Locale rows are inserted in bounded statements so large replacements do not
  hit SQLite's parameter limit; all batches still share one transaction,
  revision, receipt and event set. The Leptos editor delegates validation to
  Tenant, with the native request-body byte limit rather than an independent
  100-row restriction;
- locale-policy reads obtain the tenant default and locale rows in one
  statement. SQLite resolves the parent through the same indexed UUID
  representations as tenant metadata, rejects ambiguous parents, and joins
  locale rows only on the exact stored parent key. Reads reject mixed or
  negative persisted revisions and return entries
  with the default first, then in canonical tag order, matching new command
  responses without changing existing receipt payloads or request hashes;
- the retained PostgreSQL locale race uses two independent owner connections and an explicit tenant-row lock barrier, then proves one revision, one receipt and one locale event set survive the identical-key race while different payload reuse remains a typed conflict;
- the retained PostgreSQL ensure race uses an advisory-lock insert trigger so both owner connections pass the absence read before one unique winner commits; both calls return the same tenant while only one EN/RU locale seed set and one `tenant.created` event persist;
- resolver invariants in the host middleware integration path are captured by tests in `apps/server/tests/tenant_resolver_invariants_test.rs` (header/host/subdomain + disabled/not-found semantics);
- the resolver uses positive and negative caches only with a trusted generation
  and a healthy invalidation listener. While the listener is starting, stopped
  or degraded, routing reads the tenant owner directly and does not populate
  the cache. This trades additional database reads for fresh routing during
  known degradation; with a healthy listener, invalidation still follows
  asynchronous event delivery.
- observability for tenant runtime is published by the host layer via `/metrics`, including cache hit/miss, coalesced requests and active/inactive tenant signals;
- any tenant-scoped runtime guarantees require synchronization of module docs and server docs.

## Verification

- `cargo xtask module validate tenant`
- `cargo xtask module test tenant`
- `npm run verify:tenant:fba`
- `node --check scripts/verify/verify-tenant-fba.mjs`
- `node scripts/verify/verify-tenant-locale-policy-migration.mjs`
- PostgreSQL backfill fixture `tenant-locale-policy-invariants` from `docs/migrations/backfill-contracts.json`
- MySQL migration execution proving `default_tenant_guard` rejects a second default locale for the same tenant
- `cargo test -p rustok-tenant --test tenant_ensure_concurrency_postgres -- --nocapture`
- `cargo test -p rustok-tenant --test integration tenant_mutations_always_publish_outbox_events -- --nocapture`
- `cargo test -p rustok-tenant tenant_read_port --test integration` for FBA read-port runtime smoke (deadline, typed error mapping, slug/domain lookup, inactive degraded mode)
- `cargo test -p rustok-tenant tenant_locale_policy --test integration` for sequential CAS, durable receipt replay and key-reuse conflicts
- `cargo test -p rustok-tenant --test locale_policy_concurrency_postgres -- --nocapture` for the retained two-connection PostgreSQL idempotency/CAS race; it uses `RUSTOK_TENANT_TEST_DATABASE_URL` or `DATABASE_URL`
- server lifecycle tests proving all runtime module-state writes use the control plane
- `cargo test -p rustok-tenant --test integration sqlite_active_tenant_cursor_orders_text_and_blob_uuid_keys_together` covers mixed SQLite UUID storage and resuming after cursor deletion.
- `cargo test -p rustok-tenant --test integration sqlite_tenant_metadata_reads_legacy_text_ids_without_rewriting_keys` covers routing and provisioning reads of legacy SQLite UUIDs.
- `cargo test -p rustok-tenant --test integration sqlite_locale_policy_follows_the_exact_text_backed_tenant_identity` covers localized text-backed tenants, exact child matching, empty policies, and ambiguous parents.
- `cargo test -p rustok-tenant --test integration sqlite_tenant_and_locale_writes_preserve_text_keys_and_receipts` covers legacy text-key writes, rollback, CAS and replay without changing foreign-key representation.
- targeted tests for tenant CRUD, resolver invariants and cache-aware integration path

## Related documents

- [README crate](../README.md)
- [Implementation plan](./implementation-plan.md)
- [Server docs](../../../../apps/server/docs/README.md)
- [Cache stampede protection](../../../../apps/server/docs/CACHE_STAMPEDE_PROTECTION.md)
