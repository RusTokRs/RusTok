---
id: doc://docs/architecture/database.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# Platform Data Schema

This document provides a top-level map of RusToK write-side and read-side schemas.
It does not replace migrations, entities and local docs of modules.

## Sources of Truth

Canonical source of truth for DB structure:

- migrations in `rustok-migrations` and module-owned migration sources
- SeaORM entities in `apps/server/src/models/_entities` and module crates
- local docs of modules for module-owned storage contracts

This document is only needed as a central summary layer.

## Common Invariants

- `tenant_id` remains the main isolation boundary for platform and module data
- write-side tables are considered source of truth for domain state
- denormalized index/read tables are not considered source of truth
- JSONB is allowed for settings, config and flexible payloads, but not as the final
  canonical form for localized business text

## Migration release boundary

Every stable release freezes its published migration history, including patch
and independently published native-module releases. Only unpublished changes
may be consolidated, with preservation of schema, canonical data, dependency
ordering, installer bootstrap and execution/recovery phases. Prereleases use
disposable development/test databases.

The [canonical guide](../guides/safe-database-migrations-and-squashing.md) records
current tooling limits and the implementation gates for observed PostgreSQL
schema/data comparison. The [technical ADR](../../DECISIONS/2026-11-03-migration-consolidation.md)
is accepted. Rust source planning and bounded fresh-install comparison are
implemented. Release sealing and controlled consolidation admission remain
unimplemented. Existing operation-summary digests are insufficient evidence of
an actual database's schema.

## Multilingual Storage Contract

The current target platform pattern:

- base business tables store language-agnostic state
- localized short texts live in `*_translations`
- heavy localized content may live in `*_bodies`
- [Channel language policy](../../DECISIONS/2027-01-01-channel-owned-language-policy.md) manages delivery locale and fallback, not ownership
  of localized fields or project isolation.
- Current-runtime `tenant_locales` remains under its existing owner until the
  coordinated Channel cutover; preserve revision/CAS, fallback integrity and
  durable receipts during migration. It is not the accepted language authority.
- locale storage follows a single normalized contract with a safe width of
  `VARCHAR(32)`
- widening locale columns to `VARCHAR(32)` is considered a safe forward migration:
  rollback must not narrow such columns back and risk losing valid BCP47-like tags
- Pages keeps localized title, slug, and SEO metadata in `page_translations`;
  `page_translations.revision` and the content-free
  `pages_translation_changes` journal support owner-safe Translation metadata
  apply without moving page copy into the Translation control plane

If an old module uses a mixed storage pattern, this is considered a
migration target, not a desired baseline.

## Foundation Tables

Foundation storage includes:

- `tenants`
- `users`
- `sessions`
- `install_sessions`
- `install_step_receipts`
- `install_http_jobs`
- `platform_settings`
- `tenant_modules`
- `tenant_locales`
- `oauth_apps`
- `sys_events`
- `owner_operation_receipts`

### What Matters Here

- `tenants`, `tenant_locales`, and `tenant_locale_policy_receipts` define the
  tenant locale-policy aggregate and its durable replay evidence
- `sessions` and auth-related tables support the auth/session lifecycle
- `install_sessions` and `install_step_receipts` capture resumable installer
  state, input checksums, outcomes and diagnostics; secrets are not stored there
- `install_http_jobs` is host-runtime durable state for the asynchronous HTTP
  wizard job itself. Its `session_id` is an opaque reference because the target
  install database may differ from the server runtime database; the optional
  output projection is bounded and failure text is stable/public-safe.
- `platform_settings` currently stores generic tenant platform categories, but it
  is not a semantic owner. The accepted settings architecture requires every
  surviving category to move behind its consuming owner with typed validation,
  revision, activation, migration, and secret-handle semantics.
- `tenant_modules` currently stores explicit static module enablement intent and
  settings JSON. It participates in the `rustok-modules` owner aggregate with
  `module_static_tenant_lifecycle`; disable retains the row. The accepted target
  adds exact schema-digest/state semantics and active-schema validation before
  re-enable hooks.
- `sys_events` remains a transactional outbox table, not a generic audit dump
- `owner_operation_receipts` is the shared durable ledger for owner-scoped
  idempotent operations. It contains request hashes and redacted terminal
  outcome evidence, not localized business data.

See [Settings and Configuration Architecture](./settings.md) for the current
storage inventory, known gaps, and target lifecycle/data model. Generic JSON
storage does not authorize cross-owner reads of `platform_settings` or
`tenant_modules`.

## Installer Storage

The hybrid installer uses `rustok-installer` as a support crate for
typed plan/state/receipt contracts. Its persistence in `apps/server` must
follow these rules:

- `install_sessions` stores session-level state, profile, environment,
  redacted plan snapshot and current status;
- `install_step_receipts` stores step outcome, input checksum, installer
  version, timestamp and diagnostic payload;
- final installed/adopted marker and deployment metadata can be reflected in
  `platform_settings` under the `installer` category;
- plaintext secrets are not written to installer tables; only redacted
  values or references to a secret backend are allowed;
- production installs require explicit PostgreSQL engine, while SQLite remains
  a local/demo/test mode.

## RBAC Tables

RBAC source of truth lives in relation tables:

- `roles`
- `permissions`
- `user_roles`
- `role_permissions`

They support the permission/runtime contract and must not be duplicated in
alternative ownership tables without a clear architectural reason.

`rustok-rbac::RbacModule` owns the migrations that enforce tenant integrity
across these relations and persist the durable permission-invalidation
generation. The platform migrator composes those module-owned migrations.

The owner also persists `rbac_role_assignment_history` for committed operator
replacements of existing users' assignments. The journal stores exact role
snapshots and is not an authorization source or an outbox projection. Only the
tenant is a live foreign key. See the [role-assignment history ADR](../../DECISIONS/2026-12-11-rbac-role-assignment-history.md)
for transaction, lifecycle and rollout constraints.

## Auth and OAuth Storage

`rustok-auth` owns OAuth applications, authorization codes, refresh tokens,
consents, and invite-consumption audit links. Relations from codes, tokens, and
consents to applications and users are tenant-composite database constraints;
invite-consumption user links enforce the same tenant equality while preserving
their delete-to-null audit behavior.

OAuth protocol tables are an explicit RLS exception because an unauthenticated
request must resolve a globally unique `client_id` before a tenant context exists.
After resolution, database relations and server queries remain tenant-composite,
and app state, grant, scope, consent, user, RBAC, and session checks fail closed.

OAuth application name and description live in tenant-safe
`oauth_app_translations`; `oauth_apps` retains protocol identity, credentials
and lifecycle state. Legacy copy uses storage-only `und`, while runtime reads
require an exact effective locale and never treat `und` as fallback.

## Module Artifact Control-Plane Storage

`rustok-modules` owns tenant-scoped artifact installation, lifecycle, data,
secret, scheduling, delivery, and binding-operation persistence. Tenant-bound
tables use explicit tenant predicates plus PostgreSQL RLS. In particular,
`module_artifact_binding_operations` contains durable idempotency request and
response data, so claim, completion, abandonment, replay, and recovery must run
inside a transaction with `rustok.tenant_id` configured. A caller-supplied
`tenant_id` predicate alone is not considered a sufficient isolation boundary.

## Translation Control-Plane Storage

`rustok-translation` keeps owner-localized data outside its schema. Its
`translation_inventory_resources` and `translation_provider_checkpoints` tables
form a rebuildable identity projection guarded by tenant/provider cursor CAS.
Bounded full-rescan replaces one provider projection atomically and preserves
the captured change cursor for subsequent replay.

Durable authoring state lives in `translation_jobs`,
`translation_job_items`, `translation_proposals`, and
`translation_apply_operations`; successful owner outcomes live in
`translation_apply_receipts`, while privileged recovery commands are audited
in `translation_apply_recoveries`. Append-only assignment and cancellation
commands live in `translation_item_assignments` and
`translation_job_cancellations`; active assignment remains on the job item.
Explicit blocked-item retry commands live in `translation_item_retries`.
`translation_job_progress` is a content-free derived projection of workflow
states, assignments, required/optional units, approved/applied units, completed
resources, and character workload. Workflow mutations refresh it in their
transaction, and an authorized rebuild verifies source/proposal digests and
owner receipt evidence before repairing drift.
Job items may retain typed source snapshots for review under explicit workflow
retention policy, but inventory rows never store source or translated text. All
workflow rows are tenant-scoped, use logical owner identities rather than
cross-module foreign keys, and treat owner tables as canonical. Proposal
creation, review submission, approval, assignment, cancellation, retry, apply,
and recovery persist separate idempotency/request-hash bindings. Apply operations
retain the exact approved patch and an expiring owner-execution lease before
owner invocation. Recovery and cancellation records retain their operator
reason privately; shared workflow events remain content-free. Item state
changes use revision CAS, and `applied` is committed only with a validated
stable owner receipt. A non-empty job becomes `completed` only when every item
is `applied`, `excluded`, or `cancelled`; conflicts, stale items, and blocked
items remain unfinished.

## Content-family Storage

The current content baseline is built around:

- `nodes`
- `node_translations`
- `bodies`

Principle:

- `nodes` owns language-agnostic state
- `node_translations` owns localized short fields
- `bodies` owns heavy localized content

## Blog-family Storage

Blog Category storage follows the canonical Taxonomy ownership boundary rather
than a live Blog-local translation mirror:

- `blog_categories` remains Blog-owned for module membership, settings, positive
  owner revision, and local command invariants;
- Category identity is shared with the canonical Taxonomy owner by ID within
  the tenant; the temporary Blog-to-Taxonomy Category binding table is retired;
- canonical Category localized `name`, `slug`, `description`, route aliases and
  hierarchy projection live in Taxonomy-owned Category storage;
- historical migration `m20260824_000020_backfill_blog_categories_to_taxonomy`
  copied donor Category data into same-ID Taxonomy ownership in the former
  unreleased development chain;
- historical migration `m20260828_000021_retire_blog_category_legacy_storage`
  retired the Blog-local donor translation and change tables after matching
  same-ID ownership. These historical cutover steps are not active entries
  in the consolidated `m20261029_000001_create_blog_schema` baseline;
- the current baseline creates only the canonical Blog Category membership
  and owner settings; no Blog-local translation donor or binding table is
  reintroduced.

The former Blog `blog/category` Translation provider and Blog Category change
journal are retired. Translation of canonical Blog Category copy is Taxonomy-owned;
no control-plane apply path should recreate direct writes to the dropped Blog
donor tables.

## Navigation-family Storage

Navigation menu localization is one exact locale aggregate:

- `menus` owns language-neutral location, timestamps, and a positive resource
  revision;
- `menu_translations` owns the exact menu `name` and its positive aggregate
  locale revision;
- `menu_items` owns the language-neutral nested tree, position, public URL, and
  icon;
- `menu_item_translations` owns exact item `title` rows; it has no independent
  revision because it changes only through the parent menu-locale aggregate;
- `navigation_translation_changes` is Navigation's append-only, content-free
  owner cursor journal, recording resource/target revisions, operation,
  lifecycle, and locale without copy values.

Translation applies menu copy only through `MenuService`. The owner validates
that one locale covers the menu name and every item exactly once, then commits
the full target aggregate, cursor evidence, and shared durable owner-operation
receipt in one transaction. Navigation does not emit or claim a generic menu
outbox event for this workflow.

## Commerce-family Storage

Commerce storage remains a split-domain family, but the top-level base consists of:

- `products`
- `product_translations`
- `product_variants`
- `variant_translations`
- `prices`
- `product_images`
- `product_variant_axes`
- `product_variant_axis_values`
- `product_attribute_groups`
- `cart_line_item_translations`
- `order_line_item_translations`

Native product catalog attributes extend this baseline through
product-owned tables:

- `product_attributes`, `product_attribute_translations`, `product_attribute_options`
- `catalog_categories`, `catalog_category_closure`
- `catalog_category_seo_translations` for Product-owned localized Category SEO on PostgreSQL
- `product_attribute_schemas` and schema/group/binding tables
- `category_attribute_schema_assignments`, `category_attributes`, `category_attribute_groups`
- `product_categories`, `virtual_category_product_assignments`
- `product_attribute_values`, `product_variant_attribute_values` and related localized value/option tables (with detached values tracked across category/schema rebinding)

Product Category canonical localization is a cross-module ownership exception to the usual
module-local `*_translations` pattern. On PostgreSQL, same-ID Product Category bindings point at
Taxonomy-owned Category identity, localized `name`/`slug`/`description`, routes and hierarchy.
Migration `m20260829_000018_retire_product_category_legacy_translations` fails closed on incompatible
Taxonomy ownership or Product SEO drift and then irreversibly drops the historical
`catalog_category_translations` donor. Product keeps localized `meta_title`/`meta_description` in
`catalog_category_seo_translations`. Non-PostgreSQL backends retain the legacy Product Category
translation donor/read/write path until they acquire an equivalent Taxonomy cutover.

And the same principle applies elsewhere: base rows are language-agnostic, and localized fields
remain in their demonstrated owner-specific storage rather than being duplicated across modules.

### Native shipment movement provenance (2026-11-01; source only)

Inventory owns `inventory_shipment_stock_proofs`, introduced only by additive
`m20261101_000025_create_shipment_stock_proofs`. Its global primary key is
`fulfillment_item_id`; immutable columns bind tenant, Order, F, Order line, explicit nullable
saved Variant, planned quantity and original inventory item/reservation/location. Checked
cumulative shipped and outstanding restored quantities describe only new native movements.
Nullable SKU identity is all-null or all-present for physical allocation fields. Tenant/F and
tenant/line indexes support exact proof/overlap reads. These are logical owner identities,
not cross-owner foreign-key ownership or Product/Pricing eligibility.

Tentative preparation key probes always roll back; physical stock/reservation/proof writes
commit only on F's caller transaction with its progress/provider checkpoint. PostgreSQL line
advisory and SQLite write-fence semantics are unexecuted source, not SQL certification.
No history is backfilled from counters, zero/deleted reservations, cancellation, provider
metadata or return receipts. Nonempty migration down refuses rather than deleting provenance.
The existing `inventory_return_restocks` global return-item PK and all applied migration
payloads remain unchanged. Exact return receipt replay precedes the new shipment dependency.

The [owning amendment](../../DECISIONS/2026-10-21-shipment-stock-port-and-return-restock.md#shipment-identity-and-native-movement-provenance-amendment-2026-11-01)
and [source record](../../crates/modules/rustok-commerce/contracts/evidence/shipment-stock-provenance-source.json)
record the unexecuted migration and remaining compilation, SQL/rollback/carrier, event/outbox/
Index and deployment gates. No schema installation or full Product step-8 completion is claimed.

Fulfillment's forward-only `m20261101_000121_enforce_provider_effect_admission`, ordered after
`m20261003_000120_create_checkout_identity_anchor`, corrects the existing journal's single-row
state/identity guards for PostgreSQL/SQLite. It adds no shipment table or history and rewrites
no rows/applied payloads. Pending/Executing require null outcome evidence, ERROR never directly
reclaims Executing, explicit no-effect resolution preserves identity as Pending, and success
resolution preserves recorded references. F121 also prohibits replacing/clearing any retained
nonnull provider result/reference and permits explicit promotion of an identical quarantined
result. Runtime resolution preserves its original completion time; no historical row is repaired
or reinterpreted. Native proof/stock and final F receipt commits recheck elapsed budgets, without
claiming database statement timeouts. F121 and I025 are both unexecuted; coordinated
rollout drains old stock/provider writers before installation and matching binary enablement.


## Registry / Marketplace

Registry storage for publish/governance is also aligned with the same multilingual contract:

- `registry_publish_requests`
- `registry_publish_request_translations`
- `registry_module_releases`
- `registry_module_release_translations`
- `registry_module_owners`
- `registry_governance_events`

Principle:

- base rows publish/release hold language-agnostic state, typed principals, status,
  artifact storage keys and `default_locale`
- module display metadata (`name`, `description`) lives in dedicated translations tables,
  not in base rows
- ownership and governance audit trail remain language-agnostic persistence
- `registry_governance_events.details` is considered an internal audit payload, not a canonical
  multilingual business copy

## Flex

`flex` is a capability slice, but it follows the same storage contract.

The current live baseline includes:

- `flex_schemas`
- `flex_schema_translations`
- `flex_entries`
- `flex_attached_localized_values`
- `flex_field_definition_cache_generation`

Product stores its localized attached fields in `product_attached_localized_values`,
with a tenant-scoped foreign key to `products`. The Product cutover moves only
Product rows. Donors pending migration continue to use the shared table.

Current-state conclusion:

- schema-level language-agnostic state lives in base tables
- localized schema copy lives in translations tables
- attached localized values are moved to dedicated locale-aware storage
- Flex owns the singleton field-definition cache-generation table; donor modules own only the
  triggers on their own field-definition tables and declare the Flex migration as a dependency
- cleanup/backfill of legacy inline localized payloads must happen through migrations,
  not through constant runtime fallback to base-row JSON

## Index/Read-side Tables

The rewritten `rustok-index` owns a generic JSONB persistence schema selected by
the accepted storage ADR. Its module migration source creates:

- `index_schemas` for versioned schema JSON and SHA-256 fingerprints;
- `index_entities` for tenant-leading schema/entity/locale keys, monotonic source
  `DECIMAL(20,0)` source versions, payloads, and tombstones;
- `index_links` for independently relational ordered links bound to the exact
  source entity version;
- `index_inbox` for durable delivery deduplication and processing leases;
- `index_checkpoints` for ingestion and rebuild cursors;
- `index_jobs` for bounded schema/index/rebuild/reconciliation work;
- `index_consistency_findings` for drift and repair diagnostics.

The [Index migrations](../../crates/modules/rustok-index/src/migrations/mod.rs)
also maintain job recovery audits, finding lifecycle events, repair commands,
recovery decisions and the PostgreSQL storage identity. Rebuilding derived
records must preserve the operational history and storage identity.

Locale-neutral records use the empty locale sentinel in the non-null composite
key. The initial schema is unpartitioned. Secondary index maintenance and
partition admission have separate [operator checks](../../crates/modules/rustok-index/docs/operations.md).
`PostgresMutationStore` applies the inbox receipt, entity or tombstone and
links atomically under source-version checks. Materialized queries check
persisted schema readiness and read the page and optional exact count in
one PostgreSQL snapshot.

The filtered Product list uses Query Graph Direct and needs no catalog
copy in these tables. The [planned shared PostgreSQL join](../../crates/modules/rustok-index/docs/implementation-plan.md#shared-postgresql-joins)
uses only owner-published live reads on a common snapshot. It has no
serving admission.

Removed Index v1 tables such as `index_content`, `index_products`,
`index_product_categories`, and `index_product_attribute_values` are not part of
the database baseline. Any Search or host caller that names those historical
projections is a rewrite blocker. Index persistence is a derived read model:
source modules remain authoritative and Index must never query their tables
directly.

[Search still references the retired category and attribute tables](../../crates/modules/rustok-search/docs/implementation-plan.md#catalog-search-without-retired-index-tables).
The migration must preserve channel-specific and global scopes separately,
including explicit false flags in the precedence from attribute defaults
through schema and category overrides to channel settings. Product determines
which public values and memberships are effective. Search owns its stored
document fields and ranked facets. The Product-owned
`virtual_category_product_assignments` table alone does not establish that
virtual memberships are populated or refreshed by the generic Index.

## Workflow Storage

`rustok-workflow` owns its own module storage:

- `workflows`
- `workflow_steps`
- `workflow_executions`
- `workflow_step_executions`
- `workflow_versions`

This is a module-owned schema, not a generic platform queue layer.

## Media and Storage Layer

Media metadata remains module-owned, while file bytes are handled through a shared
storage runtime.

Base media tables:

- `media_assets`
- `media_translations`
- `media_translation_changes`

`media_translations` stores exact normalized locale rows and owner-local
optimistic concurrency revisions. `media_translation_changes` is an append-only,
tenant-scoped cursor log used to repair translation inventory projections; the
same owner transaction also emits a content-free target-change event.

Storage backend configuration lives not in per-file SQL contract, but in
typed runtime settings.

## What Not To Do

- do not consider a summary document as a replacement for migrations
- do not use read-side tables as write-side authority
- do not store localized business text in base rows if the module already follows the
  parallel-localized-record path
- do not blur ownership of module-owned tables between host and module crate

## Related Documents

- [Module Architecture](./modules.md)
- [Domain Event Flow Contract](./event-flow-contract.md)
- [i18n Architecture](./i18n.md)
- [Module and Application Registry](../modules/registry.md)
