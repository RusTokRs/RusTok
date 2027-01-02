---
id: doc://docs/roadmaps/platform-delivery.md
doc_type: implementation_plan
status: active
owner: platform-architecture
language: markdown
---

# RusToK delivery roadmap

**Move every module to public contracts first. Then derive builds, verify
installation and recovery, and run the first store.** The functional MVP
ends with a paid order on the installed Digital Case release. The platform
MVP ends when an outside author can extend and operate a supported release.
Both milestones are open.

This plan sets cross-team priorities and acceptance criteria. The
[owner plans](../modules/implementation-plans-registry.md) keep task status,
commands and evidence. The [architecture decision](../../DECISIONS/2026-12-13-contract-first-fluid-architecture.md)
and [release checklist](../release/RELEASE_READINESS_CHECKLIST.md) still apply.

## Start here

### 1. Public contracts for every module

Use the [FBA inventory](../research/fluid-backend-architecture-unified-plan.md#public-contract-migration-by-module)
as the work list. Include Core, optional and unselected modules, Workflow
and Automation. For each incoming and outgoing operation, trace the caller
to the owner through its public port, event or supported API. Remove access
to foreign storage, internal services and implementation types. Keep private
operations local. Embedded calls can stay in process.

Start with the [open contract work](../research/fluid-backend-architecture-unified-plan.md#next-open-binding).
Use [isolated checks](../../xtask/docs/implementation-plan.md#isolated-module-checks)
and [consumer tests](../../crates/utils/rustok-test-utils/docs/implementation-plan.md#mounted-consumer-tests)
during migration. Check affected scaffold templates after the contract
passes. Record remaining paths even when the module already has a ports package.

**Ready for builds** when every owner has been reviewed, all existing
cross-module operations use verified public contracts, no private access
or unexplained implementation coupling remains, and each requirement has
an explicit owner. Complete both passes of the
[uniform public-contract standard and convergence gate](../research/fluid-backend-architecture-unified-plan.md#uniform-public-contract-standard-and-convergence):
first migrate and align guarantees, then repeat the entire in-scope owner
inventory with [CodeGraph and source cross-checks](../research/fluid-backend-architecture-unified-plan.md#mandatory-second-round-codegraph-inventory)
and repair newly discovered boundaries before bringing every applicable
published contract to the same final structure, naming, presentation and test
conventions.
Track [coverage by operation](../research/fluid-backend-architecture-unified-plan.md#how-to-measure-progress).
Independent deployment and new features have their own later checks.

#### API tests during contract migration

Use the [operation-level verification rules](../backend/module-backend-verification.md#api-parity-and-cross-transport-tests)
and [acceptance checklist](../verification/platform-api-surfaces-verification-plan.md#operation-acceptance).
The five steps below sequence API work within public contract migration.
Track execution at each linked owner. Release acceptance still requires
the installed checks in [stage 3](#3-install-disable-recover-and-replay).

**Baseline on 2027-01-02 at `98a557919e`.** The
[shared response tools and their first two consumers](../../crates/utils/rustok-test-utils/docs/implementation-plan.md#third-scoped-ci-run-the-shared-and-mounted-recipes-passed)
already had scoped evidence. Blog exercised REST and GraphQL separately.
[Digital Keys invoice replay](../../crates/modules/rustok-digital-key/docs/implementation-plan.md#invoice-api-tests)
is an HTTP example. The [selected remote Admin fixture](../../xtask/src/scaffold/matrix/selected_fba_admin_fixture.rs.in)
shares command IDs across GraphQL and native HTTP. Public REST comparisons
still need explicit operation mappings and execution evidence.

##### API delivery sequence

1. **Define the comparison.** The verification guide covers operation scope,
   transport differences, independent expectations, authority, replay and
   effects. Before writing a case, name its consumer and owner, identify the
   supported pair and explain asymmetric behavior. This specification step
   is documented. Each owner records execution for its own operations.
2. **Prove Blog first.** Start with the [Blog pilot](../../crates/modules/rustok-blog/docs/implementation-plan.md#rest-and-graphql-pilot).
   Use the real router and schema in process. Prove draft create, edit and
   read-back in both directions, then denials, replay and failure recovery.
   Keep PostgreSQL concurrency evidence separate. Move on when the cases
   pass independently and together, a deliberate mismatch fails, and the
   owner records the remaining host boundary.
3. **Test reuse.** Apply the Blog approach to the
   [Navigation channel decisions](../../crates/modules/rustok-navigation/docs/implementation-plan.md#public-menu-api-comparison)
   through a routed request and to the
   [Commerce cart context](../../crates/modules/rustok-commerce/docs/implementation-plan.md#storefront-cart-context-api-comparison)
   with observation after each write. Exercise both read-only and mutable
   cases. Keep the existing checks until replacement coverage is proven.
   Move only repeated technical behavior into
   [test utilities](../../crates/utils/rustok-test-utils/docs/README.md#mounted-consumer-recipe).
   Exit when the same comparison method works across all three without
   shared dependencies on their implementations.
   The three owner examples now have local execution evidence. The
   [reuse decision](../../crates/utils/rustok-test-utils/docs/implementation-plan.md#reuse-across-api-transports)
   retains the existing response helpers and owner-specific expectations.
4. **Generate and run cases.** The
   [scaffold and runner checks](../../xtask/docs/implementation-plan.md#operation-parity-in-generated-modules)
   passed on an isolated generated consumer. The runner selected exact
   cases and reported an intentional GraphQL response defect in JSON.
   The GraphQL-only consumer omitted REST dependencies and rejected
   unsupported pairs. Use the [affected-case selection](../../xtask/docs/implementation-plan.md#affected-case-ci-selection)
   when adapting CI.
5. **Roll out by operation.** Recompute candidates for each supported
   composition. Start with Pages repair and Commerce shipping, then group
   remaining work by owner risk. Retain exact commands, revisions,
   exceptions and unresolved checks in the corresponding owner plans.
   Close each group only after every required pair has current evidence
   for its declared profiles. Rerun changed bindings, contracts and
   generated consumers on subsequent changes.

##### Rollout inventory

At the baseline, 61 of 71 module manifests were selected in
[`modules.toml`](../../modules.toml). Twelve declared both
`provides.http.axum_router` and a GraphQL root. Use this snapshot to
choose the next case. Refresh it from manifests and actual composition
before claiming coverage.

| Group | Owners or exposing modules | First comparison to qualify |
| --- | --- | --- |
| Reference | Blog, Navigation, Commerce | Draft lifecycle, menu visibility, cart locale and channel. |
| Existing paired checks | Pages, Commerce | [Repair requests](../../crates/modules/rustok-pages/tests/explicit_artifact_repair_request_contract.rs), [shipping options](../../crates/modules/rustok-fulfillment/docs/shipping-option-read-transport-parity-capture.md) and [fulfillment lifecycle](../../crates/modules/rustok-fulfillment/docs/fulfillment-lifecycle-transport-parity-capture.md). Capture actual responses before closing the two delivery checks. |
| Sensitive state | Accounting, Workflow, Alloy | Authorized journal reads, execution visibility after a transition, script history and redacted denial. Accounting currently declares GraphQL queries only. |
| User content | Forum, Forms, Messenger | Per-user read state, submission state and message visibility for members and outsiders. |
| Public projections | Media, SEO | Metadata and list filters, language, channel visibility and safe lookup failures. |

Review the remaining manifests for **indirect** exposure such as Product or
Order operations through Commerce. Resolve the actual provider and consumer
before assigning a test. Automation's webhook does not imply a REST peer
for its management mutations. Check client documents for each supported
Leptos and Next.js surface, then verify the critical installed paths with
real authentication, current grants and routing. Track outstanding deployment
evidence separately from local operation results.

### 2. Derive and verify builds

Start from reviewed product choices and owner declarations. Automatically
expand mandatory dependencies and co-requisites, derive the role features
and bind optional providers only when selected. A contract import alone
cannot decide whether to install a provider. Reject contradictory inputs
before queueing a build and explain which operation requires each addition.

Compare preview, worker, Installer CLI, server, clients and migration sources
against the [same selection](../modules/module-presets-plan.md#module-interaction-review).
Require both inclusion and omission tests. Resolve the [known validation failures](../../xtask/docs/implementation-plan.md#restore-the-baseline)
and [Marketplace mismatch](../../crates/libs/rustok-manifest/docs/implementation-plan.md#profile-verification).
Use the [small Digital Keys combinations](../modules/module-presets-plan.md#digital-keys-build-cases)
to isolate each dependency before accepting the full project artifacts.

### 3. Install, disable, recover and replay

Use [admitted builds](../../crates/utils/rustok-installer/docs/implementation-plan.md#pilot-acceptance-order)
from one revision. Install on clean databases. Check the journal, tables,
active owners, APIs, clients and workers after restart. Withdraw one module
for one tenant, verify unrelated work and a second tenant, then restore and
retry with the original identities. Confirm [diagnostics](#diagnostics)
match observed behavior. Recover from an interrupted update and backup
before the [paid-order rehearsal](#functional-mvp).

Prepare the [platform backup and disaster recovery](../verification/PLATFORM_HARDENING_IMPLEMENTATION_PLAN.md#phase-3--production-readiness-and-enterprise-operations)
path independently while contracts converge. Begin with the existing
[archive utility's physical PostgreSQL + Local Storage checks](../../crates/utils/rustok-backup-archive/README.md#verification-boundary),
preview missing, present-but-default-disabled and additional module
declarations before restore using the archive composition passport, then
bind the data-only recovery point to actual module/data-owner identities,
versions and applied migration history, not the source build. Verify
coordinated capture and isolated restores of both current and earlier
recovery points on admitted compositions, including forward restore onto a
newer custom module superset with different build identity. Verify the
[explicit partial restore](../../DECISIONS/2026-12-26-explicit-partial-backup-restore.md)
exception for named missing optional owners with and without retained data;
require separate serving admission and preserve skipped owner data. Keep release
rollback and independent artifact retention separate.
Preserve the incumbent, require explicit cutover and reconcile later external
effects. Follow the [Core Backup boundary](../../DECISIONS/2026-12-26-core-backup-and-offline-restore.md):
keep the independently executable archive tool and shared library; add the
required Core Backup control plane and both operator clients after verifying
the offline workflow. Mandatory distribution registration and a bounded
independent control-schema health diagnostic are verified. The
[Backup owner plan](../../crates/modules/rustok-backup/docs/implementation-plan.md)
records targeted evidence for scheduled/manual capture, physical verified
archive publication and isolated restore, connected CLI and both Admin
catalog/schedule/manual actions. Both Admins use the existing RusTok grid/table
components. Both module review displays passed six targeted real Chromium
scenarios together with the catalog, schedule and manual actions.
The offline pre-import full/partial migration review and the signed
target/complete registered roster comparison passed targeted verification.
The canonical target inventory separates the shared Flex schema contributor
in Core from standalone runtime registration; signed linked Core and physical
isolated historical archive verification passed. See the owner plan for
exact CI revisions and outcomes. Changed Standard composition pre-import
diagnostic now uses the same canonical scope planner and signed target
review, retaining the original marker and deferring the target fresh-only
marker. The physical pre-import fixture and signed linked Core diagnostic
passed 54 targeted invocations in total; actual stock-to-stock capture
remains open. The source/target CLI can now export the exact linked
registry and migration inventory offline; the signed target review
recomputes its registry digest. The actual linked Core provider, real archive
reader and signed base target passed targeted verification (54 invocations
in total including recovery regressions). A local Standard source binder
now collects checked Git source fingerprints from the selected CLI and
Cargo dep-info, with no authenticated historical-build or restore authority.
The focused stock acceptance test is prepared for real Core capture,
isolated data/file import and linked Digital Case migration review; its
dedicated targeted CI has not yet run. See the owner plan for exact CI
evidence.
The independent recovery ledger now also requires one immutable Reviewed
operation per physical restored database incarnation, with explicit
non-destructive upgrade for older ledgers; targeted Roundtrip 52493096523 and Core 52493096131 passed 45 exact checks.
All checkpoint writes and exact retries now check the complete immutable
prefix, rejecting missing or contradictory Reviewed history without
repairing it. Roundtrip 52506794748 and Core 52506794905 passed all 45
exact targeted invocations; see the owner plan for the PostgreSQL evidence.
The exact independent recovery status lookup is source-wired for host Read
or Manage through GraphQL and the stock connected CLI; it exposes redacted
historical checkpoints without granting recovery or serving authority.
Roundtrip 52552774902/Core 52552774907 passed 45 exact targeted checks;
Admin 52552774900 passed six existing browser cases. The paired recovery
history UI view remains pending.
Current operator restore admission, retention execution, full recovery
verification and explicitly authorized cutover remain open. Do not wait for
broader e-commerce expansion or claim update rollback as data restoration.

The earlier [prepared CLI installs](../modules/module-presets-plan.md#first-end-to-end-scenario)
and [API pilot](../modules/module-presets-plan.md#84-digital-keys-and-accounting-in-one-table)
provide regression cases. Repeat them together on the resulting build.

## Functional MVP

Use the [two pilot manifests](../modules/module-presets-plan.md#current-pilot-and-digital-case)
for Core (14 registered owners) and Digital Case (19).
Run the embedded backend on PostgreSQL with transactional Outbox delivery.
Keep the existing Magento storefront and deploy Next.js Admin separately.
Use DigiSeller as a tenant-controlled adapter in Digital Case.

| In order | Required evidence on the release candidate |
| --- | --- |
| 1. Install | From documented host prerequisites and admitted artifacts, complete preflight, migration, bootstrap, administrator login, readiness and restart without editing sources or compiling Rust at the target. Compare selected and observed owners, tables, API and UI. Prove refusal of a mismatched bundle. |
| 2. Verify lifecycle | Disable and restore each optional integration independently. Exercise failed updates, rollback, restore and replay as described in [stage 3](#3-install-disable-recover-and-replay) before running the store. |
| 3. Operate | In external Admin verify login, roles, module switches, settings and localized failures. [Receive stock](../../crates/modules/rustok-digital-key/docs/implementation-plan.md#installed-operator-scenario), post the receipt, process a paid invoice, disclose only assigned units and post issue cost. Reconcile both journal entries and the audit. |
| 4. Rehearse cutover | Exercise [Magento delivery](../../DECISIONS/2026-12-09-digital-key-custody.md#failure-semantics) and [DigiSeller replay](../../crates/modules/rustok-digiseller-connector/docs/implementation-plan.md#local-work-phases) separately in staging. Cover duplicate and concurrent requests, interrupted delivery, empty stock, revoked access, disabled providers and two tenants. |
| 5. Reconcile | Repeat recovery with the staged order. Compare stock, receipts, disclosure history and balances before reopening traffic. Verify [diagnostics](#diagnostics) and record baseline performance. |
| 6. Launch | After rehearsal, run a controlled paid order on the approved deployment. Confirm one allocation per requested unit and one balanced posting per eligible nonzero movement. Confirm that zero-cost movements create no journal entry. Resolve discrepancies before expanding traffic. |

**Acceptance rule.** All required scenarios must pass. Any unresolved critical
defect, duplicate allocation or posting, unauthorized disclosure or tenant
leak blocks launch. Record revision, exact artifacts, configuration, results,
redacted references and unresolved failures in the responsible owner plan.
Rerun affected cases after fixes. A skipped or simulated check stays open.

Manual stock posting is the baseline. Enable automated posting only after
its scheduler and recovery checks. A stock issue establishes cost. Revenue,
refunds and settlement require separate verified financial facts. Keep the
[commercial expansion hypotheses](../research/digital-distribution-plan.md)
separate from technical acceptance.

### Diagnostics

- Follow one real refusal from [CLI](../../crates/utils/rustok-cli/docs/implementation-plan.md#operator-diagnostics)
  to the owner decision. Give the operator a redacted reason and safe action.
  Verify supported Admin actions in both clients. Record mounted client
  results separately from API checks and simulated browser responses.
- Trace an actual [Events delivery](../../crates/modules/rustok-events-module/docs/implementation-plan.md#delivery-diagnostics)
  from commit through acknowledgement or retry. Diagnose manual posting
  through its owner receipt and automatic posting through its job. Never
  infer a journal entry from event delivery. The Blog to Search example
  belongs in a separate fixture. Verify that an operator can diagnose
  failures without logging keys, customer data, credentials or payloads.
- Record workload, p50/p95/p99 latency, throughput, errors, CPU, memory and
  [SQL cost](../../crates/libs/rustok-telemetry/docs/implementation-plan.md#operation-measurements).
  Measure cold and warm runs before setting regression thresholds.

Keep owner reads local where possible. For required cross-owner reads
start with the [Direct Query Graph path](../../crates/modules/rustok-index/docs/implementation-plan.md#query-graph-delivery).
Qualify materialized Index reads per operation. Search owns ranked results
and its own projection. Index, Search and Iggy Connector remain Core.
The pilot requires neither an Iggy broker nor inter-module RPC. Use the
existing Cache owner and document any operation that needs Redis. Check
actual linked features separately from running services.

## Platform MVP

The authoring work can start during the pilot. Use the functional release
as the operational baseline before offering the platform to outside teams.

1. **Create and test.** Generate a localized record through the
   [native scaffold](../../xtask/docs/implementation-plan.md#module-authoring-sequence)
   and add business behavior. Prove registration, permissions, events,
   optional bindings and selected clients through real entry points. Compare
   manual corrections, clean and incremental test time and peak memory.
   Publish tested examples, generated reference docs and diagnostic steps.
2. **Extend from another repository.** Have an independent author implement
   one useful operation with only [published contracts](../modules/module-authoring.md#select-an-extension-profile).
   Exercise review, [installation through Admin](../modules/module-control-plane-consolidation-plan.md),
   update, disable,
   revocation, removal and data recovery. Native changes use reviewed builds.
   Prove each advertised native, [WASM SDK](../../crates/utils/rustok-module-sdk/docs/implementation-plan.md),
   external API or remote provider
   profile independently, including incompatible and unavailable providers.
3. **Qualify products.** Start with the existing [Content fixture](../architecture/distribution-profiles.md#content-build-input)
   and [preset catalog](../modules/module-presets-plan.md#2-initial-preset-catalog-owner-source-pending-verification).
   Exercise Website/CMS, Automation, Blog and Community before broader
   Commerce and Marketplace combinations. Publish only tested selections with install,
   business, upgrade and recovery evidence. Preserve custom selection.
4. **Prove independent use.** An outside developer follows the published
   [quickstart](../../crates/utils/rustok-cli/docs/implementation-plan.md#first-developer-scenario),
   builds, deploys and diagnoses a project without private
   platform access or supplier-specific host edits. Verify the
   [external evidence](../backend/module-backend-verification.md#external-contract-evidence)
   and release checklist for every advertised profile before public release.

## Work driven by measured need

| Trigger | Decision and evidence |
| --- | --- |
| Embedded execution misses an operational requirement | Follow the [FBA admission gate](../research/fluid-backend-architecture-unified-plan.md#completion-and-re-entry-gate). Compare the same authorized workload in embedded and approved dedicated, hybrid or distributed deployments. Vary Index, Redis and cache warmth separately. Include network calls, recovery and consistency alongside latency and resource use. |
| Repeated operational failures or backlogs | Inventory existing jobs, schedules, retry limits, failed work and replay first. Evaluate uniqueness, overlap prevention, rate limits and batches per consumer. Bound debounce latency for replaceable projections only. Preserve every financial and custody fact. Keep [Workflow and Automation](../../DECISIONS/2026-12-22-workflow-and-automation.md) on their existing plans. |
| Repeated developer work | Measure duplication in request context, validation, transactions, error mapping, pagination and test factories. Simplify shared APIs only after independent consumers demonstrate the same semantics. Check compilation and async type depth from a typical consumer. Keep SeaORM and explicit owner dependencies. |
| A release needs gradual rollout or partial maintenance | Prove a concrete operator case, draining, recovery and revocation first. A rollout flag can narrow eligible traffic only within current composition, settings and permissions. |
| Independent suppliers and sustained traffic | Expand the module marketplace and optimize supported topologies using observed demand and comparable benchmarks. The commerce Marketplace preset has separate acceptance. |
