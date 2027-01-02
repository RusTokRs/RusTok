---
id: doc://docs/architecture/settings.md
doc_type: current_and_target_contract
status: current
owner: platform-architecture
canonical_for:
  - platform-settings-map
  - module-settings-lifecycle
  - settings-localization
language: markdown
---
# Settings and Configuration Architecture

This document is the canonical map for platform and module settings. It records
current executable truth separately from the accepted target in
[`2026-09-22-platform-module-settings-architecture.md`](../../DECISIONS/2026-09-22-platform-module-settings-architecture.md).

The target is accepted and partially implemented. A row marked **gap** below must not
be described as already safe merely because a schema, UI form, or helper type exists.

## Why settings need their own architecture

"Settings" currently covers deployment input, tenant policy, module configuration,
domain configuration, secrets, translated copy, and optional integrations. Those have
different owners and lifecycle semantics. One generic JSON table cannot make them one
domain.

The unifying contract is not one table. It is one vocabulary and one set of rules for:

- semantic ownership and typed validation;
- scope and effective context;
- defaults, materialization, and precedence;
- revision, idempotency, and atomic events;
- disable, re-enable, update, rollback, reset, and purge;
- unconditional dependencies, tenant integrations, and contextual capability
  requirements;
- localization and secrets;
- runtime activation and operator-visible state.

## Canonical vocabulary

| Term | Use |
| --- | --- |
| Deployment configuration | Typed process/node input loaded by a host before or during composition |
| Durable setting | Operator/tenant intent persisted by its semantic owner |
| Normalized document | Complete value accepted by one exact schema digest |
| Desired state | Persisted operator intent |
| Effective state | Desired state after dependency, policy, channel, maintenance, and provider evaluation |
| Active state | State actually used by the current runtime generation |
| Integration policy | Consumer-owned intent to use an optional provider |
| Capability requirement | A typed fact that makes a provider necessary for one tenant feature, entity, or operation without making it necessary for the whole consumer module |
| Localized value | Exact-locale business copy stored in parallel owner rows |
| UI copy | Fluent label/help/error text; not a persisted setting value |
| Secret handle | Opaque reference; secret bytes never belong to settings JSON |

An Admin screen should show desired, effective, and active state separately whenever
they can differ. `saved = active` is not a safe default assumption.

## Current implementation inventory

Reviewed through `main@5c283707cef13da9a99c665e3cf1b3c2ebddba78`.
The [settings implementation plan](#settings-implementation-plan) records a later
review of the generic API, tenant administration, persistence and generation.
The static settings aggregate remains the applicable contract under the
[settings ADR](../../DECISIONS/2026-09-22-platform-module-settings-architecture.md).

| Surface | Current source/persistence | Current owner boundary | Status |
| --- | --- | --- | --- |
| Server deployment configuration | `apps/server/src/common/settings.rs`, YAML/environment, `ServerRuntimeContext` | Host composition | Live; typed in many areas, but not a tenant settings source |
| Generic tenant platform settings | `platform_settings(tenant_id, category, settings, schema_version)` and `apps/server::SettingsService` | Server-owned generic service | Resolved: atomic DB transaction and Events `publish_in_tx`; monotonic `schema_version` increment; GraphQL reads return `schemaVersion` and updates require `expectedSchemaVersion` (stale writes map to `CONFLICT`) |
| Cache configuration | Running `CacheService` and a tenant-scoped audit mirror in `platform_settings` | Cache validates the mirror and supplies the active projection | The single-category read fetches the mirror revision from the database. A write can record the credential-free deployment target. It cannot change the running backend. |
| Invitation availability | Deployment `rustok.features.invites_enabled` | Auth issuance, role choices and acceptance read the deployment value | The generic tenant `features` API projects the live value and rejects overrides. Historical tenant rows cannot change the value served by the API. Ledger reads and revocation remain available under their own authorization. |
| Event delivery / Iggy | Dedicated settings services and tables | Dedicated platform control-plane services | Live owner-specific direction; activation can require restart |
| Search settings | `rustok-search::SearchSettingsService` and `search_settings` | Search owner | Live owner-specific reference direction |
| Static/native module settings | `[settings]` in `rustok-module.toml`; value in `tenant_modules.settings` | Host resolves the schema, [`rustok-settings`](../../crates/libs/rustok-settings/docs/README.md) validates and normalizes, and Modules owns persistence | Partially live |
| Static lifecycle concurrency | `module_static_tenant_lifecycle` revision/claim plus owner receipts | `rustok-modules` | Live for toggle/settings/recovery serialization |
| Static localized setting values | `module_static_localized_settings`, source-locale and change tables | `rustok-modules`, exposed to Translation by a neutral provider | Infrastructure live; no production module manifest currently opts in |
| Dynamic artifact settings | settings instance, stable data owner, admitted schema digest, recovery/purge contracts | `rustok-modules` artifact control plane | Stronger owner model; production recovery/fence evidence remains incomplete |
| SEO settings | Manifest schema plus typed `SeoModuleSettings` runtime normalization | SEO semantics, read through `SharedStaticModuleSettingsReader`; native defaults save through the host-composed static lifecycle writer | Settings and lifecycle share revision/claim checks; disabled settings edits do not enable the module |
| Forum engagement selection | `forum.use_reactions` in `tenant_modules.settings` | Forum semantics | Runtime consumer is live through the canonical tenant-module runtime API; Reactions availability remains a separate effective-capability decision |
| Blog manifest settings | `use_reactions` and `comments_mode` in `tenant_modules.settings` | Blog owns reaction/comment-surface intent; `rustok-modules` owns static lifecycle/persistence | Live runtime consumers; intent never implies provider availability |
| Blog reaction selection | `use_reactions` plus Blog reaction-subject provider | Blog owns subject/presentation intent; Reactions owns state | Runtime intent gate is live; provider/effective availability remains separate from stored intent |
| Blog comment selection | `comments_mode = disabled \| read_only \| open`, read through `SharedStaticModuleSettingsReader`; optional `CommentsThreadPort` | Blog owns public-surface intent; Comments owns comment state | Live: disabled hides the public surface, read-only serves approved comments but denies creates, and open enables normal public reads/writes |
| Email transport configuration | Deployment YAML/environment and `ServerRuntimeContext` | Host composition; Email owns transport | Read-only non-secret active projection through generic `email` reads; tenant writes rejected. Historical rows are scrubbed by a platform-owned migration; execution and rotation remain operator obligations. Deployment edits require restart. |
| Nested manifest schema vocabulary | Owner validator supports `properties`/`items`; canonical `rustok-module.toml` declarations | Host manifest adapter | Resolved: `deny_unknown_fields` on `ModuleSettingSpec`, strict `snake_case` guardrails, and canonical `properties` migration |
| Cross-module capability graph | `blog -> comments` lifecycle edge removed; `commerce -> fulfillment` remains tracked separately | Module composition | Blog comment access is optional at lifecycle/runtime composition; Blog consumes the neutral Comments/Profiles API contracts while hosts compose provider implementations |
| Digital/physical fulfillment requirement | Product publishes a typed requirement; Cart/Order snapshot it; Commerce skips shipping/Fulfillment for digital lines and limits Fulfillment to physical plans | Product owns product kind; Cart/Order own immutable line snapshots; Fulfillment owns shipping execution | Implemented through Product/Cart/Order typed snapshots and checkout plan validation; remaining work is owner-port parity outside the typed checkout path |
| Blog dependency declarations | Root `modules.toml` and package/runtime metadata agree on `content`, `taxonomy`, `events`, and `channel` | Composition manifest, package manifest, runtime metadata | Comments and Profiles are optional lifecycle capabilities; Blog links only `rustok-comments-ports` and `rustok-profiles-ports`, while implementation crates remain host/provider-owned |

### Current static settings data flow

| Phase | Current behavior | Consequence |
| --- | --- | --- |
| Schema discovery | Native settings writes and activation use the registered package embedded in the running module registry. Installer uses the same package parser for the selected distribution | An explicitly empty schema is valid evidence. Missing or invalid package evidence rejects a fresh change |
| First toggle | Server and CLI seed paths supply [compiled schemas](../../crates/modules/rustok-distribution/src/static_settings.rs) to the [installer writer](../../crates/utils/rustok-installer-persistence/src/seaorm_ports.rs) | A fresh enable requires schema evidence. An explicitly empty schema differs from missing evidence |
| Settings save | Ordinary and reviewed saves bind the admitted schema digest to the persisted document and the owner receipt. Modules retains the schema and compares an exact retry before current package or domain validation | An exact completed replay returns its stored settings and revision even after the registered schema changes |
| Disable | Only `enabled` changes; settings JSON remains | Configuration survives disable |
| Edit while disabled | Generic owner writer admits and validates dormant settings updates against active schema; preserves disabled state | Dormant settings can be repaired before re-enable without premature runtime activation |
| Re-enable | Server-composed enables and enable-direction compensation validate retained settings under the lifecycle claim before hooks and commit the active digest. A previously tracked document must be accepted unchanged | Settings that require normalization changes need an explicit edit before re-enable |
| Static rollout write | Modules pauses writes while the desired native distribution has yet to converge and checks the rollout revision inside the mutation transaction | Admitting writes during the pause still requires the exact N/N+1 schema intersection |
| Uninstall/purge | Tenant disable is not deletion; accepted release policy retains native/static data/settings | Safe retention, but operator state needs clearer presentation |

The exact operator read `tenantModuleSettings(moduleSlug: ...)` and the
host's native settings reader require `modules:manage`. They return the
settings document and lifecycle revision from one snapshot of the selected
tenant and module. A first read can return inherited state at revision
zero. The form submits the existing `updateModuleSettings` mutation with
the revision and one idempotency key.

## Settings ownership matrix

Use this table before adding a key or table.

| Question | If yes | If no |
| --- | --- | --- |
| Does it change process topology, bind address, or node credentials? | Deployment configuration owned by the host/deployer | Continue |
| Does it participate in a domain invariant or need relational queries? | Owner domain aggregate/table | Continue |
| Is it tenant intent for a static/dynamic module package? | Module settings owner path | Continue |
| Is it a user-only preference? | Profile/preference owner | Continue |
| Is it secret material? | Store bytes in secret provider and persist only a handle | Continue |
| Is it only field/help/option text? | Fluent UI bundle | Continue |
| Is it translatable business copy? | Explicit localized field registration and parallel exact-locale rows | Continue |
| Is it locale-dependent behavior rather than copy? | Typed locale-scoped overlay | Do not add an unowned generic key |

## Target source-of-truth model

The following sections describe the accepted [settings decision](../../DECISIONS/2026-09-22-platform-module-settings-architecture.md).
The [rollout plan](#settings-implementation-plan) identifies work that depends
on changing this boundary.

### Platform settings

`platform_settings` is not a semantic owner. Every surviving category must be moved
behind the component that consumes it:

| Current category | Target owner/action |
| --- | --- |
| `cache` | `rustok-cache` supplies the active projection and controls any audit mirror. Deployment selects the backend. |
| `email` | `rustok-email`; separate non-secret tenant policy from deployment/provider credentials |
| `i18n` | [Channel-owned language policy](../../DECISIONS/2027-01-01-channel-owned-language-policy.md); existing Tenant locale storage is a cutover gap, not a second authority |
| `oauth` | `rustok-auth` typed owner contract |
| `rate_limit` | Platform HTTP/runtime rate-limit owner with explicit live/restart semantics |
| `features` | Split by the owner of each feature; do not retain a global bag of booleans |
| `general` | Keep only keys with named consumers and a typed owner; delete decorative keys |

The table may remain only as an owner-neutral persistence adapter if every category is
registered by a real owner with typed schema, revision, runtime resolver, and migration.
The server GraphQL layer is an adapter, not the owner registry.

### Static/native module settings

The target aggregate uses the existing lifecycle owner and adds exact settings state:

| Fact | Authority |
| --- | --- |
| Module/package schema | Exact active package descriptor and canonical schema digest |
| Selected normalized value | Owner-controlled tenant settings record |
| Concurrency | `module_static_tenant_lifecycle.revision` and active claim |
| Idempotency | Shared owner-operation receipt |
| Enablement intent | Explicit tenant override/inherited policy in the modules owner |
| Effective availability | Modules policy decision, including dependencies/channel/maintenance |
| Localized values | Static localized settings owner rows keyed by stable field ID and exact locale |
| Runtime activation | Owner-declared activation mode and reconciliation status |

The persisted settings state is one of:

| State | Meaning | Can serve? |
| --- | --- | --- |
| `not_applicable` | Package has no settings schema | Yes, subject to module policy |
| `ready` | Full normalized document matches the stored active schema digest | Yes |
| `migration_required` | Retained value is not admitted by the active package schema | No |

Defaults are applied when a document is first materialized. Persisted settings are not
partial overrides over whatever defaults happen to ship later. A changed package
default therefore cannot silently change a configured tenant.

### Owner-specific domain settings

Use a domain table instead of module JSON when the setting:

- has child collections or ordering;
- needs tenant-composite foreign keys;
- participates in uniqueness or other database constraints;
- changes atomically with domain data;
- needs independent revisions or permissions;
- is queried on a hot path where JSON inspection would become the domain model.

Module settings may select a high-level policy, but they must not duplicate the
domain-owned configuration graph.

## Lifecycle state matrix

| Operation | Value retention | Validation | Runtime side effect | Destructive authority |
| --- | --- | --- | --- | --- |
| Save while enabled | Replace by revision CAS | Active schema and owner semantics | Per declared activation mode | None |
| Save while disabled | Replace dormant intent by revision CAS | Installed/admitted active schema | None until enable unless explicitly documented | None |
| Disable | Retain all settings/localizations | Current aggregate consistency | Stop serving/work through policy | None |
| Enable | Retain or atomically replace value | Active schema, dependency closure, required integrations, secrets, context | Hooks only after validation | None |
| Reset | Materialize current defaults through explicit command | Active schema | Per declared activation mode | Replaces selected setting values only |
| Package update | Retain exact value and digest | Real N/N+1 compatibility or maintenance migration | Guarded rollout/reconciliation | None |
| Rollback | Retain only if predecessor accepts it | Predecessor compatibility | Guarded recovery | None |
| Remove from build | Retain native/static owner data | N/A while code absent | No serving | None |
| Purge | Delete only exact authorized settings boundary | Recovery, holds, tombstone, owner continuity | No serving | Explicit privileged operation only |

### Required enable sequence

1. Load exact current lifecycle revision and tenant intent.
2. Resolve the active package and schema digest.
3. Normalize the retained or submitted value against that schema.
4. Resolve the minimal unconditional dependency closure.
5. Resolve tenant integration policies and contextual capability requirements without
   reading provider private tables.
6. Validate secret handles and other external prerequisites without exposing bytes.
7. Run the pre-enable hook with the validated normalized document.
8. Atomically commit value, schema digest, enablement, revision, receipt, policy
   transition, and outbox facts.
9. Run/reconcile post-enable effects under the lifecycle recovery contract.

If step 3 fails, store/report `migration_required` and keep the module non-serving.

## Package update compatibility

| Schema change | Automatic eligibility |
| --- | --- |
| Add optional key with deterministic default | Eligible if the materialized N document is accepted unchanged or through an explicitly compatible normalization |
| Widen numeric/string/array bound | Usually eligible when both schemas accept current/intermediate writes |
| Add enum option | Eligible for existing values; mixed writers still need the real intersection guard |
| Change default only | Does not mutate already materialized tenants automatically |
| Remove/rename key | Maintenance migration required |
| Change type/unit/meaning | Maintenance migration required |
| Narrow enum/range | Maintenance when any current value is outside N+1 |
| Add required key without admissible default | Maintenance migration required |
| Change localized/sensitive/secret classification | Maintenance and data-accounting review required |
| Disjoint schemas | Fenced maintenance transition and protected recovery point |

The compatibility guard must persist both schema digests and rollback identity. Passing
the same active schema twice is not compatibility evidence.

## Cross-module settings

### Dependency and capability classification

A static hard dependency is valid only when every valid deployment and every core
operating mode of the consumer requires the provider. A compile-time import, one UI
contribution, one optional feature, or one subset of domain data is not sufficient.

| Class | When it applies | Canonical representation |
| --- | --- | --- |
| Unconditional module dependency | Consumer cannot enable or serve any valid core contract without provider | Static module dependency graph; lifecycle enforces the complete closure |
| Tenant integration policy | Tenant chooses whether/how a feature uses a provider | Consumer-owned setting plus effective capability binding |
| Contextual domain requirement | Only a specific entity, line item, workflow, or command needs the provider | Typed domain fact/snapshot evaluated at that operation boundary |
| Optional presentation contribution | Provider adds UI but consumer behavior remains valid without it | Host capability/UI composition, not a lifecycle dependency |

The static graph is the smallest unconditional kernel. It must not become the union of
every provider that any feature or data subtype might use.

Every static edge needs an owner-reviewed proof, not just synchronized manifest text:

| Required proof | Evidence |
| --- | --- |
| No provider-free core mode exists | Consumer operating-mode matrix, including provider absent |
| The provider is needed for the whole module rather than one feature/data subtype | Entity/operation capability matrix |
| Disable semantics are safe | Required-binding, in-flight-operation, retained-data, and historical-read cases |
| All declarations express the same reviewed edge | `modules.toml`, package manifest, runtime metadata, server feature closure, and validator evidence |

This review classified `blog -> comments` and `commerce -> fulfillment` as
over-constrained. The Blog edge is removed; the Commerce edge remains open. This does
not silently certify every other current static edge as ideal; unreviewed edges remain
executable truth pending the same evidence.

### Tenant integrations and contextual capabilities

Use a consumer-owned integration policy when a tenant selects an optional provider
feature. Use a typed domain fact, not a generic setting, when the requirement varies by
entity or operation.

```text
consumer intent
    + consumer/provider module policy
    + provider registration/readiness
    + channel/locale/auth/maintenance context
    = effective integration decision
```

The stored policy or domain fact is intent only. The decision is a projection returned
through an owner port. Direct reads of another module's `tenant_modules` row are
forbidden.

Provider absence does not disable the consumer. Only the feature or operation that
requires the capability fails closed or follows its explicitly documented degraded
mode. Provider disable is rejected only while an active `required` binding, in-flight
operation, or retained owner invariant genuinely needs it; an enabled consumer module
alone is not evidence of such a requirement.

| Example | Correct ownership |
| --- | --- |
| Blog posts/categories without comments | Valid Blog core behavior; no Comments requirement |
| Blog comments visible/closed/hidden | Blog owns surface policy; Comments owns threads/comments/moderation; provider availability is resolved through the optional capability boundary |
| Blog reactions | Blog owns whether its post surface requests Reactions; Reactions owns catalogs/actor state/counts |
| Forum engagement provider | Forum owns the selection and transition/reconciliation; Reactions owns reaction state |
| Reactions enabled for unrelated consumers | Does not force Blog or Forum to use Reactions |
| Digital product/order line | Product/Order owns the non-shipping domain fact; no Fulfillment requirement |
| Physical product/order line | Product/Cart/Order carries a typed fulfillment requirement; checkout requires Fulfillment only for the affected delivery group |
| Mixed cart | Digital lines bypass delivery; physical lines form fulfillment groups without forcing a shipping identity onto digital lines |

Blog must remain enableable and able to serve publications when Comments is absent.
That dependency cutover is complete. Blog's locale-neutral `comments_mode` is
materialized in the static Blog settings document and resolved through the canonical
settings-reader port: `disabled` hides public comments without contacting Comments or
serving a snapshot, `read_only` serves approved comments when the provider is ready but
rejects public creates, and `open` enables normal public reads/writes. Existing normalized
documents that predate the optional field resolve to `open`, so an update or re-enable does
not silently close a working discussion. Commerce must support a digital-only flow without
Fulfillment; its current static edge remains executable truth to remove, not an example to
preserve.

As of 2026-09-25, the Commerce module graph no longer requires Fulfillment for startup:
the module manifest, root composition, and server feature no longer make it an
unconditional Commerce dependency, and the paid-order label listener is registered only
when the Fulfillment provider registry is composed. The typed per-line fulfillment
requirement and removal of synthetic digital shipping state remain the next Commerce
capability cutover.

#### Blog comment capability matrix

`comments_mode` is the canonical Blog setting key. Enum values are locale-neutral; the
storefront's disabled/read-only labels are module Fluent UI copy and do not alter the
stored policy.

| Blog comment policy | Comments capability required? | Blog publication serving | Comment behavior | Existing comment data |
| --- | --- | --- | --- | --- |
| Disabled/hidden | No | Available | No comment read/write surface | Retained by Comments; no implicit purge |
| Read-only/closed | Yes for reads | Available | Existing comments may be read; new writes rejected | Retained |
| Enabled/open | Yes | Available | Read/write/moderation through Comments owner ports | Retained |
| Required capability unavailable | Unresolved | Available | Comment surface fails closed with actionable state | Retained; stored Blog intent unchanged |

Turning a Blog feature off never deletes Comments-owned data or changes the Comments
module for other consumers. Re-enabling the feature re-runs capability and settings
compatibility checks before exposing the surface.

#### Blog reaction capability matrix

| Blog reaction policy | Reactions capability required? | Blog publication serving | Reaction behavior | Existing reaction data |
| --- | --- | --- | --- | --- |
| Disabled/hidden | No | Available | No reaction read/write surface | Retained by Reactions; no implicit purge |
| Enabled with hide-on-unavailable policy | Only while serving the feature | Available | Use Reactions while available; otherwise expose an explicit unavailable/hidden state, never a fabricated zero count | Retained; stored Blog intent unchanged |
| Enabled and required | Yes for reaction operations | Available | Read/write fails closed with actionable state when unavailable | Retained; stored Blog intent unchanged |
| Reactions enabled for another consumer | No | Available | Does not opt Blog into reactions | Unchanged |

Blog never enables or disables the Reactions module. It owns only its post-surface
policy; Reactions owns reaction kinds, actor state, counts, and retention.

#### Commerce fulfillment capability matrix

| Order/cart state | Fulfillment capability required? | Required behavior |
| --- | --- | --- |
| Digital-only | No | No shipping selection, delivery group, shipping charge, or fulfillment row |
| Physical-only | Yes at shipping/checkout/dispatch boundaries | Every physical line has exact typed delivery-group and fulfillment coverage |
| Mixed | Yes only for physical subset | Digital lines remain outside delivery groups and fulfillment items |
| Existing in-flight shipment | Yes until owner-safe terminal/reconciliation state | Provider disable is rejected or explicitly reconciled |
| Historical completed shipment | Not for new execution | Records remain readable/retained under Fulfillment ownership |

An enum is preferred over a boolean when `disabled`, `optional/degraded`, and
`required/fail-closed` have different behavior.

## Localization model

### 1. Settings editor UI copy

Presentation metadata uses stable message IDs for:

- field label;
- description/help;
- group/section title;
- option label;
- validation guidance;
- restart/reconciliation notices.

The host resolves the effective locale once. Module-owned Fluent bundles provide the
copy. Humanizing a JSON key and displaying an English manifest `description` are
fallback diagnostics during migration, not the target UI contract.

### 2. Localized setting values

Only explicitly registered string leaves may be localized. The static owner already
provides stable field IDs, sensitivity fences, exact-locale rows, source-locale
provenance, owner/target CAS, and Translation provider integration.

No current production `rustok-module.toml` declares `settings_localization`, so this
infrastructure is not evidence that a real module's setting values are localized.

### 3. Locale-scoped behavior

A value such as a locale-specific date format, domain routing policy, or per-locale
feature rule is configuration, not translated copy. Model it as a typed overlay with:

- explicit locale key;
- selected Channel language validation for channel-scoped behavior; canonical exact locale for independent translations;
- documented fallback;
- locale in cache/projection identity;
- owner revision and migration semantics.

Never localize schema keys, enum tokens, URLs, secret handles, or policy identifiers.

## Secrets

| Operation | Contract |
| --- | --- |
| Set | Write-only value enters secret provider; settings persist returned handle/revision |
| Read | Return `configured`, safe provider/reference metadata, and revision only |
| Rotate | New secret-provider revision plus owner receipt; dependent runtime reconciliation is explicit |
| Clear | Explicit command; empty string is not a magic preserve/delete instruction |
| Export/event/log | Never include bytes; redact sensitive identifiers where necessary |

The platform settings migration `m20261213_000900_scrub_legacy_email_settings`
clears obsolete email JSON without restoring secrets on rollback. Stop legacy
writers before applying it, rotate affected SMTP credentials, and protect
historical backups, replicas and WAL. Applying this migration does not rotate
credentials or physically erase retained copies.

## API and Admin contract

A settings read should expose typed facts rather than only a raw JSON string:

| Field | Purpose |
| --- | --- |
| owner/scope identity | Prevent ambiguous writes |
| desired document or typed fields | Operator intent |
| schema digest | Exact validator identity |
| revision | CAS precondition |
| validation state/diagnostics | `ready` versus `migration_required` |
| enabled/effective/active states | Separate lifecycle and runtime truth |
| activation mode | Immediate/reconciled/restart/next-enable semantics |
| integration decisions | Provider availability without exposing provider storage |
| localized coverage | Exact rows only; fallback shown separately |

Every mutation requires authenticated context, expected revision, and idempotency key.
Raw JSON may remain an expert/debug editor only when it uses the same owner mutation and
schema; it is never a bypass.

## Events, cache, workers, and observability

The owning transaction persists a content-free settings change fact when downstream
work is required. The fact includes safe owner/scope, schema digest, revision, and
stable field IDs, never raw values or secrets.

Owners must document:

- activation mode: `immediate`, `reconciled`, `restart_required`, `next_request`, or
  `next_enable`;
- cache key dimensions and invalidation generation;
- worker/schedule reconciliation and retry identity;
- fixed-cardinality success/failure/conflict/migration-required metrics;
- sanitized audit facts and correlation identifiers;
- how to rebuild or reconcile derived state.

## Known gaps and required cutover

| Priority | Gap | Required outcome |
| --- | --- | --- |
| P0 | Compatible writes during native rollout have no admitted schema intersection | Modules freezes writes under the shared rollout-state lock until the desired head is observed and converged. Allowing compatible writes during that window still requires exact admitted N/N+1 schemas and intersection validation |
| P0 | Historical generic email settings may hold secrets | Tenant writes and runtime divergence removed at source; scrub migration implemented, execution and credential rotation remain |
| P0 | Platform settings event is published after save on a best-effort path | Resolved: Owner transaction and Events `publish_in_tx` in `SettingsService::update` |
| P0 | Unknown manifest schema keywords are ignored; live SEO metadata uses unsupported nested-shape names | Resolved: `deny_unknown_fields` on `ModuleSettingSpec`, strict `snake_case` guardrails, SEO manifest migration, and negative tests |
| P1 | `platform_settings.schema_version` is decorative | Resolved: Monotonically increment `schema_version` on every platform settings update in `SettingsService::update` |
| P1 | Static settings still lack complete owner-port/effective-integration coverage | Resolved for SEO: direct SQL on `tenant_modules` replaced by `SharedStaticModuleSettingsReader`; dormant edits supported |
| P1 | Disabled module settings cannot be repaired in Admin | Resolved: Dormant edit enabled via `update_static_normalized_settings` and `persist_settings` under active-schema validation and revision CAS |
| P1 | Static settings lack a complete readiness projection | Validated saves and enables persist the exact archived schema digest. The owner must still expose `not_applicable`, `ready`, and `migration_required` for the active release and reconcile rows whose digest is absent |
| P1 | Module keys include camelCase internal names | Resolved: Strict `snake_case` enforcement in `is_valid_setting_key` and manifests audited |
| P1 | Blog has no tenant comment-surface policy after removing the Comments edge | Resolved: Blog owns `comments_mode = disabled/read_only/open` parsed through `SharedStaticModuleSettingsReader` while Comments owns comment data |
| P1 | Blog's reduced-build API/port boundary still lacks maintainer execution evidence | Run the reduced Blog build and static FBA chain without linking provider implementation crates; retain execution evidence |
| P1 | Commerce/Fulfillment owner-port parity is incomplete outside the typed checkout path | Finish remaining mounted REST/GraphQL/admin owner-port cutover and retain reduced-topology execution evidence |
| P2 | Settings UI labels/options are derived from keys/raw English descriptions | Fluent presentation metadata and bundle verification |
| P2 | No real module opts into localized settings values | Select a justified pilot; prove exact locale, sensitivity, CAS, and Translation flow |
| P2 | Activation/restart state is inconsistent across settings surfaces | Standard desired/effective/active projection and activation modes |

## Implementation sequence

The [known gaps](#known-gaps-and-required-cutover) remain the baseline for
the accepted architecture. Carry these requirements through the migration.

1. Resolve exact release schemas, digest and presentation metadata. Backfill
   schema identity and readiness for existing values under the applicable owner.
2. Verify dormant repair, atomic enable-with-settings, rollback and the N/N+1
   write fence. Require maintenance migration for incompatible releases.
3. Keep the reduced Blog build and digital-only Commerce/Fulfillment checks
   in the dependency work. Verify a real localized field before declaring
   Translation support. Require Fluent coverage for labels and errors.
4. Move secrets to handles, verify scrubbing and rotate affected credentials.
   Remove direct reads and obsolete fallbacks when the replacement goes live.

## Settings implementation plan

**Planning baseline** · 2026-12-25 · `main@45f14bc330165ab1a04c912fc679245657a30c77`.
This is the coordination plan for settings, tenant assignment and adoption
by existing owners. The source review
covers the checkout, including pending Tenant and Cache work. It establishes
neither installed data contents nor runtime measurements.

**Goal.** Standardize the code for settings in the
[`rustok-settings` library](../../crates/libs/rustok-settings/docs/implementation-plan.md).
Keep native settings and lifecycle atomic in Modules. Compose General Settings
from authorized Admin pages. Keep the existing module registry, Core membership
and SuperAdmin role. The library has no runtime module identity, separate
service or database.

**Decision boundary.** The [Root Tenant ADR](../../DECISIONS/2026-12-25-root-tenant-module-grants.md)
governs tenant administration and optional module grants. The
[settings](../../DECISIONS/2026-09-22-platform-module-settings-architecture.md)
and [lifecycle](../../DECISIONS/2026-08-20-static-module-lifecycle-revision.md)
ADRs keep durable native settings, lifecycle revisions, receipts and outbox
facts in a single Modules transaction. The
[proposal for a platform-wide storage split](../../DECISIONS/2026-12-25-tenant-module-settings.md)
was rejected.

### Ownership and execution scope

| Responsibility | Owner and boundary |
| --- | --- |
| Server configuration | Server owns process inputs, routing and startup validation. Keep credentials in the secret boundary. |
| Tenant settings | Tenant owns project identity and tenancy lifecycle. Channel owns language selection under the [language policy](../../DECISIONS/2027-01-01-channel-owned-language-policy.md); existing Tenant language UI is pending removal. |
| Registration and assignment | Tenant uses the current Auth and RBAC context for Root management and calls Modules for assignments. Modules owns composition, grants, enablement, lifecycle claims and effective policy. |
| Native values | The declaring module owns the schema, business validation and runtime meaning. Modules owns normalized values, schema identity, localized values, revisions, receipts and the lifecycle transaction. |
| Dynamic extensions | Preserve the existing scoped installation, stable data owner, settings instance and sandbox rules. A package name never identifies an installation. |
| Shared mechanisms | The library supplies reusable code. Cache supplies storage for derived reads. Owners choose freshness and invalidate changed values. |
| Admin | Both hosts compose navigation. Pages submit to the owning operation. Personal preferences stay with the user or client. |

[Tenant stays in core](../../DECISIONS/2026-12-26-core-tenant-isolation.md) in both
deployment modes. The host selects the project, checks availability through
Modules and binds storage. A module reads its own settings through the same
operation in either mode. Enabling multi-tenancy preserves the original
project identity, settings, revisions and command receipts.

Marketplace extensions follow the same separation of responsibilities through
their own installation contract. The platform admits a release, binds its
installation and grants scoped capabilities. A remote extension that owns
shared storage can partition it by the verified installation scope. For
comparison, [Atlassian Forge storage](https://developer.atlassian.com/platform/forge/storage-reference/)
scopes platform-hosted data per installation, and
[HubSpot OAuth](https://developers.hubspot.com/docs/apps/developer-platform/build-apps/authentication/overview)
binds an app's access to the installing account.

### Delivery order and acceptance gates

1. [ ] **Inventory and decide.** Reconcile the [source and fixture baseline](#inventory-and-baseline-evidence)
   and [server categories](#current-paths-and-first-consumers) into the
   [per-setting checklist](#definition-of-done-for-one-setting)
   against an installed database and the exact release it serves. Record active
   schema evidence, secret handling, unknown rows and the final migration or
   removal decision for each field. Measure both Admin transports and the
   tenant profiles before cutover. Change an ownership boundary only under an
   accepted decision for the affected operation.
2. [x] **Extract shared code.** Follow the [library plan](../../crates/libs/rustok-settings/docs/implementation-plan.md#extraction-verification).
   Exercise the existing Modules path and manifest adapter with the same fixtures.
   Keep database ownership unchanged in this step. Require equal normalization,
   stable schema evidence, error semantics and replay behavior.
3. [ ] **Establish tenant scope.** Follow the [Tenant plan](../../crates/modules/rustok-tenant/docs/implementation-plan.md#root-tenant-administration)
   and [Modules plan](../../crates/modules/rustok-modules/docs/implementation-plan.md#tenant-assignment-and-native-settings).
   Verify a fixed Root installation, controlled transition to multiple tenants,
   current SuperAdmin authority and separate module grants. Revoke a grant
   while a second tenant continues to use the same module.
   The [accepted Root and native grant decision](../../DECISIONS/2026-12-25-root-tenant-module-grants.md)
   governs the embedded server API, persistence, and current policy. Follow the
   [runtime profile instructions](../operations/tenant-runtime-profiles.md#root-tenant-administration)
   to apply the profile across the deployment. The Admin workspace and
   profile rollout evidence remain in the Tenant owner plan. Both Admin
   workspaces now use the same Root API for tenant lifecycle and optional
   native assignments. In single-tenant mode they show the active deployment
   constraint until the profile is reapplied through deployment.
4. [ ] **Verify tenant isolation through host composition.** The host
   integration scenario exercises Tenant and Modules through their published
   operations and observes the result through Blog. Use the same build and
   manifest in single-tenant and multi-tenant deployments. Save different
   `comments_mode` and `use_reactions` values through Modules in both Admin
   clients and observe Blog's existing behavior. Revoke one tenant's grant
   and verify that the other tenant keeps serving with its own settings.
   Restore the grant and verify that the retained intent and settings take
   effect only after the usual readiness and policy checks. Cover stale saves,
   exact replay, unavailable providers and existing homepage references.
5. [ ] **Generate the proven pattern.** Extend the [existing scaffold](../../xtask/docs/implementation-plan.md#module-settings)
   against the composition and Modules contracts. Generate one configured
   module and one without settings in disposable checkouts. Check both aliases,
   both Admin clients and the selected FBA profiles. Require a working consumer
   without manual wiring.
6. [ ] **Reconcile platform categories and historical settings.** Start with
   the Cache and Email screens below. Verify stored values, consumers and
   compatibility for each remaining category and native manifest. Preserve
   transactional policy reads such as Forum's. Track changes and evidence in
   each owner's plan. Retire unused generic operations only after verifying
   that their supported callers and retained data have been accounted for.
7. [ ] **Verify release readiness.** Run the [verification matrix](#verification-matrix)
   for each claimed profile. Record the build, tenant setup, commands,
   measured results and outstanding deployment checks. Update ADR links,
   architecture, owner docs and the plans registry at the relevant cutover.

### Inventory and baseline evidence

The first pass covers the checkout at `9013e24b32`. Run
[`inventory-settings.py`](../../scripts/evidence/inventory-settings.py) with
Python 3.11 or newer. The default command reads package declarations only.
Use `--sqlite /path/to/snapshot.sqlite` for an existing SQLite database or
`--postgres` with a read-only libpq profile and `psql` for PostgreSQL. Use
the checkout corresponding to the installed release. Both database modes
read `tenant_modules` and `platform_settings` in one statement. They report
aggregate counts without tenant IDs, stored values or unknown key names.
An absent identity in the report means no matching rows. An empty document,
a non-object, unreadable JSON and an undeclared key have separate counters.
For typed array items the report aggregates declared paths such as
`rules[].limit` across elements. Open objects contribute their declared
field count without exposing their contents.
The platform field list is a review aid. A secret candidate includes a
non-empty Redis URL and needs secure inspection before deciding on rotation.
The `review_fields` counts cover named runtime fields absent from the package
schema. Blog still reads `comments_port_timeout_ms`. Reconcile that count
before the Blog cutover so an existing timeout override has an explicit
retention or removal decision. The report omits the stored timeout value.

Use a disposable installation as the reference baseline. A deliberately
malformed SQLite fixture covered absent, empty, malformed, unknown and nested
keys, a foreign package and OAuth and Redis candidates. The file stayed
byte-identical and the output contained no fixture secrets.

On SQLite and PostgreSQL 16.16 and 18.7, the migrated reference databases used
the existing platform Settings service and Modules lifecycle writer to save
independent General and Channel values for two tenants. The compiled Channel
schema admitted the document. Replaying each native write returned revision
one, and both readers retained the original tenant scope. The three redacted
reports matched byte for byte, with two native Channel rows and two platform
General rows. This evidence covers the reduced registry, the owner writers,
replay and tenant-local reads. Historical installations need a separate
inventory against their exact release before migration. Quarantine unmatched
rows for owner review before backfill.

At checkout `a1bb74a9f5`, the inventory found 70 package declarations, nine
with settings. In a disposable PostgreSQL 18.7 database, an isolated
read-only role reported one Channel row and one General row after saves
through the module and platform GraphQL operations. The installed-release
inventory still requires access to a deployment snapshot or read-only profile.

The SQLite measurement calls the owner runtime reader and the server
Settings service directly. The runtime reader used one statement per exact
lookup. At the platform service boundary on SQLite and PostgreSQL 16,
Email used zero queries, Cache and General used one each, and the category
list used one for all categories. The first General save and a
revision-checked update each used six prepared statements on SQLite and
eight on PostgreSQL 16, including Outbox admission and persistence. The
metric counts prepared statements and excludes transaction control and
unprepared writer reservations.
Permissions, composition loading, network calls and the [deployment
performance measurements](#performance-acceptance) are tracked separately.

#### Native fields and decisions

Each key below inherits the [static lifecycle](#current-static-settings-data-flow)
and [package declaration](#native-manifest-inventory) for its row. The
manifest supplies type, bounds, options and defaults. The host normalizes
the whole document on save. A missing optional field without a default stays
absent. The current owner stores tenant intent with lifecycle revision and
actor-bound receipts. The exact reader and generic Admin writes require
`modules:manage`. Both clients consume marketplace field metadata and the
same tenant snapshot. UI labels and localized business values have separate
contracts. No manifest here opts into the localized value registry.

| Fields | Consumer and migration decision |
| --- | --- |
| Blog, Forum, Pages, Commerce · `storefront_home_page_id` | Preserve references. Check the [Pages resolver](../../crates/modules/rustok-pages/src/services/page/storefront_home.rs) against current publication, tenant and selected module. Blog and Forum require Pages and their own module. Commerce requires Pages, Commerce and Product. |
| Forum and Pages · `storefront_category_layout_page_id`, Forum · `storefront_topic_layout_page_id` | Keep category and topic selections independent. Verify missing layout fallback and reactivation. The Pages category selector also requires Commerce and Product. |
| Blog · `comments_mode`, `use_reactions` | Keep the existing manifest and Modules lifecycle path. Verify [comment policy](../../crates/modules/rustok-blog/src/domain/comment_policy.rs), [reaction admission](../../crates/modules/rustok-blog/src/integrations/reaction_subject.rs), provider withdrawal and Search visibility. |
| Forum · `min_topic_title_length`, `max_topic_title_length`, `min_post_body_length`, `max_post_body_length` | Retain the paired bounds. Apply [Forum validation](../../crates/modules/rustok-forum/src/dto/settings.rs) and check writes against the current policy. |
| Forum · `rate_limit_new_topic_seconds`, `rate_limit_new_reply_seconds`, `posting_policy_topic_create_limit`, `posting_policy_reply_create_limit` | Preserve zero cooldown and absent window semantics. Both windows require `maximum_count` and `window_seconds`. Test concurrent admission in the posting transaction. |
| Forum · `allow_user_content_deletion`, `pre_moderation_enabled`, `allow_anonymous_reading`, `max_edit_window_minutes`, `use_reactions`, `allow_downvotes`, `allow_self_voting` | Keep the [transactional policy boundary](../../DECISIONS/2026-11-26-forum-transactional-settings-capability.md). Check author, moderator and public access separately. Reactions require effective provider admission. |
| Forum · `topics_per_page`, `replies_per_page`, `default_topic_sort`, `show_locked_topics_in_lists` | Preserve explicit request precedence, ordering and visibility in both storefronts. |
| Pages · `builder.enabled`, `builder.preview.enabled`, `builder.properties.enabled`, `builder.publish.enabled`, `builder.inline_edit.enabled` | Preserve the sparse object and [feature gates](../../crates/modules/rustok-pages/src/services/page/helpers.rs). Verify [inline editing](../../crates/modules/rustok-pages/src/services/page/inline_edit_feature.rs) separately from host credentials. |
| Commerce · `storefront_shop_urls` | Preserve locale keys through [shop route validation](../../crates/modules/rustok-commerce/src/storefront_shop_routes.rs). Check route collisions, redirects and Commerce/Product availability. |
| Channel · `hide_storefront_locale_prefix` | Retain the tenant intent. Resolve the language policy against the selected channel before building links and redirects. |
| AI · `order_status`, `blog_drafts`, `product_catalog`, `media_images` | Preserve each three-state choice. Resolve [integration intent](../../crates/modules/rustok-ai/src/ports/integration.rs) against the deployment profile and current provider authority. |
| Digital Key · `auto_post_stock` | Preserve the [posting queue](../../crates/modules/rustok-digital-key/src/services/posting_queue.rs) gate. Recheck before executing pending jobs. |
| Cache · `mode`, `redis_host`, `redis_port`, `redis_db`, `redis_password`, `redis_url` | Retire tenant overrides after reconciling the deployment projection. Treat passwords and URLs as sensitive. The generic static schema accepts strings and the snapshot carries raw JSON. Inspect historical documents and receipts before scrubbing and rotating. |
| SEO · `submodule_redirects_enabled`, `submodule_sitemaps_enabled`, `submodule_canonical_enabled`, `submodule_hreflang_enabled`, `submodule_rich_snippets_enabled`, `submodule_bulk_editor_enabled` | Keep distinct gates. Verify the [typed SEO settings](../../crates/modules/rustok-seo/src/services/applications.rs) and disabled paths, including background work. |
| SEO · `default_robots`, `robots_txt_custom_content`, `crawl_delay`, `disallow_paths`, `sitemap_enabled`, `sitemap_include_images`, `sitemap_changefreq`, `sitemap_priority`, `sitemap_max_entries_per_file`, `sitemap_submission_endpoints`, `sitemap_exclude_patterns` | Preserve the optional delay and string priority. Compare [robots and sitemap output](../../crates/modules/rustok-seo/src/services/sitemaps.rs) and submission behavior. Review endpoint URLs for credentials. |
| SEO · `canonical_force_https`, `canonical_trailing_slash_mode`, `allowed_canonical_hosts`, `allowed_redirect_hosts`, `auto_redirect_on_slug_change`, `redirect_cache_ttl_seconds`, `hreflang_enabled`, `hreflang_in_sitemap`, `x_default_locale` | Preserve routing and language policy. Verify cached redirect invalidation and canonical URLs in both storefronts. |
| SEO · `rich_snippets_enabled`, `organization_name`, `organization_logo_url`, `breadcrumbs_enabled`, `searchbox_enabled`, `og_site_name`, `default_og_image_url`, `twitter_card_type`, `twitter_site_handle` | Keep metadata scoped to SEO. Compare rendered output under each applicable gate. |
| SEO · `title_separator`, `title_suffix`, `meta_title_max_length`, `meta_description_max_length`, `template_defaults`, `template_overrides` | Preserve all nine declared template properties and the open per-target map. Check owner decoding, precedence and rendered metadata against stored values. |

#### Platform field decisions

These are tenant category documents with `schema_version` CAS and a
transactional change event. Deployment projections and policy checks are
listed in [current paths](#current-paths-and-first-consumers). Camel-case
aliases require reconciliation before removing any spelling.

| Fields | Decision |
| --- | --- |
| `general` · `site_name`, `site_description`, `site_url`, `maintenance_mode` | Preserve pending evidence of a live consumer. Verify URL restrictions and maintenance enforcement independently. |
| `i18n` · `default_locale`, `fallback_locale`, `locales` | Materialize the verified effective policy for each Channel; do not retain a Tenant language authority. |
| `features` · `registration_enabled`, `email_verification`, `search_indexing`, `oauth_enabled`, `invites_enabled`, `invite_only_registration` | Compare with deployment flags. Invitations are deployment-owned and stripped from writes. Remove historical `multi_tenant` and `multiTenant` after inventory. |
| `rate_limit` · `requests_per_second`, `burst_size` | The generic validator checks these historical names. The [runtime configuration](../../apps/server/src/common/settings.rs) uses `enabled`, `backend`, `redis_key_prefix`, `requests_per_minute`, `burst`, `auth_requests_per_minute`, `auth_burst`, `oauth_requests_per_minute`, `oauth_burst` and `trusted_auth_dimensions`. Keep deployment authority. Require an explicit unit conversion decision before importing any legacy values. |
| `oauth` · `enabled`, `allow_registration`, `providers` | Reconcile with Auth. Check object and array provider forms, identifiers, client IDs and all secret aliases. Scrub and rotate before enabling new edits. |
| `email` · `enabled`, `provider`, `from`, `reset_base_url`, `smtp.host`, `smtp.port`, `smtp.username` | Keep deployment projection at revision zero. Review historical rows for credential removal. |
| `cache` · `mode`, `redis_host`, `redis_port`, `redis_db`, `redis_password`, `redis_url` | Keep only the sanitized deployment target if the revisioned audit mirror has a consumer. Review legacy credentials independently of native Cache rows. |

### Native manifest inventory

At the planning baseline, 9 of the 70 tracked `crates/modules/*/rustok-module.toml`
files declare 83 top-level keys under `[settings]`. The count treats each
nested object as one key. Recompute it from parsed TOML before migration.
The inventory covers package declarations only. Check nested fields, stored
rows, deployment configuration and settings outside manifests separately.

| Package | Keys | Behavior to verify during rollout |
| --- | ---: | --- |
| [Blog](../../crates/modules/rustok-blog/rustok-module.toml) | 3 | Homepage selection, comments mode and reaction intent with providers present and absent |
| [Cache](../../crates/modules/rustok-cache/rustok-module.toml) | 6 | Deployment-owned backend, sanitized status and retirement of ineffective tenant overrides |
| [Channel](../../crates/modules/rustok-channel/rustok-module.toml) | 1 | Locale prefixes, storefront links and redirects with and without a selected channel |
| [Commerce](../../crates/modules/rustok-commerce/rustok-module.toml) | 2 | Localized shop URLs, homepage selection and route conflicts |
| [Pages](../../crates/modules/rustok-pages/rustok-module.toml) | 3 | Home and category layouts, nested builder settings and retained references |
| [SEO](../../crates/modules/rustok-seo/rustok-module.toml) | 41 | Nested schemas, defaults, disabled submodules and metadata rendered by both storefronts |
| [AI](../../crates/modules/rustok-ai/rustok-module.toml) | 4 | Inherited integration choices, explicit overrides and unavailable providers |
| [Digital Key](../../crates/modules/rustok-digital-key/rustok-module.toml) | 1 | Stock posting jobs under the [Digital Case composition](../../modules.digital-case.toml), including withdrawal while queued |
| [Forum](../../crates/modules/rustok-forum/rustok-module.toml) | 22 | Posting, editing, voting and moderation under concurrent policy changes, including cross-owner reads |

### Tenant and Admin behavior

**Root Tenant** is the original project bound by Installer in both modes.
Only its currently authorized SuperAdmin can manage other tenants. Single-tenant
administration shows one multi-tenancy control in that section. After verified
activation the same project and identity remain available. Customer SuperAdmins
manage only their own projects. Move publication language settings to Channel administration under its owner permissions; admin UI preferences remain separate.

Use one placement per settings page. The proposed placement names below
require manifest and client contract review before they become config keys.

| Placement | Behavior in Leptos and Next.js |
| --- | --- |
| `general` | Group authorized infrastructure pages under General Settings, for example Server, Tenant or Email. A page calls its owner directly. |
| `module` | Put Settings last in a workspace that already owns a settings page. The workspace can group fields in tabs with local search. |
| `none` | Omit the page and navigation entry. An owner without settings generates no settings schema, storage or requests. |

Use [manifest child pages](../modules/manifest.md) and existing host registries
where an owner has a settings page. For the Blog rollout, use the existing
Modules editor in both Admin hosts, including the authorized flow for
repairing settings on a disabled module. Index localized labels and links for
global search without fetching values or exposing unauthorized destinations.
Verify route, direct URL, transport, permission, conflict, pending save and
scope-change behavior in both clients.

### Embedded and independent execution

Use the same settings schema and domain operations in both profiles. Reuse
the bound local reader on the embedded path. Bind genuinely external
operations over an authenticated transport under the
[FBA contract](../../DECISIONS/2026-11-11-canonical-fba-owner-ports.md).
Carry verified scope, actor, target, deadline and trace where required by the
operation. Refuse unauthorized, stale or missing bindings. Switching tenant
profiles requires no additional settings call on the Blog request path.

The existing [runtime reader](../../crates/libs/rustok-api/src/module_lifecycle.rs)
carries intent and a document. An operator snapshot also includes a revision
and requires `modules:manage`. The host [binds ordinary and transactional readers](../../apps/server/src/services/module_event_dispatcher.rs)
separately. Keep
[Forum policy writes](../../DECISIONS/2026-11-26-forum-transactional-settings-capability.md)
co-located with the required transaction participant. Consider a separate ADR
for a specific operation only if a supported independent deployment or domain
invariant cannot use the existing scoped contract. Prove equivalent
authorization, atomicity, replay and recovery before changing placement.

### Data migration and lifecycle

- When a specific setting needs a migration, map each source row to its exact
  owner, tenant, schema, locale, revision and retry evidence. Rehearse a clean
  install and upgrade with two tenants. Fence old writers, capture a
  recoverable checkpoint and compare counts and effective values. Quarantine
  ambiguous data. Switch the affected readers, writers, jobs, events and
  clients together. Remove displaced paths in the same slice.
- Test interruption before and after commit. Reconcile the original command
  and any later writes before recovery. Never run two authoritative writers,
  mask failures with defaults or silently discard stored values.
- Materialize defaults on first use under the agreed lifecycle. Preserve settings
  on disable, edit dormant values without reactivation, validate before re-enable
  and block incompatible upgrades. Reset explicitly against the current revision.
- Retain values on removal. Only expose permanent deletion with a supported
  owner-specific preview, verified recovery point, closed holds and fresh
  authorization for the exact scope and revision. Keep audit evidence. Verify
  retry, restore and isolation under the [release contract](../modules/module-release-rollback-plan.md#disable-remove-reinstall-finalize-purge-and-collect).

### Current paths and first consumers

The [GraphQL queries](../../apps/server/src/graphql/settings/query.rs) and
[mutation](../../apps/server/src/graphql/settings/mutation.rs) call
[`SettingsService`](../../apps/server/src/services/settings_service.rs).
The Cache Admin clients read
[`cacheDeploymentStatus`](../../apps/server/src/graphql/system.rs) or the
[native Cache status adapter](../../crates/modules/rustok-cache/admin/src/transport.rs).
Both observe the serving Cache service without reading the historical audit
mirror. The Email Admin clients read
[`emailAdminSettings`](../../apps/server/src/graphql/settings/query.rs) or
the [deployment snapshot](../../apps/server/src/services/email_admin_settings.rs)
published by the host for native reads. Both transports check the actor,
resolved scope and read permission before returning the same projection.
The snapshot belongs to the running deployment and takes no tenant selector. The historical
Email category remains readable through that same projection. No shipped UI
caller of `allPlatformSettings` was found. Installed data and external clients
still need verification.
The aggregate loads all rows for the selected tenant in one query. A single
read of a stored category looks up one tenant and category, with the Email
exception below.

| Category | First decision and observable result |
| --- | --- |
| `cache` | Both Cache screens show the selected backend, deployment source and restart requirement. Reconcile the [manifest fields](../../crates/modules/rustok-cache/rustok-module.toml) and audit mirror against installed versions. Check historical values for scrubbing and rotation before removing write paths or retained data. |
| `email` | Verify the Email owner projection through both existing screens. Project only allowed deployment fields at revision zero, with no tenant row lookup or write. |
| `i18n` | Move edits to Channel administration with exact Channel scope, revision/CAS and owner permission. Remove the old Tenant language command only at verified cutover. Verify effective language in both storefronts. |
| `features` | Trace each flag to its enforcing owner. Registration and invitations use deployment policy. Exclude the retired tenancy switch. |
| `rate_limit` | The [HTTP runtime](../../apps/server/src/services/app_runtime.rs) constructs limiters from deployment settings. Require an activation path and an enforcement test before offering edits. |
| `oauth` | Auth owns policy. [Route selection](../../apps/server/src/routes.rs) uses deployment configuration. Inventory stored credentials securely and verify secret migration, rotation and scrubbing before exposing any editor. |
| `general` | Require a named consumer and a behavior test per field. The [SEO renderer](../../crates/modules/rustok-seo/src/services/routing.rs) uses `og_site_name`. This does not establish a consumer for `general.site_name`. |

### Transport checks for each slice

- Exercise `platformSettings`, `allPlatformSettings` and `updatePlatformSettings`
  through one binding per surviving operation. Verify consistent single and
  aggregate results, bounded query counts, redaction and owner unavailability.
- Preserve revision conflicts, atomic events and client retry behavior during
  cutover. Update the [tenant scope](../../scripts/verify/verify-server-platform-settings-tenant-scope.mjs),
  [host authority](../../scripts/verify/verify-host-global-authority-boundary.mjs)
  and [Search](../../scripts/verify/verify-search-fba.mjs) guards with moved
  paths. Keep JWT, Iggy and event delivery commands under host authority.
- The [Cache native path](../../crates/modules/rustok-cache/admin/src/transport.rs)
  and GraphQL deployment status require a matching tenant and `SETTINGS_READ`.
  Test a host-only grant, a tenant-only grant, a mismatch and a revoked grant
  on both paths. Verify `cacheHealth` and its separate authority independently.
- The [Leptos](../../crates/modules/rustok-cache/admin/src/ui/leptos.rs) and
  [Next.js](../../apps/next-admin/packages/cache/src/api/cache.ts) Cache clients
  consume the typed read-only deployment status. Verify that both display
  errors for unavailable or invalid observations and offer the same actions.

### Performance acceptance

Measure idle, unrelated request, read and write behavior before and after
each slice in both tenant profiles using the
[Cache adoption checks](../../crates/modules/rustok-cache/docs/implementation-plan.md#settings-read-performance).
Start with memory only. Repeat with a configured shared backend separately.
Require zero additional settings polling or reads on unrelated traffic and
zero sidebar settings queries as the module count grows. Load only the
selected editor's snapshot, without per-field SQL. A deployment projection
and an eligible warm local hit should need zero settings SQL and zero remote
settings calls. Count audit revision reads and current permission checks
separately. Report p50, p95 and invalidation delay with the test conditions.

## Verification matrix

| Boundary | Minimum evidence |
| --- | --- |
| Schema | Canonical digest determinism, unknown schema-keyword and value-key rejection, limits, `snake_case`, sensitive/localized classification |
| Persistence | Tenant uniqueness/FKs, value+digest+revision+receipt+outbox rollback atomicity |
| Lifecycle | disable retains; dormant edit; invalid re-enable denied before hook; enable-with-settings replay/CAS |
| Update | N/N+1 intersection, concurrent writes, one-sided maintenance, rollback, process loss |
| Dependencies | minimal unconditional graph; Blog with/without Comments; optional Reactions; digital-only, physical-only, and mixed Commerce/Fulfillment flows |
| Localization | Fluent coverage, exact-locale CAS, source provenance, fallback-not-coverage, sensitive-path denial |
| Secrets | no bytes in DB JSON, response, event, log, receipt, translation row, or export |
| Runtime | saved versus active/restart/reconciliation status and cache/worker convergence |
| Transports | GraphQL/native parity, typed errors, auth/tenant/permission context |
| Cleanup | Removed keys/readers/fallbacks absent repository-wide |

## Definition of done for one setting

A setting is complete only when all applicable cells are answered:

| Area | Required answer |
| --- | --- |
| Owner | Which component owns meaning, validation, persistence, and runtime use? |
| Scope | Global, tenant, channel, locale, user, installation, or another typed identity? |
| Schema | What exact digest/version admits the value and what are its limits? |
| Default | When is it materialized and can it change existing behavior? |
| Lifecycle | What happens on disable, enable, update, rollback, reset, remove, and purge? |
| Concurrency | What revision and idempotency identity protect writes/retries? |
| Dependencies | Is this unconditional dependency, tenant integration intent, contextual capability requirement, or effective decision? |
| Localization | UI copy, localized value, locale overlay, or not localized? |
| Secrets | Does any value require a handle and sensitivity fence? |
| Activation | When does saved state become active and how is failure reconciled? |
| Derived state | Which caches, indexes, workers, schedules, or projections change? |
| Security | Which permission and tenant/context checks fail closed? |
| Verification | Which database, owner, transport, runtime, and UI evidence proves it? |

## Related documents

- [Platform and module settings ADR](../../DECISIONS/2026-09-22-platform-module-settings-architecture.md)
- [Module architecture](./modules.md)
- [Database architecture](./database.md)
- [i18n architecture](./i18n.md)
- [`rustok-module.toml` contract](../modules/manifest.md)
- [`rustok-modules` owner documentation](../../crates/modules/rustok-modules/docs/README.md)
- [Module release and rollback plan](../modules/module-release-rollback-plan.md)

### Auth recovery email deployment cutover

`rustok.email.durable_auth_recovery_enabled` (default `false`) is a deployment
restart-only selector, not a tenant policy. Environment override:
`RUSTOK_EMAIL_DURABLE_AUTH_RECOVERY_ENABLED`. Use a consistent value across
Auth-serving and recovery-worker hosts sharing a deployment. Registry-only
hosts do not select the binding. Production activation requires the accepted
[Auth recovery delivery ADR](../../DECISIONS/2026-12-13-auth-recovery-email-delivery.md)
and the [Email acceptance procedure](../../crates/modules/rustok-email/docs/implementation-plan.md#deployment-cutover-rehearsal-and-acceptance-source-only).
