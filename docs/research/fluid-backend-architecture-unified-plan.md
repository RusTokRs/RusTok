---
id: doc://docs/research/fluid-backend-architecture-unified-plan.md
kind: project_overview
language: markdown
last_verified_snapshot: snap_jsonl_00000021
source_language: markdown
status: verified
---
# Unified Fluid Backend Architecture (FBA) Implementation Plan for RusTok

This is the **single current FBA implementation plan**. It sequences the
[contract-first decision](../../DECISIONS/2026-12-13-contract-first-fluid-architecture.md) and the
[architecture vision](../architecture/overview.md#contract-first-fluid-architecture).
The [embedded-first focus](#24-active-embedded-first-foundation-plan-2026-h2)
still governs deployment. Owner plans and the [readiness board](../modules/registry.md#ffafba-readiness-board-module-owned-ui)
record delivery. The stages below coordinate work across them.

## Contract-first delivery

**Start with the consumer.** Name one operation, identify the person or
service using it and record the current result, authority and recovery path.
Establish the baseline for that boundary before changing dependencies.
Complete one path through the real host before copying the pattern elsewhere.
Use the [Distribution queue](../modules/module-presets-plan.md#89-distribution-owner-port-migration)
for migration order and the [optional UI checks](../modules/module-presets-plan.md#810-optional-integrations-in-owner-editors)
for affected surfaces. Neither depends on a new remote service or package catalog.

### First command through the selected provider

Digital Keys → Accounting is the embedded reference. The
[consumer](../../crates/modules/rustok-digital-key/src/controllers/mod.rs)
maps receipt and issue operations to [AccountingDocumentPostingPort](../../crates/modules/rustok-accounting/ports/src/lib.rs).
[Distribution](../../crates/modules/rustok-distribution/src/lib.rs) binds the provider.
[Accounting](../../crates/modules/rustok-accounting/src/services/journal.rs) applies the tenant rule
and commits the journal and replay identity. This is one Accounting transaction.
It makes no claim of atomicity with an earlier Digital Keys stock operation.

On 2026-12-13 at `0e96b056d176` the following
[embedded regressions](../../crates/modules/rustok-distribution/src/digital_key_accounting_tests.rs)
passed (2 executed, 0 failed). They cover provider selection, authorization,
missing rules, both stock operations and repeat delivery returning the original
journal ID and initiator. The combined grid, external packages, PostgreSQL
deployment and RPC require their own evidence.

```bash
cargo test --locked -p rustok-distribution --lib --no-default-features --features mod-digital_key,mod-accounting digital_key_accounting_tests
```

The next open queue entry at this baseline is Product and Groups → Taxonomy.
Trace both explicit and registered providers. Separate reads from calls using
a caller's transaction. Test rollback, duplicate tag creation, locale fallback
and scoped category selection before replacing a binding.

### Order and dependencies

P0–P9 coordinate different owners. Stages A–C below describe the engineering
work within each selected boundary. D–G are conditional extraction pilots.
Apply security, data migration, compatibility, failure and recovery checks at
every step. Existing bounded work can provide evidence for several rows.

| Step | Prerequisite and owner | Deliverable and exit condition |
| --- | --- | --- |
| P0 · Baseline (A) | Named owner and consumer | Complete the [evidence matrix](#baseline-matrix) for the chosen scope. Classify every dependency and record who owns each open change. |
| P1 · Contracts (B) | P0, API, Core, FBA, Runtime and affected owners | Separate portable types from native execution only where required. Client builds exclude owner runtimes and drivers. Inspect actual feature graphs and test authority and error mapping. |
| P2 · Reference operation (B/C) | P1, consumer, owner and Distribution | Reproduce the Accounting pilot above. For transport comparison use a currently supported [Product profile](../../crates/modules/rustok-product/docs/implementation-plan.md#fba-deployment-scope-review-2026-11-06). Record supported operations separately. |
| P3 · Extensible capabilities (B/C) | P0–P2 for each required contribution | Prove typed registration, authorization, withdrawal and compatibility. Work through the matrix below, including contract design for [Index M9.6](../../crates/modules/rustok-index/docs/implementation-plan.md#public-index-and-query-graph-contracts). Record unavailable capabilities explicitly. |
| P4 · Domain isolation | P0 inventory and accepted replacement contract | Use the [owner-port queue](../modules/module-presets-plan.md#89-distribution-owner-port-migration). Preserve shared transactions and SQL snapshot guarantees. Remove replaced calls and duplicate policy in each converted slice. |
| P5 · Composition | P3 and P4 for the selected operation | Retain reviewed bindings and deterministic generation. Prove required, optional, disabled, missing, incompatible and ambiguous providers. Compare hand-edited files for a new provider. |
| P6 · External lifecycle | P5 and an admitted package profile | [Modules](../modules/module-control-plane-consolidation-plan.md), build and verification workers, SDK and Sandbox prove installation, update, revocation, drain, data retention and restore for the profile. |
| P7 · Client integration | P5 and the relevant P6 surface | [FFA and client owners](../UI/module-package-architecture.md) prove mounted routes, actions, denial and locale parity for supported hosts. Display selected and observed topology separately. |
| P8 · Independent package | Required P3–P7 cases for one named profile | Build from a separate repository using released or pinned public inputs. Use [the external procedure](../backend/module-backend-verification.md#external-contract-evidence) to close M9.6 for Index or the corresponding owner case. No inherited claims across profiles. |
| P9 · Package catalog | P8, Modules and operators | Verify immutable publisher and release lineage, dependency resolution, selective download, update, trust withdrawal, recovery and bounded catalog costs. Retain only selected dependencies in the runtime. |

### Baseline matrix

**Partial baseline, 2026-12-13, `0e96b056d176`.** The command
`python3 scripts/architecture_dependency_guard.py --fba-inventory` reported
59 local owners, 65 direct runtime-package edges and 27 consumers. Review
each edge under the actual build features. Counts alone cannot establish
runtime calls, private SQL, RPC behavior or a defect. New runtime checks
here cover the two Accounting cases and [native Index tests](../../crates/modules/rustok-index/docs/implementation-plan.md#public-index-and-query-graph-contracts).
Other entries below describe source inspection and pending checks.

| Requirement and owner | Existing evidence | Gap and next observable check |
| --- | --- | --- |
| Shared context, types and hosting | [API features](../../crates/libs/rustok-api/Cargo.toml), [native runtime](../../crates/libs/rustok-api/src/runtime.rs), [Core](../../crates/libs/rustok-core/src/module.rs), [FBA descriptors](../../crates/libs/rustok-fba/src/lib.rs), [Runtime](../../crates/libs/rustok-runtime/README.md) | Check the default and runtime graphs separately. Trace native `tenant_modules` locking and the settings writer before moving executable SQL. Verify an operation racing a tenant disable still obeys its transaction fence. |
| Public owner ports and composition | [Accounting](#first-command-through-the-selected-provider), [Distribution generation](../../crates/modules/rustok-distribution/src/generation.rs), [provider bindings](../../crates/modules/rustok-distribution/src/lib.rs) | Compare generated selection with actual registration and invocation. Review AI, Taxonomy, Product, Channel, Inventory, Pricing, Marketplace, localized Index and static write admission in the existing queue. Retain build identity and explicit providers. |
| Auth, Tenant, RBAC and Modules | [Built-ins](../../crates/libs/rustok-api/src/permissions.rs), [artifact admission](../../crates/libs/rustok-api/src/artifact_permissions.rs), [RBAC catalog](../../crates/modules/rustok-rbac/src/artifact_permission_catalog.rs) | Distinguish registered resources from effective grants. Test namespace collision, default denial, cross-tenant access, policy epoch change, revoke during use and rollback without resurrecting permissions. |
| Events, Outbox and Iggy | [Typed contracts](../../crates/libs/rustok-events/src/contract.rs), [delivery profiles](../../crates/modules/rustok-events-module/src/profile.rs), [guest publication](../../crates/modules/rustok-modules/src/capability_events.rs) | A guest event uses the existing envelope. Independently registering a typed family needs an owner design preserving schema digests, wire IDs, validation, retry, poison handling and replay. Verify both supported delivery profiles and separate publication from completion. |
| Search | [Source registration](../../crates/modules/rustok-search/ports/src/embedded.rs), [trusted ports](../../crates/modules/rustok-search/src/ports.rs), [Search plan](../../crates/modules/rustok-search/docs/implementation-plan.md) | Native registration includes database-aware wiring. Define the portable subset only for a real consumer. Test audience, channel, withdrawal and publication freshness through the public path. Raw admin ports cannot serve it. |
| Index | [Native source contract](../../crates/modules/rustok-index/ports/README.md), [fixture](../../crates/modules/rustok-index/tests/native_source_contract.rs) | Prove a separate supplier can both publish and consume an admitted operation without private dependencies. Test a shared SQL snapshot separately from independent stores. |
| Cache and Storage | [Cache backend](../../crates/modules/rustok-cache/ports/src/lib.rs), [object storage](../../crates/utils/rustok-storage/README.md) | Test generation changes during a load, backend loss and unsupported CAS. Verify owner key isolation and restore. No privileged storage client in a guest. |
| Package trust and execution | [Modules](../../crates/modules/rustok-modules/src/trust.rs), [verification worker](../../crates/workers/rustok-verification-worker/src/lib.rs), [WIT](../../crates/utils/rustok-module-sdk/wit/module-runtime.wit), [host routes](../../apps/server/src/services/artifact_runtime.rs) | Trace the exact artifact digest from verification to serving. Reject tampering, unsupported imports, stale grants and resource overruns. Verify revoked work cannot restart under the wrong tenant. |
| Identity and recovery | [Migrations](../../crates/utils/rustok-migrations/README.md), [data restore](../../DECISIONS/2026-07-22-artifact-data-snapshot-restore.md), [physical identity](../../DECISIONS/2026-12-08-module-physical-object-identity.md) | Exercise ordered migration and safe refusal. Restore a compatible owner namespace and revision, reject a same-slug replacement and prove object, policy and event continuity. |
| Settings, localization, jobs and clients | [Settings](../architecture/settings.md), [i18n](../architecture/i18n.md), [artifact contributions](../../crates/modules/rustok-modules/src/artifact.rs), [host and package rules](../UI/module-package-architecture.md) | Identify which profiles support each contribution. Prove job registration, lease loss and drain where claimed. Trace an API action through its mounted UI, localize UI and domain content separately, remove the action after revocation. |

### Baseline verification gaps

The following checks also failed on the unmodified `0e96b056d176` snapshot.
They identify discrepancies to resolve before claiming conformance in the
affected scope. A textual check failure alone does not establish incorrect
runtime behavior.

| Check | Observation | Owner action before acceptance |
| --- | --- | --- |
| `npm run verify:manifest` | [Host inventory](../../xtask/src/root_commands.rs) omits [the Marketplace build](../../modules.marketplace.toml). [Admin](../../apps/admin/Cargo.toml) includes `rustok-marketplace-listing-admin` and its [owner manifest](../../crates/modules/rustok-marketplace-listing/rustok-module.toml) declares it. | Reconcile the validation inventory with shipped profiles. Verify omitted and selected builds separately without making Marketplace a default. |
| [Blog FBA](../../scripts/verify/verify-blog-fba.mjs) | Comments lists `set_thread_status`. The Blog consumer lists a smaller operation set. | Establish what Blog actually calls, check the published subset and require evidence for every claimed operation. Do not grant an unused operation just to match lists. |
| [API surface](../../scripts/verify/verify-api-surface-contract.mjs) | The [shipping mapper](../../crates/modules/rustok-commerce/src/controllers/admin/shipping.rs) carries retryability in several branches. The check expects one occurrence. | Exercise each owner error through the HTTP mapper and reconcile the check with the observable retry policy. |
| [Frontend host FFA](../../scripts/verify/verify-frontend-host-ffa-contract.mjs) | The enabled-module sidebar expression and storefront `build_header_links` markers are absent. | Verify actual navigation, enablement, locale links and changes after revocation on the mounted clients. Reconcile the checks with the proven paths. |

### Acceptance scenarios

These checks are open until a linked result covers the exact scope. One
profile may satisfy several checks. Unsupported required cases block that claim.

| Scenario | Evidence required |
| --- | --- |
| 1. Previously unknown package | Use the [external fixture procedure](../backend/module-backend-verification.md#external-contract-evidence). Zero manual edits to universal source code and zero undeclared grants. |
| 2. New provider for an existing slot | Resolve one compatible implementation according to declared cardinality. Refuse ambiguity, a cycle and an incompatible dependency before serving. |
| 3. Events delivery | Run equivalent owner mutations under Outbox and Iggy. No publisher source changes, lost committed facts or duplicate effects after crash and redelivery. A future backend must pass the same cases. |
| 4. Cache backend | Compare supported operations after a controlled change. Reject unsupported distributed guarantees, stale writes and leaked leases. |
| 5. Independent provider | Compare a declared embedded and remote operation through its real consumer. Include timeout after commit, replay, cancellation and loss of provider. Zero hidden local substitutions. |
| 6. Independent UI | Check a supported admin or storefront client for route, action, locale, denial and error parity. Verify a headless client independently of backend placement. |
| 7. Upgrade | Compare previous and candidate contracts, migrations and retained records. Reject incompatible consumers before activation and verify rollback or explicit refusal. |
| 8. Live withdrawal | Revoke a grant and disable one owner during a call, job and subscription. Verify new calls fail or omit optional data, in-flight work follows policy and pending obligations drain safely. |
| 9. Recovery | Restore a consistent owner, object, configuration, artifact and event boundary. Measure data loss and recovery time against agreed limits. Reconcile derived state before serving it. |
| 10. Catalog scale | Increase published package count with fixed installed closure. Measure artifact downloads, binary bytes, registry entries, startup memory and query latency. Require bounded pagination and zero growth of the loaded provider set. |

Before a trial, name the operation, exact selected builds, data size, trust
boundary, expected semantics, recovery and resource budgets. Record actual
sample counts, errors, p95/p99, calls, bytes and peak memory where relevant,
and compare embedded overhead against the existing direct call. Include
failed, skipped and unsupported cases and a rollback owner. Do not invent
thresholds after observing results.

## 1) Purpose and Boundaries

## 1.1 Purpose

Make each real owner boundary usable through its published contract in
the modular monolith. Qualify independent execution only for named profiles
with an operational need.

## 1.2 FBA Architectural Invariant

All stages preserve:

- `module identity` (slug/ownership/responsibility area);
- `service contract` (commands, queries, events);
- `domain rules` and policy semantics.

For an explicitly supported profile, topology and adapters change while owner semantics
remain stable. The profile must name its operations and outgoing dependencies. Remote
capability coverage does not imply complete module extraction, equivalent transactions,
autonomous storage or current UI/API parity. The
[canonical FBA contract](../backend/module-backend-architecture.md#fba-contracts)
defines these distinctions. Each native module keeps one owner identity, with
published contracts in its nested `ports/` package and implementation in the root package.

## 1.3 What Is Prohibited

- "Each crate = a microservice".
- Duplicating business logic across transport handlers.
- Consumer access to another owner's private tables, including in a shared database.
- Premature migration to service-owned DB before ports/events/observability are mature.

---

## 2) Stage Structure and Execution Gates

1. **Stage A — Scope and evidence**
2. **Stage B — Basic FBA Contracts (Before Transport)**
3. **Stage C — Event Discipline and Contract Testing**
4. **Stage D — Pilot 1 (async/read-boundary)**
5. **Stage E — Pilot 2 (Inventory Reservation)**
6. **Stage F — Pilot 3 (Payment/Fulfillment/Product read/Pricing)**
7. **Stage G — Selective Storage Decomposition and Write Extraction**

The labels preserve the planning sequence, but named Inventory/Product examples do not
override the active embedded-first focus or schedule remote deployment. For any selected
pilot, complete its contract/event/consistency prerequisites before transport and storage
cutover. The Media/Search proposal has its own candidate scope and acceptance gates.

## 2.1 Current FBA Tracks and Unified Template

Current statuses come from owner-local implementation plans and are projected into the
[central readiness board](../modules/registry.md#ffafba-readiness-board-module-owned-ui).
This plan does not maintain a third independent status table. Each track uses neutral
ports, provider/consumer metadata, typed errors, source guards and explicitly scoped
execution/failure evidence.

Track entrypoints include:

- Product catalog reads: `ProductCatalogReadPort`,
  `crates/modules/rustok-product/contracts/product-fba-registry.json` and the
  [Product plan](../../crates/modules/rustok-product/docs/implementation-plan.md).
- Ecommerce orchestration and owner ports: the [central registry](../modules/registry.md)
  links Commerce, Pricing, Inventory, Customer, Cart, Order, Payment, Fulfillment and Tax.
- `blog` consumes `CommentsThreadPort` through
  `crates/modules/rustok-blog/contracts/blog-fba-registry.json`.
- `ai-product` uses `ai-product-fba-registry.json` and
  `ai-product-runtime-fallback-smoke.json` under its owner `contracts/` directory.
- `ai-media` consumes `MediaAssetReadPort` with `ai-media-fba-registry.json` and
  `ai-media-runtime-fallback-smoke.json` under its owner `contracts/` directory.
- `ai-alloy` records `alloy_script_execution_policy` in `ai-alloy-policy-registry.json`.
- Page Builder/Pages, Media/SEO/Profiles, Search and foundation capabilities retain their
  own registries and plans; their status and verification scope must be read there.

Evidence whose filename contains `runtime-smoke` may be a source/metadata check only.
Read its execution status and commands before claiming a real owner invocation.

Uniformity rules:

1. **FBA remains the rollout name, not a mandatory type prefix.** Code-facing contracts use neutral names (`PortContext`, `PortError`, `*Port`, `provider`, `consumer`).
2. **Status source is local `docs/implementation-plan.md`, the central board is synced in the same change.** Do not leave `not_started` if there is active FBA provider/consumer evidence.
3. **Machine-readable metadata is mandatory for provider/consumer tracks.** For `page_builder -> pages` the source is `page-builder-fba-registry.json`; subsequent tracks must reuse the same format or explicitly extend it in this plan, not create a parallel format.
4. **Neutral port primitives apply only to new/updated ports.** Existing FBA slices are not mechanically rewritten without feature work; upon the next change they are brought to the same `context/error/idempotency/deadline` requirements.
5. **Promotion to `boundary_ready` or `transport_verified` requires evidence.** Metadata or FFA split alone does not count as remote/runtime verification.

## 2.2 Structural Standard for Module Migration

### Proposed whole-module extraction pilots: media and search

The Media/Search proposal targets whole-module deployments rather than a separate
microservice per port. It remains Proposed; existing bounded adapters are current
implementation and do not establish that the proposed isolated services exist. `media` is the storage/read pilot and
`search` is the query/connector pilot. The modular monolith remains the default.
Media loopback transport conformance is accepted; an actual process split still
requires isolated-runtime evidence.

[Search](../../crates/modules/rustok-search/src/ports.rs) owns engine selection.
`SearchQueryPort` and `SearchSuggestionPort` are trusted raw interfaces.
A storefront must use `execute_audience_eligible_search` and
`SearchSuggestionService::storefront_suggestions` with the resolved channel
and audience. Qualify those paths separately from administrative queries.
Use native source registration and publication checks as examples. A
portable independent Search provider still needs its own contract and tests.

Search refresh remains on Events. The [Index delivery plan](../../crates/modules/rustok-index/docs/implementation-plan.md#query-graph-delivery)
owns structured planning, the Direct serving baseline and evidence for
materialized reads. Removing [obsolete Search SQL](../../crates/modules/rustok-search/docs/implementation-plan.md#catalog-search-without-retired-index-tables)
does not depend on extraction or on a new Index projection.

The extraction order is:

1. contract and error-matrix hardening;
2. generic gRPC loopback conformance for the existing ports;
3. isolated `media` process/database/storage proof;
4. isolated `search` query process with internal connector selection;
5. optional index-ingestion split after replay, duplicate, lag, rebuild, and
   recovery evidence;
6. performance and operational comparison against the in-process baseline.

The proposed decision and required acceptance evidence are recorded in
`DECISIONS/2026-07-16-media-search-extraction-boundaries.md`. No other module
is promoted to a remote deployment class by this plan.

### Extraction execution status

Product offers separately selected catalog read and command profiles.
See the [Product owner plan](../../crates/modules/rustok-product/docs/implementation-plan.md)
for operations, consumer coverage and storage constraints. Media has bounded
metadata/control and image descriptor adapters. The [owner plans](../modules/registry.md)
record actual coverage and open evidence.
The July 16 Media/Search ADR remains a proposal, not an accepted completion record.

The deployment default remains the modular monolith. Media now has its bounded
metadata/control gRPC adapter and compiled loopback conformance. This does not
authorize a production process/database split without the remaining operational
evidence.

Resume only after the platform baseline has explicit evidence for the affected
scope: reproducible targeted compilation/tests, a resolved `Cargo.lock`
baseline, owner API contracts with typed error behavior, and no unapproved access
to another owner's data or implementation on the paths being changed.

For a pilot admitted by the [re-entry gate](#completion-and-re-entry-gate),
use the following order.

1. Re-audit `rustok-fba` and `rustok-runtime`; add a shared transport or
   conformance primitive only after two real module consumers demonstrate the
   same need.
2. Complete Media owner write/control coverage for upload, delete,
   translations, and reconciliation. Keep large binary data on Media-owned streaming
   REST or a presigned upload flow; do not put blobs in generic gRPC DTOs.
3. Implement the internal Search connector writer and owner ingestion/control
   contract for schema synchronization, document upsert/delete, rebuild, and
   health. Connectors remain private to `rustok-search`.
4. Check the [independent Search migration](../../crates/modules/rustok-search/docs/implementation-plan.md#catalog-search-without-retired-index-tables)
   before qualifying a service. Preserve owner-published category and facet
   facts through Search ingestion. No replacement Index dependency is required.
5. Media loopback gRPC conformance is complete. Add isolated database/storage
   evidence for Media, then add the isolated Search query-service profile.
6. Require compiled and live evidence for deployment, including authorization,
   retry, restart, observability and recovery.

For each provider or consumer increment record the applicable evidence below.
The [readiness rules](../backend/module-backend-verification.md#fba-evidence)
determine what a status can establish.

1. **Local source of truth:** `crates/modules/<module>/docs/implementation-plan.md` contains
   `## FFA/FBA status`, current role (`provider`, `consumer`, `orchestrator`, `support`)
   and evidence on boundary/metadata/verification.
2. **Central status:** `docs/modules/registry.md` contains a synchronized readiness board row
   with the same FBA status and a link to the local plan.
3. **Runtime metadata:** `rustok-module.toml` or module-owned machine-readable registry
   captures the provider/consumer dependency profile, contract versions, degraded modes and
   toggle/fallback profiles if the module participates in a provider/consumer track.
4. **Contract location:** published DTO, port and error contracts live in the owner's
   nested `<owner-package>-ports` package. Shared platform primitives belong in foundation
   crates. Host composition uses published contracts without taking domain ownership.
5. **Verification location:** alongside machine-readable metadata there is an anti-drift/fallback gate
   (`scripts/verify/*` or module-local verifier), and the local plan lists command/evidence.
6. **Evidence packet:** retain executed before/after results, smoke outcomes,
   metrics, traces and the rollout or withdrawal decision. Label synthetic
   fixtures separately. They cannot establish deployed behavior.
7. **Docs sync:** if FBA status, provider/consumer metadata, ports/events, routing,
   tenancy, UI contract or observability changes, local docs, central board
   and this unified plan are updated simultaneously if the standard itself changes.


### Historical increments

The dated entries below retain historical scope and reported results. They do not
supersede current owner plans or certify the current revision after later contract changes.

As of 2026-06-16 the ecommerce provider track additionally received a unified static evidence layer for future contract tests: `pricing`, `inventory`, `order`, `payment`, `fulfillment`, `customer` and `cart` have `contracts/evidence/*-contract-test-static-matrix.json`, the command `npm run verify:ecommerce:fba` runs registry + evidence gates, including checking evidence packet compliance with provider registry cases/fallback profiles via `npm run verify:ecommerce:fba-contract-evidence`. This still does not promote status to `boundary_ready`: runtime execution and fallback smoke remain separate gates.

As of 2026-06-29 `payment` and `fulfillment` have been promoted to `boundary_ready` based on provider SPI live-adapter executed evidence: `crates/modules/rustok-payment/contracts/evidence/payment-provider-spi-live-adapter-evidence.json` and `crates/modules/rustok-fulfillment/contracts/evidence/fulfillment-provider-spi-live-adapter-evidence.json` capture concrete external adapter contract execution for guarded invocation, typed provider-error mapping, degraded fallback, unavailable-mode blocking and webhook/tracking replay delegation. Base port contract/fallback smoke for `PaymentCollectionPort` and `ShippingSelectionPort` remains follow-up before `transport_verified`.

As of 2026-06-18 the fast gate `npm run verify:ecommerce:fba-registries` additionally checks in-process provider implementations at each operation level, if the registry declares `in_process_provider_impl`: read operations must call `require_deadline_semantics()?`, write operations with `idempotency_required = true` must call `require_write_semantics()?`, and read operations must not accidentally require write-idempotency. This closes anti-drift for typed context/deadline/idempotency semantics without running expensive compilation, but also does not promote status without runtime contract execution. For `order.checkout_completion.v1` the same fast gate now additionally blocks premature `OrderService` in-process implementation (both registry metadata and source-level impl) until the registry contains `runtime_evidence.checkout_completion_owner_path.status = "runtime_verified"`; this protects the checkout completion boundary from a fake embedded provider without cart/result projection evidence.

As of 2026-06-29 `order` is promoted to `boundary_ready`: `crates/modules/rustok-order/contracts/order-fba-registry.json` contains `runtime_evidence.checkout_completion_owner_path.status = "runtime_verified"`, and `npm run verify:ecommerce:fba` checks the owner `OrderService` implementation for write/read policy, lifecycle delegation, locale-aware snapshot reload and typed unavailable result projection. Remote/base fallback smoke remains a condition before `transport_verified`.

As of 2026-06-18 `product` added to the ecommerce provider track as a catalog read provider: `ProductCatalogReadPort`/`product.catalog_read.v1`, registry `crates/modules/rustok-product/contracts/product-fba-registry.json` and static evidence `crates/modules/rustok-product/contracts/evidence/product-contract-test-static-matrix.json` are included in `npm run verify:ecommerce:fba` together with product dependency in the commerce consumer registry.


As of 2026-06-18 `customer` added to the ecommerce provider track as a customer read-projection provider: `CustomerReadPort`/`customer.read_projection.v1`, registry `crates/modules/rustok-customer/contracts/customer-fba-registry.json` and static evidence `crates/modules/rustok-customer/contracts/evidence/customer-contract-test-static-matrix.json` are included in `npm run verify:ecommerce:fba` together with customer dependency in the commerce consumer registry.


`cart` is an ecommerce provider through `CartCheckoutPort`/`cart.checkout.v2`, covering checkout snapshots and lifecycle writes. Its registry and static evidence are included in `npm run verify:ecommerce:fba` together with the cart dependency in the commerce consumer registry.

As of 2026-06-18 `tax` added as a support provider track for cart tax calculation: `TaxCalculationPort`/`tax.calculation.v1`, registry `crates/modules/rustok-tax/contracts/tax-fba-registry.json` and static evidence `crates/modules/rustok-tax/contracts/evidence/tax-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:tax:fba` without promotion to `boundary_ready` until runtime execution/fallback smoke.

As of 2026-06-30 the batch commerce-domain wave added no-compile runtime-order evidence for `product`, `pricing`, `inventory`, `customer`, `cart` and `tax`: module-owned `contracts/evidence/*-runtime-contract-smoke.json` are checked by the shared `scripts/verify/verify-commerce-domain-fba-runtime-smoke.mjs` with fixture regressions. The gate fixes the order of shared policy/idempotency -> owner provider -> typed error mapping and parity fallback/degraded metadata, but intentionally does not promote modules above `in_progress` until live provider execution.

As of 2026-06-30 the owner-provider wave added a unified no-compile runtime-order gate for `comments`, `rbac`, `workflow`, `region`, `media` and `outbox`: `contracts/evidence/*-provider-runtime-order-smoke.json` and `scripts/verify/verify-owner-fba-runtime-order.mjs` capture shared policy, idempotency, tenant/request validation, owner invocation/evaluation and typed error mapping. `comments` uses canonical `PortCallPolicy::write()`, which already applies write semantics inside the shared primitive. As of 2026-07-01 `outbox` registry/manifest migrated to the single `rustok_api::ports` contract, and the outbox-specific adapter moved to the owner crate, eliminating the reverse runtime dependency from `rustok-api`. Statuses are not promoted without live execution.

As of 2026-06-30 the orchestrator/capability wave added a unified no-compile runtime-order gate for `ai` and `page_builder`: `contracts/evidence/*-orchestrator-runtime-order-smoke.json` and `scripts/verify/verify-orchestrator-fba-runtime-order.mjs` capture AI support-adapter registry parity, direct runtime registration APIs, router fallback diagnostics markers, native/GraphQL admin transport boundary, and page-builder capability flag -> `PortCallPolicy` -> owner service call and authorization -> service call order. Statuses remain `in_progress` until live runtime/tenant evidence.

The consumer wave uses a unified no-compile runtime-order gate for `blog` and `seo`. SEO composes `MediaAssetReadPort` through `SeoMediaAssetReadProvider`; Product supplies its media UUID, while URL-only target records keep their owner descriptor. The static gate does not substitute for tenant/degraded consumer runtime execution, so statuses remain `in_progress`.

As of 2026-06-18 `comments` added as a provider track for generic comment threads: `CommentsThreadPort`/`comments.thread.v1`, registry `crates/modules/rustok-comments/contracts/comments-fba-registry.json` and static evidence `crates/modules/rustok-comments/contracts/evidence/comments-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:comments:fba` without promotion to `boundary_ready` until runtime execution/fallback smoke.

As of 2026-06-19 `search` added as a provider track for search query/suggestions boundary: `SearchQueryPort`/`SearchSuggestionPort`/`search.query.v1`, registry `crates/modules/rustok-search/contracts/search-fba-registry.json` and static evidence `crates/modules/rustok-search/contracts/evidence/search-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:search:fba`; as of 2026-06-29 executable no-compile runtime fallback/contract/invocation evidence promoted FBA status to `boundary_ready`, and live runtime contract execution remains a condition for `transport_verified`.

As of 2026-06-19 `blog` added as a consumer track for `comments.thread.v1`: registry `crates/modules/rustok-blog/contracts/blog-fba-registry.json`, static evidence `crates/modules/rustok-blog/contracts/evidence/blog-comments-consumer-static-matrix.json`, no-compile source-smoke `crates/modules/rustok-blog/contracts/evidence/blog-comments-runtime-fallback-smoke.json`, manifest `[fba.consumer]` and fast gate `npm run verify:blog:fba` capture `CommentsThreadPort` dependency, fallback profiles and degraded modes without promotion to `boundary_ready` until real runtime execution.

As of 2026-07-22 `media` has compiled embedded/loopback runtime conformance for every `MediaAssetReadPort` and `MediaAssetWritePort` operation in `crates/modules/rustok-media/tests/port_conformance.rs`. The fast `npm run verify:media:fba` gate locks this runtime evidence to the provider registry and static matrix; FBA remains `boundary_ready` until isolated deployment evidence supports `transport_verified`.

The `seo` consumer track for `media.asset_read.v1` is recorded in `crates/modules/rustok-seo/contracts/seo-fba-registry.json`. Product forwards its media asset UUIDs, which SEO resolves through the composed `MediaAssetReadPort`. Other target providers still return URL-only descriptors. The static matrix and `npm run verify:seo:fba` check this wiring and the declared fallback profiles. Promotion to `boundary_ready` requires live provider and degraded consumer execution.

As of 2026-06-20 `ai-media` has a support-consumer track for `media.asset_read.v1`: registry `crates/modules/rustok-ai-media/contracts/ai-media-fba-registry.json`, static evidence `crates/modules/rustok-ai-media/contracts/evidence/ai-media-consumer-static-matrix.json`, runtime fallback smoke `crates/modules/rustok-ai-media/contracts/evidence/ai-media-runtime-fallback-smoke.json` and gate `npm run verify:ai-media:fba` capture `MediaAssetReadPort` dependency, adapter source markers, fallback profile and degraded mode; as of 2026-06-29 support-adapter smoke confirmed by `cargo test -p rustok-ai-media --lib` and status promoted to `boundary_ready`. `ai-alloy` added as a source-level policy track: `crates/modules/rustok-ai-alloy/contracts/ai-alloy-policy-registry.json` and `alloy_script_execution_policy` capture ownership of script runtime payload policy, allowed operations and descriptor runtime operation while runtime composition stays in `rustok-ai`.

As of 2026-06-19 `workflow` added as a provider track for admin read-projection boundary: `WorkflowReadPort`/`workflow.read_projection.v1`, registry `crates/modules/rustok-workflow/contracts/workflow-fba-registry.json` and static evidence `crates/modules/rustok-workflow/contracts/evidence/workflow-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:workflow:fba` without promotion to `boundary_ready` until runtime execution/fallback smoke.

As of 2026-06-19 `rbac` added as a provider track for admin permission-decision boundary: `RbacPermissionDecisionPort`/`rbac.permission_decision.v1`, registry `crates/modules/rustok-rbac/contracts/rbac-fba-registry.json` and static evidence `crates/modules/rustok-rbac/contracts/evidence/rbac-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:rbac:fba` without promotion to `boundary_ready` until runtime fallback smoke.

As of 2026-06-20 `tenant` added as a provider track for tenant read-projection boundary: `TenantReadPort`/`tenant.read_projection.v1`, registry `crates/modules/rustok-tenant/contracts/tenant-fba-registry.json` and evidence `crates/modules/rustok-tenant/contracts/evidence/tenant-contract-test-static-matrix.json` are checked by gate `npm run verify:tenant:fba`; as of 2026-06-29 runtime contract/fallback smoke executed via `cargo test -p rustok-tenant --lib --tests`, evidence marked `runtime_verified`, and status promoted to `boundary_ready`; the current no-compile package `scripts/verify/verify-foundation-fba-runtime-smoke.mjs` adds source-locked fallback smoke `crates/modules/rustok-tenant/contracts/evidence/tenant-runtime-fallback-smoke.json` without running compilation.

As of 2026-06-20 `region` added as a provider track for region/country read-projection boundary: `RegionReadPort`/`region.read_projection.v1`, registry `crates/modules/rustok-region/contracts/region-fba-registry.json` and static evidence `crates/modules/rustok-region/contracts/evidence/region-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:region:fba` without promotion to `boundary_ready` until runtime contract/fallback smoke.

As of 2026-06-20 `channel` added as a provider track for channel/default/host-target read-projection boundary: `ChannelReadPort`/`channel.read_projection.v1`, registry `crates/modules/rustok-channel/contracts/channel-fba-registry.json` and static evidence `crates/modules/rustok-channel/contracts/evidence/channel-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:channel:fba`; as of 2026-06-29 no-compile executable fallback smoke promoted FBA status to `boundary_ready`, and full Rust runtime contract/fallback evidence remains a condition for `transport_verified`.

On 2026-06-20 Index v1 introduced a read-model/rebuild provider track. The destructive Index Engine rewrite removed that track completely: ports, contract identifiers, registry, evidence, verifier integration, projections, and runtime wiring no longer exist. Replacement Index FBA readiness is `in_progress` until new query/rebuild contracts and live provider-consumer evidence are published.

As of 2026-06-20 `outbox` added as a provider track for relay worker control boundary: `OutboxRelayPort`/`outbox.relay_control.v1`, registry `crates/modules/rustok-outbox/contracts/outbox-fba-registry.json` and static evidence `crates/modules/rustok-outbox/contracts/evidence/outbox-contract-test-static-matrix.json` are checked by the fast gate `npm run verify:outbox:fba` without promotion to `boundary_ready` until runtime contract/fallback smoke.

As of 2026-06-20 `email` added as a provider track for transactional delivery boundary: `EmailDeliveryPort`/`email.delivery.v1`, registry `crates/modules/rustok-email/contracts/email-fba-registry.json` and evidence `crates/modules/rustok-email/contracts/evidence/email-contract-test-static-matrix.json` are checked by gate `npm run verify:email:fba`; as of 2026-06-29 targeted delivery-port tests executed via `cargo test -p rustok-email --lib`, disabled-provider noop fallback marked `runtime_verified`, and status promoted to `boundary_ready`; the current no-compile package `scripts/verify/verify-foundation-fba-runtime-smoke.mjs` adds source-locked fallback smoke `crates/modules/rustok-email/contracts/evidence/email-runtime-fallback-smoke.json` for disabled noop/SMTP delivery profiles without running compilation.

The structure check on the current state revealed one fixed gap: `page_builder` already
had FBA provider metadata and registry but was absent from the readiness board and had no local
FFA/FBA status block. Now `page_builder` and `pages` are reflected uniformly: local plan +
central board + machine-readable registry/evidence. Remaining gaps are not a violation of the
standard because they are explicitly recorded as `not_started`/`deferred` or as compile/runtime
blockers in verification output.

## 2.3 Alignment with Target Crate Structure

The [canonical source layout](../backend/module-backend-implementation.md#remote-fba-module-layout)
applies to both new and converted native owners. This view shows where each host
fits and how existing deployment packages converge on the target:

```text
crates/modules/rustok-<module>/
  src/dto|domain|error      # private owner types; published DTOs and errors live in ports/
  src/services|ports        # owner services and implementation-local requirements
  src/entities|migrations   # owner storage and lifecycle
  src/graphql|controllers   # thin owner HTTP and GraphQL adapters
  src/bin/service.rs        # standalone composition, behind the service feature
  ports/                    # <owner-package>-ports: published ports, DTOs, errors and events
    src/grpc/               # optional gRPC client/server adapters for implemented RPCs
    proto/                  # published wire schema for those operations
  admin|storefront          # optional module-owned UI packages with core/transport/ui split
  rustok-module.toml        # runtime metadata, dependencies, provider/consumer FBA sections
  contracts/                # optional machine-readable registry/evidence for provider/consumer tracks

apps/server/
  composition/root wiring   # module registry, GraphQL/REST/controllers, health/metrics
  transport selection       # explicit supported profile, e.g. bounded Product catalog reads
  public API                # host API does not own domain rules
```

Key differences from the `service trait + in-process impl + repository interfaces` schema as a
mandatory template:

1. **Trait-port is not introduced mechanically.** If a module is not yet ready for remote/profile split,
   the service struct remains a valid owner service layer; trait/adapter is extracted on the first
   real boundary or contract-test increment.
2. **Repository interfaces are not mandatory from the first PR.** Currently many modules own SeaORM
   entities/migrations directly; the abstraction seam is added when a remote adapter,
   test double or foreign-table access prohibition is needed.
3. **gRPC is optional within `ports/`.** Publish the owner contract for a real cross-owner
   boundary. Add gRPC for implemented request/response profiles, with stable types, context,
   authorization and conformance evidence. Existing Product and Media `*-transport` packages
   are migration states; preserve their wire contracts while moving the adapters.
4. **Transport adapters already exist, but not all are remote.** GraphQL/REST/`#[server]` live as
   thin adapters on top of owner service/port; gRPC will be another adapter profile, not a new
   business logic implementation.
5. **Machine-readable provider/consumer metadata is already part of the structure.** For
   `page_builder -> pages` this is `page-builder-fba-registry.json` + `rustok-module.toml`; new
   provider/consumer tracks must repeat this pattern or extend it within the unified plan.

The nested ports package belongs to the same module identity. Runtime readiness
requires independent compile and operation evidence. Add source for implemented responsibilities.

### Converge existing owners on published ports

1. Run `python scripts/architecture_dependency_guard.py --fba-inventory` to locate
   direct runtime-package edges. Inventory real consumers, foreign SQL and native
   shared transactions in each owner plan. A dependency edge is a review candidate.
   Separate neutral shared facilities, such as the transactional Events writer, from
   independently deployed owner runtimes.
2. Publish narrow owner ports and move consumers to explicit host bindings. Preserve
   deployed wire identities and eliminate duplicate authoritative data. Use the same
   owner port and workflow in the monolith and across process boundaries.
3. Establish the data, migration and transaction boundary, including attached
   values owned by donors and schemas/policies owned by their defining capability.
   Replace cross-owner SQL transactions only with verified equivalent operation
   guarantees or an explicit business consistency decision.
4. Verify the lightweight contract/client build, embedded execution and standalone
   profile for each migrated scope. Update its owner plan and the existing readiness
   board together. Deploy independently according to product and operational needs.

Product, Flex, Inventory and Taxonomy have existing shared-storage and host binding
work to reconcile. Media's bounded read profile offers a smaller packaging slice.
Complete provider contracts before converting their multi-owner orchestrators.

## 2.4 Active Embedded-First Foundation Plan (2026-H2)

### Current Execution Focus

The active platform priority is to make owner modules production-ready in the
modular monolith. FBA is applied now as boundary discipline, not as a mandate
to deploy modules remotely. Embedded execution remains the default while each
owner works toward verified embedded and independent execution.

This focus does not change the later stages in this document or authorize a
remote deployment. It makes their prerequisites real while improving the
current product: module ownership, tenant safety, operator behaviour, UI
parity, observable failure handling, and recovery all have value before any
process boundary exists.

### Scope

For each production-priority module, complete the following work in its own
implementation plan before treating a new technical extraction as a priority:

1. **Finish the owner path.** The module owns its domain rules, persistence,
   migrations, events, authorization decisions, and operational recovery. No
   host controller or neighbouring module becomes the owner of those rules.
2. **Ship its required product surfaces.** Keep the applicable native
   `#[server]`, GraphQL, REST, admin, storefront, and operator contracts in
   their documented parity state. A transport remains a thin adapter over the
   owner service or an existing real port.
3. **Harden real boundaries.** When a module has a genuine cross-module,
   host, CLI, or headless consumer, use the canonical `PortContext`,
   `PortCallPolicy`, and `PortError`; validate deadline and idempotency at the
   owner boundary; and prohibit direct foreign-table access on that path.
   Do not introduce a port merely to satisfy a template.
4. **Record executable evidence.** Verify the embedded owner path with
   targeted tests or a real smoke scenario. Source markers and static metadata
   can prevent drift, but they do not establish production readiness on their
   own.
5. **Keep the FBA record honest.** For an existing provider/consumer track,
   synchronize the module implementation plan, `rustok-module.toml` or
   module registry, evidence packet, and the central readiness board in the
   same change. Do not promote a status for work that has not executed.

### Foundation Improvements Allowed During This Focus

Foundation work is allowed only when it removes demonstrated repetition or
protects a current embedded production path. It must remain transport-neutral
and cannot introduce a second implementation of a domain workflow.

| Improvement | Current value | Entry condition | Completion evidence |
|---|---|---|---|
| Canonical FBA registry validation | Prevent malformed provider/consumer metadata and stale evidence links. | At least two registries require the same structural rule that is currently duplicated in verifier scripts. | One shared schema/validator plus module-specific semantic checks; existing module gates continue to pass. |
| Embedded port conformance harness | Run the same observable owner-port cases consistently across modules. | A second owner module needs the same real conformance cases as the first. | Targeted tests exercise the real embedded provider, tenant context, deadline, idempotency, and typed errors. |
| In-process tracing propagation | Keep correlation, causation, and trace context intact across module calls. | A current cross-module path lacks trace continuity or cannot be diagnosed from existing spans. | A smoke scenario demonstrates one trace across the caller and owner service without exposing sensitive data. |
| Shared policy helper | Remove repeated, identical enforcement of an already-canonical port policy. | The exact helper exists in two owners and cannot remain on `PortContext` itself. | Both owners use one helper and preserve the same rejection and error semantics in tests. |
| Error-mapping test utilities | Keep REST, GraphQL, native, and owner-port errors consistently classified. | Two adapters duplicate the same `PortError` assertion or mapping logic. | Real adapter tests prove the same public error contract; domain error ownership remains unchanged. |

The shared location follows ownership: stable transport-neutral contracts in
`crates/libs/rustok-api`, executable runtime helpers in
`crates/libs/rustok-runtime`, Axum boundary helpers in
`crates/libs/rustok-web`, and FBA metadata in `crates/libs/rustok-fba`.
Do not create a new foundation crate unless the responsibility cannot belong
to one of those existing owners.

### Explicitly Deferred

The following are not active work under the embedded-first focus:

- new `*-grpc` adapter crates, remote profile switching, or a general remote
  invocation pipeline;
- process, database, or storage separation for an owner module;
- shared remote retry, circuit-breaker, or load-shedding infrastructure;
- a dynamic provider-discovery mechanism that bypasses the selected
  distribution registry;
- introducing WebAssembly/WIT solely to make an embedded module appear more
  portable.

Existing transport and worker boundaries remain supported only within their
current owner scope. They are not a precedent to create a remote adapter for a
new module.

### Completion and Re-entry Gate

This execution focus remains active until the production-priority modules and
their documented embedded surfaces have current owner-path evidence. It is not
ended by the presence of ports, registries, or static verifier output alone.

Remote-profile work may resume only for a named module when all of the
following are true:

1. the module satisfies the Definition of Ready in section 10;
2. there is a production reason that cannot be met by the embedded profile;
3. an ADR names the owner, operational cost, failure model, rollout,
   rollback, and storage impact;
4. the module has a real embedded conformance baseline against which the new
   profile can be compared; and
5. the work is explicitly scheduled as a platform priority.

The [current evidence policy](../backend/module-backend-verification.md#fba-evidence)
permits static `boundary_ready` evidence. Re-entry requires executed
embedded cases in addition to any status recorded in the registry.

---

## 3) Stage A — Scope and evidence

### 3.1 Required record

Extend the [baseline matrix](#baseline-matrix) with links to the existing
owner records. For each operation record the following details.

| Record | Content |
| --- | --- |
| Boundary | Requirement, owner, consumers, published contract, private implementation, incoming and outgoing dependencies, version and profile. |
| Trace | Source path and revision, feature graph, actual binding, invocation, writes, migrations, event and job effects, UI and operator surfaces. |
| Risks | Foreign runtime dependencies, private data access, manual domain branches, shared transactions, security, consistency, recovery and unsupported external contributions. |
| Proof | Embedded, remote and third-party evidence separately, with executed commands, results, skips and evidence links. |
| Change | Specific gap, required change, prerequisite, responsible owner, acceptance test and withdrawal plan. |

Classify each finding as **verified for this scope**, **implemented but
unverified**, **partial**, **documented only**, **inconsistent** or
**not applicable** with a reason. These are review findings. Preserve
existing FBA/FFA status values. Do not start a separate audit ledger.

### 3.2 Stage A exit

Every requirement in scope has a traceable record, a disposition and a
measurable acceptance condition. Missing proof stays open. Identify each
manual platform edit an independent author would need. Defer broad moves
until ownership, dependency order and preserved guarantees are explicit.

---

## 4) Stage B — Basic FBA Contracts (Ports before transports)

## 4.1 Unified `PortContext`

Use [PortContext and PortCallPolicy](../../crates/libs/rustok-api/src/ports.rs)
at the trusted boundary. Record which dimensions the operation requires.
Validate tenant, authenticated actor or service, authorization and effective
locale. Check channel, correlation, causation, trace, deadline and write
idempotency where applicable. Preserve optionality in the actual type.
Prove cancellation and deadline enforcement in the adapter and provider.

## 4.2 Unified Error Model

A single set of domain errors (validation/not_found/conflict/forbidden/unavailable/timeout/invariant violation) + predictable mapping to REST/GraphQL/gRPC.

## 4.3 Port Layer

Name actual operations and callers, starting with the owner package. Reuse
its typed interface and exercise embedded behavior first. Publish a missing
operation only for a real consumer. Adapt the transport once qualified.

## 4.4 Data Ownership Policy

The data owner controls storage. Use an owner port, an explicitly published
read projection or a justified derived model. Preserve the [Index shared
snapshot contract](../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md)
where applicable. Never infer distributed consistency from a common type.

## 4.5 Stage B Exit Criteria

- All target ports defined in transport-agnostic form.
- `PortContext` and error model used in all new/updated port calls.
- New direct foreign-table accesses are not allowed.

---

## 5) Stage C — Events and Contract Testing

## 5.1 Event Vocabulary

Name the committed owner fact and its asynchronous consumer. Preserve
identity, tenant, aggregate, schema, causation, compatibility and
idempotency. Omit events for local work without a delivery obligation.

## 5.2 Delivery

Use the injected [Events writer](../architecture/event-flow-contract.md)
in the owner transaction. Exercise the selected profile and its recovery.
New `outbox` publications use `sys_events`. New `iggy` publications use the
PostgreSQL transactional journal without an Outbox source row.
`outbox_iggy` is retained for transition and drain. Verify consumer effects
separately from publication and never fall back silently.

## 5.3 Contract Tests

For each declared remote port/profile, the same observable operation cases run:

- against in-process impl;
- against remote adapter.

Business results and owner policy must agree for supported operations. Add explicit network
failure, timeout/uncertain-write, cancellation and recovery cases. An optional method with
no implementation is an unsupported capability, not conformance coverage. Historical
attestation and source-only checks do not certify the current revision.

## 5.4 Stage C Exit Criteria

- Each required effect has atomic capture and verified delivery under the claimed profile.
- Contract tests exist for all ports in the pilot scope.
- There are replay/idempotency/out-of-order scenarios in tests.

---

## 6) Stage D — Pilot 1 (async/read-boundary)

## 6.1 Candidates

- search/indexing;
- AI enrichment/recommendations.

## 6.2 Steps

1. Extract boundary into port and adapter (gRPC or async worker — depending on use-case nature).
2. Wire up embedded/remote switching via runtime config.
3. Move host/facade calls to the port.
4. Verify SLO: latency, error rate, throughput, retry behavior.

## 6.3 Exit Criteria

- Functional parity with embedded profile confirmed.
- Metrics and tracing stable for at least the agreed observation window.

---

## 7) Stage E — Pilot 2 (Inventory Reservation)

## 7.1 Steps

1. Introduce `reservation` model: idempotency key, TTL/expiration, status lifecycle.
2. Establish events: `InventoryReserved`, `InventoryReservationReleased`, `InventoryAdjusted`.
3. Implement `InventoryPort` remote server/client.
4. Embed compensations in the checkout saga (`release_reservation`).
5. Run load tests on peak checkout scenarios.

## 7.2 Exit Criteria

- Reservation commands are retry-safe.
- Compensations correctly handle controlled failures.
- Load profile does not degrade below agreed thresholds.

---

## 8) Stage F — Pilot 3 (Payment/Fulfillment/Product read/Pricing)

The historical sequence below describes candidate dependencies after a named remote
workstream is admitted. It does not schedule these owners ahead of section 2.4 or the
Media/Search proposal. External payment-provider APIs are also distinct from extracting
the RusTok Payment module itself:

1. `PaymentPort` and `FulfillmentPort` as remote adapters (external providers).
2. `ProductPort` read-side snapshots (`get_product_snapshot`, `list_publishable_catalog_page`).
3. `PricingPort` after product read contracts are stabilized.
4. `TaxPort` as an explicit support boundary (embedded/stateless remote/provider adapter — decided by ADR).

## 8.1 Exit Criteria

- No direct reading of product internals from pricing.
- Checkout orchestration works through ports with the same business results.
- Synchronous path and async post-processing are separated architecturally.

---

## 9) Stage G — Late Stages (Storage and Write Extraction)

Allowed storage modes:

1. shared DB + in-process;
2. controlled shared DB + remote process, with explicit owner access and schema coordination;
3. service-owned DB;
4. read-model replica/projection.

Rule: transition to service-owned storage only under an explicit approved ownership,
consistency, migration and recovery decision. The former shared SQL transaction cannot
cross RPC. Co-deploying atomic participants or adopting a new workflow requires a
documented decision; adding ports alone does not change atomicity. Existing shared-storage
read profiles must disclose that they are process extraction, not autonomous storage.

---

## 10) Unified Definition of Ready for Module Remote Migration

A named remote capability/profile can be admitted only when all applicable conditions
below are met. Whole-module deployment additionally requires a complete operation,
event/job, lifecycle/migration and public-surface inventory with resolved outgoing
dependencies and transaction boundaries:

1. Stable transport-agnostic port + contract tests (in-process/remote).
2. Full `PortContext` on all commands/queries.
3. Required Events contracts, atomic capture, delivery, replay and idempotency, or a documented absence of asynchronous effects.
4. No foreign-table access outside owner boundary.
5. Write methods have idempotency key and deadline semantics.
6. Health/readiness/metrics/tracing parity between profiles.
7. Separate ADR with reasons, risks, rollback and ownership impact.

---

## 11) Rollout

Use the [delivery order](#order-and-dependencies). Schedule a remote
increment only under the [re-entry gate](#completion-and-re-entry-gate).
A failed prerequisite blocks the dependent scope. Record the decision
and withdrawal procedure in the owning plan.

---

## 12) Document Change Management

- This document is the canonical FBA implementation plan.
- Changes to sequence/criteria are made only together with updating related ADRs.
- New "parallel FBA plans" are not created; extensions are added here.
