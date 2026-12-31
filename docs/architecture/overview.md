---
id: doc://docs/architecture/overview.md
doc_type: current_contract
status: current
owner: platform-architecture
canonical_for:
  - platform-architecture-overview
language: markdown
---
# Platform Architecture Overview

## Contract-First Fluid Architecture

A module author should be able to answer three questions before writing
integration code. Which owner can perform this operation? What does that
owner promise? Which installation can actually provide it?

RusToK starts with a typed contract and a native call in a modular monolith.
A deployment can move supported operations to a separate process without
moving business rules into each caller. The same principle lets a supplier
extend a published capability without maintaining a fork of the platform.

This is the [architectural direction](../../DECISIONS/2026-12-13-contract-first-fluid-architecture.md).
The [unified plan](../research/fluid-backend-architecture-unified-plan.md#contract-first-delivery)
records gaps and sequence. Use the [owner registry](../modules/registry.md)
and linked owner contracts to decide what can run today. This article
does not define a new package format, service API or permission grant.

### Four decisions for each operation

| Question | Example from Accounting |
| --- | --- |
| Who owns the outcome? | Accounting applies posting rules and commits the journal. Digital Keys owns the stock operation. |
| What may the consumer ask for? | The [document posting port](../../crates/modules/rustok-accounting/ports/README.md) accepts a scoped request and returns the committed journal ID. |
| How does it work? | [Accounting](../../crates/modules/rustok-accounting/src/services/journal.rs) claims the operation, applies the rule and writes the journal within its transaction. Replay returns the original result. |
| Where does it run? | [Distribution](../../crates/modules/rustok-distribution/src/lib.rs) binds the selected embedded provider. A remote command would need its own identity, failure and recovery evidence. |

This distinction protects the ordinary path. Reading one owner's data needs
no network hop, event, new projection or lookup in a global service registry.
A second provider must satisfy the same policy, idempotency and result rules.
[This example](../modules/module-presets-plan.md#89-distribution-owner-port-migration)
also shows the limit of the evidence. Posting a document and disclosing a
combined inventory and journal view are separate operations.

### Two ways to extend the platform

A new module can publish operations of its own. A supplier can also implement
a point offered by an existing owner, such as a payment provider slot.
The owner defines which decisions may vary and which invariants always hold.
The [Commerce family](../../DECISIONS/2026-03-25-commerce-family-root-submodules-and-provider-slots.md)
has a root, domain submodules and provider submodules. Lower layers must
remain usable without depending on the umbrella. Family membership grants
no access to another owner's storage.

For a supported extension, the test is whether a previously unknown supplier
can join through the published contract. Its package, declarations, settings
and generated build output may change. Hand-editing a universal component
to recognize that supplier exposes a missing extension point. Adding a new
privileged host operation is a separate design and admission decision.

### How owners interact

| Need | Use | Guarantee to keep |
| --- | --- | --- |
| Work inside a module | Its service or query | One authority and the required local transaction. |
| Immediate result from another owner | Its typed port, bound once by the host | The same business result and policy in every supported profile. Recover uncertain commands by identity. |
| Durable asynchronous effect | The selected [Events writer](./event-flow-contract.md) | Commit the fact with the mutation. Track delivery and completed effects separately. |
| Structured selection across owners | [Query Graph inside Index](../../crates/modules/rustok-index/docs/implementation-plan.md#target-architecture) | Select one admitted root. Only maintain copies when justified. |
| Ranked discovery | [Search](../../crates/modules/rustok-search/docs/README.md) | Verify publication, channel and audience before revealing results, counts or suggestions. |
| Repeated computation | [Cache](../../crates/modules/rustok-cache/README.md) | The source owner defines freshness. Local fallback cannot replace authoritative invalidation, leases or atomic comparisons. |
| Physical objects | [Storage](../../crates/utils/rustok-storage/README.md) | Reuse `object_store` for trusted callers. Owners keep metadata, authorization, keys and retention responsibilities. |

### Which extensions can run today?

| Profile | Entry and trust boundary | Current limit |
| --- | --- | --- |
| Trusted native Rust | Reviewed build, selected modules, typed ports and [runtime extensions](../../DECISIONS/2026-04-20-module-runtime-extensions-for-capabilities.md). A rebuild may be required. | A native package has host-process privileges. Some bindings still need handwritten adapters. A Rust trait alone provides no external installation path. |
| Remote provider | Configured owner client and authenticated service for specified operations, such as Product catalog reads. | Separate process and separate storage are independent choices. A read profile proves nothing about writes, events or migrations. |
| WebAssembly guest | [SDK and WIT](../../crates/utils/rustok-module-sdk/docs/README.md) with validated host calls and explicit grants. | No direct native port registration. A sandboxed component can run in-process. |
| Rhai | A supported [sandbox executor](../../crates/workers/rustok-sandbox/README.md) under policy, including worker execution where configured. | A worker failure cannot authorize unrestricted execution. A Rust package or WIT interface cannot be assumed available to a script. |
| Artifact UI | The host interprets admitted [declarative contributions](../../crates/modules/rustok-modules/ports/src/artifact.rs). | Verify individual surfaces and actions. A descriptor cannot install arbitrary native UI code. |

See the [author's capability matrix](../modules/module-authoring.md#select-an-extension-profile)
for the actual operations and missing proofs. A background worker running
owner tasks is a separate placement choice. It conveys no additional grants.

## Main Layers

### 1. Host Applications

- `apps/server` — main runtime host, HTTP/GraphQL entry point and composition root
- `apps/admin` — Leptos admin host
- `apps/storefront` — Leptos storefront host
- `apps/next-admin` — Next.js admin host
- `apps/next-frontend` — Next.js storefront host

Host applications assemble the runtime, mount module-owned surfaces and must not
take ownership of module domain logic.

### 2. Platform Modules

For tenant-managed native modules, the selected `modules.toml` and
runtime registry distinguish two lifecycle categories

- `Core`
- `Optional`

Platform modules publish their own runtime contracts, transport surfaces,
RBAC ownership and local documentation. For path modules, the following are required:

- `rustok-module.toml`
- root `README.md`
- `docs/README.md`
- `docs/implementation-plan.md`

### 3. Shared / Support Crates

Shared crates provide foundation contracts and reusable infrastructure:

- `rustok-core`
- `rustok-api`
- `rustok-events`
- `rustok-storage`
- `rustok-test-utils`
- `rustok-commerce-foundation`

They may be critical for runtime, but they do not become platform
modules on their own without a slug in `modules.toml`.

### 4. Capabilities and composition

The [selected manifest](../../modules.toml) determines native membership.
The [Distribution registry](../../crates/modules/rustok-distribution/src/lib.rs)
and [host validation](../../apps/server/src/modules/manifest/mod.rs)
establish which implementations the running host can bind.
The [generated module map](../modules/overview.md#platform-modules) lists
current classifications and the [preset plan](../modules/module-presets-plan.md)
tracks changes. A capability can be implemented by a module, a library or a
selected adapter. Its name alone confers no lifecycle or execution rights.

## Runtime Composition

| Check | Question | Example of a refusal |
| --- | --- | --- |
| Selection | What did the operator request through a preset or explicit choice? | An unavailable version cannot satisfy a required dependency. |
| Build and registration | Are the selected implementations in the running build and actually bound? | An old process cannot invoke a reader added only to a new manifest. |
| Deployment | Is the required release, provider and dependency set ready? | Pending node reconciliation blocks admission where required. |
| Tenant policy | Are the necessary owners currently enabled and is the integration allowed? | Both owners exist but this tenant disables enrichment. |
| Invocation | Is the principal authorized now for this operation and scope? | A revoked or narrower grant cannot read a tenant-wide batch. |

For [AI and Order](../../DECISIONS/2026-12-12-ai-order-status-binding.md),
either owner can run alone. Live status requires both owners, their reader,
current enablement, an affirmative effective setting and current tenant-wide
Order read authority. Inheritance needs an explicit reviewed default. No
grant follows from that default. AI advisory tasks can run without status
data. This optional binding needs no separately installed connector.

A published catalog entry, a verified artifact, an installed release and an
active binding are distinct. Only selected packages and their dependencies
should determine runtime size. The external package catalog is separate
from the commerce marketplace for offers. See [Modules](./modules.md)
for lifecycle and the [manifest guide](../modules/manifest.md) for build inputs.

### Optional capabilities by operation

Start with the smallest business operation that would lose a guarantee.
Use the [dependency classification](./settings.md#dependency-and-capability-classification)
before adding a manifest edge. If the owner has a valid operating mode
without the provider, describe which operations still work. Independence
from one provider says nothing about the owner's other prerequisites.

| Consumer and operation | What remains available | What needs a separate decision |
| --- | --- | --- |
| [Digital Keys and Accounting](../../crates/modules/rustok-digital-key/docs/README.md#accounting-workspace) | Inventory, receipt and issue work without Accounting. Acquisition cost remains a stock fact. | Journal reads and posting have distinct grants. Flex adds annotations. Losing Flex alone leaves authorized journal access intact. |
| [AI and Media](../../DECISIONS/2026-12-12-ai-owner-bindings.md) | Media accepts ordinary uploads without AI. | Generating and saving an image requires both owners, effective `media_images` intent and current permissions. Check before inference and again before import. A refusal at the second check prevents the Media write even if inference already ran. |
| [Index selection](../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md) | Unrelated roots can keep serving. | A missing visibility check cannot be skipped to fill a page. Refuse the affected query if authorized selection, count and pagination cannot be guaranteed. |

Both admin clients expose the Accounting section in Digital Keys conditionally.
The [image task](../../crates/modules/rustok-ai/docs/README.md#integration-settings-for-blog-product-and-media)
runs from AI admin. Adding that action inside Media is
[planned editor work](../modules/module-presets-plan.md#810-optional-integrations-in-owner-editors).
An editor action that starts an AI task which calls a Media import port
does not require either module to depend on the other at startup. Check
cycles in the required dependency graph separately from calls and event
subscriptions. A handler that republishes its own trigger still needs a
termination rule.

For a tenant-scoped change, test the following sequence through the
[normal consumer](../backend/module-backend-verification.md#external-contract-evidence).

1. Enable the contribution for two tenants. Start work for the first,
   then revoke its grant or disable its integration. Keep the shared
   provider available to the second tenant. For example, changing
   `media_images` for one tenant must leave the [shared AI workers](../../crates/modules/rustok-ai/README.md#purpose)
   available to others.
2. Refuse new protected calls in the revoked scope, including direct
   requests and newly submitted jobs. Discard stale UI responses. Check
   that cached data cannot cross tenant or permission boundaries. Preserve
   unrelated work.
3. Apply the owner's [in-flight and disable rules](./settings.md#tenant-integrations-and-contextual-capabilities).
   Block unsafe withdrawal or drain pending work under those rules.
   Preserve committed effects, receipts and outstanding delivery obligations.
   Resolve an uncertain command by its original identity.
4. Re-enable with fresh policy checks. Verify retained data, an unchanged
   second tenant and zero duplicate effects. Exercise provider failure
   separately. A timeout alone cannot establish absence or authorize a
   fallback.

## UI and Transport Policy

The [Rust UI package model](../UI/module-package-architecture.md#independent-packages-and-deployment)
shares state, models and transport within Rust. Next.js implements its own
React surfaces through GraphQL or REST. Verify capabilities, routes and
access restrictions across clients independently of backend placement.

- Module-owned UI stays with the module itself
- Leptos surfaces are published through `admin/` and `storefront/` sub-crates
- Internal Leptos data layer uses `#[server]` functions by default
- GraphQL remains a parallel transport contract
- Host applications only mount surfaces and routes
- Locale is selected by the host/runtime layer and passed to UI packages as effective locale

## Keeping a correct result across deployments

For shared PostgreSQL reads, owners can publish parameterized SQL.
Distribution can compose the approved inputs in one snapshot. Product and
Channel, for example, must establish eligible, current rows before selection,
ordering, exact counts and pagination. The [existing owner contracts](../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md)
cover specific replay and visibility checks. The [live catalog join](../../crates/modules/rustok-index/docs/implementation-plan.md#shared-postgresql-joins)
is a comparison to run. The mounted list still uses Product Direct.

Two independent databases cannot share that snapshot by issuing two RPCs.
Prove compatible revisions and complete bounded inputs, qualify a maintained
copy with explicit lag and recovery limits, or refuse the operation.
For writes, retain co-located atomic participants until a reviewed workflow
can preserve the required outcome.

[Events](./event-flow-contract.md) accepts `outbox` and `iggy` for new
settings. Outbox writes `sys_events`. Iggy captures new events through
the PostgreSQL transactional journal without a new `sys_events` row.
`outbox_iggy` is readable for transition and drain. No profile implies
that a consumer has already applied an effect. Search refresh uses Events
independently of the catalog query strategy.

## Operating and changing a boundary

- During initial development, native service ports have a single current
  contract in the owner package. Use an unversioned contract identifier; do
  not add parallel compatibility ports or version routing before a release.
  This does not rename durable identities or change stored or wire formats.

- Authenticate the principal and peer. Derive tenant scope at the trusted
  boundary. Preserve delegation, channel, locale, deadlines and trace context.
  Agent operations remain limited to the intersection of the subject's and
  agent's permissions. A declaration or serialized claim grants nothing.
- Apply [settings](./settings.md) at their declared scope. Distinguish
  changes effective immediately from restart or redeployment. Pass scoped
  secret access and support rotation without exposing credentials to guests.
- Budget time, CPU, memory, storage, network and concurrent work. Preserve
  backpressure. Separate requested topology from observed bindings and
  report denial, incompatible versions, stale data, transport failure and
  uncertain outcomes without logging secrets or private payloads.
- Plan [schema evolution](./database.md#migration-release-boundary),
  export, restore and deletion with the owner. A code rollback cannot undo
  data changes. Test restoration of owner state, objects, permissions,
  effective configuration and event positions under compatible identities.

## Readiness Criteria for Architecture Changes

Use the [verification guide](../backend/module-backend-verification.md#external-contract-evidence)
for evidence and [the unified plan](../research/fluid-backend-architecture-unified-plan.md#acceptance-scenarios)
for the platform scenarios. A status applies only to the documented scope.
`boundary_ready` can be static. Record actual executions separately.

## Related Documents

- [Module Architecture](./modules.md)
- [Platform Diagram](./diagram.md)
- [Architecture Principles](./principles.md)
- [Module Platform Overview](../modules/overview.md)
- [Module and Application Registry](../modules/registry.md)
- [`rustok-module.toml` Contract](../modules/manifest.md)
