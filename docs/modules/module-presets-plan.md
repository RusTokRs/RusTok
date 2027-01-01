---
id: doc://docs/modules/module-presets-plan.md
doc_type: implementation_plan
status: active
owner: platform-architecture
language: markdown
---
# Module Presets and Installation Plan

## Scope and checkpoint

- Decision: [Module presets and installation defaults](../../DECISIONS/2026-12-08-module-presets.md).
- Original planning baseline (2026-12-08) was `412b3ef775e7d8968d226ff42b8869f5532c54d6`.
- **Delivery order.** Finish [public contracts across all modules](../research/fluid-backend-architecture-unified-plan.md#public-contract-migration-by-module) first. Then [derive builds](../roadmaps/platform-delivery.md#2-derive-and-verify-builds) and verify installation and recovery before launch. Both manifests pass server feature selection and have [prepared CLI installation evidence](#first-end-to-end-scenario). Full preset acceptance remains open.
- **Pilot and next target.** Follow [Core and Digital Case](#current-pilot-and-digital-case): Core (14) and Digital Case (19). DigiSeller is a tenant-toggleable Digital Case adapter, not a third build.
- **Reducing modules and connectors.** Start with the [execution order](#83-execution-order). The target is zero separately installed first-party modules whose only job is to connect two owners. See the [AI Order worked example](#ai-order-worked-example) for the first source conversion. See also the [Blog, Product and Media conversions](#remaining-ai-pair-conversions).
- **Distribution follow-up.** Use the [owner-port migration queue](#89-distribution-owner-port-migration) to move cross-module rules and data access to their owners after the connector conversions.
- **Optional controls in owner editors.** Use the [UI integration acceptance](#810-optional-integrations-in-owner-editors) for AI actions, SEO fields and the Accounting example.
- [Current selector results](#native-selector-recheck) supersede the [initial review](#composition-review-on-2026-12-12) for feature selection. The ten MP stages remain the full acceptance record.

This is the separate feature plan for functional module sets, initial composition, optional infrastructure selection and demo content. It complements the [module control-plane plan](module-control-plane-consolidation-plan.md) and [installer owner plan](../../crates/utils/rustok-installer/docs/implementation-plan.md); it does not replace them, their lifecycle work, or any audit ledger. Track preset delivery here; owner plans link here rather than maintain competing checklists.

## Current pilot and Digital Case

[Digital Case](../../modules.digital-case.toml) includes the fourteen Core
owners (including Backup) plus Digital Keys, Accounting, Flex, Media and the
DigiSeller adapter (19 registered modules). Shared `rustok-storage` is host infrastructure,
not an extra module. Attachments that contain redeemable keys must stay
private and respect the owner's existing disclosure permissions.
Selecting Media does not by itself implement attachment workflows.

DigiSeller is enabled by default in this composition for the current project,
but callbacks require the authorized seller Service app and tenant binding.
An operator can disable and re-enable it for that tenant without rebuilding
Digital Case. Keep the standalone launcher available until paid order retry
and disclosure evidence have been verified across cutover. See the
[connector owner plan](../../crates/modules/rustok-digiseller-connector/docs/implementation-plan.md).

Online Store and Marketplace explicitly select the Customer owner as a
functional preset root. Commerce itself uses a host-selected Customer read
port; Customer is not a hard native dependency of Commerce. Custom
compositions may connect an independent provider instead.

The pilot runner uses [the browser smoke manifest](../../modules.browser-smoke.toml)
for Core server selection. Both servers omit embedded clients. Digital Case
selects external Next.js Admin, deployed separately. A Core server check
cannot establish which client was deployed. Keep the Distribution posting
adapter and the existing Magento storefront.

To link both native binaries without starting a database or touching an
installation, run from the checkout with Python 3.11+:

```sh
python scripts/verify/verify-digital-keys-pilot.py --build-only pilot-binaries
```

The destination must be new. Cargo features are resolved from the checked-in
manifests and the script reports each binary's digest. The native Windows CI
job links both `.exe` profiles with the MSVC toolchain and launches only their
offline identity probes. A Linux-to-Windows GNU cross-compiler failure does
not establish a native Windows outcome. The
disposable PostgreSQL acceptance pilot is separate and runs on Linux.

- **Feature selection:** verify Core and Digital Case with exact module and
  feature sets. Only Digital Case includes DigiSeller.
- **Host evidence:** the [PostgreSQL run at `352643e185`](#84-digital-keys-and-accounting-in-one-table)
  covered 13 and 18 owners, restart and independent Accounting, Flex and
  DigiSeller switches. Earlier 17-owner results predate Flex. Repeat with
  current migrations and settings before enabling automatic stock posting.

- [x] **Business flow through the API:** import synthetic keys, issue a unit and
  verify immutable Accounting posting on replay. The two-profile acceptance
  run covered this flow; it did not verify the external Admin browser or a
  paid order from the legacy DigiSeller deployment.
- [ ] **Operator UI:** run the [installed scenario](../../crates/modules/rustok-digital-key/docs/implementation-plan.md#installed-operator-scenario)
  in Digital Keys. Check both receipt and issue in the journal section
  of external Admin. Use synthetic stock before staging cutover.

### Digital Keys build cases

Use the same selector with temporary subsets of Digital Case. These are
test cases within the existing build path. Keep the checked-in project
manifest and tenant defaults unchanged. On `801062e685` the server
selector accepted every row with `settings.default_enabled` omitted.

| Added to Core | Total owners | Operation to prove after installation |
| --- | ---: | --- |
| None | 13 | Authentication and Outbox work without stock routes. |
| Digital Keys | 14 | Receive and allocate stock without a supplier adapter or journal. |
| Digital Keys and DigiSeller | 15 | Verify signed delivery and replay. Disable callbacks without stopping custody. |
| Digital Keys and Accounting | 15 | Post receipt and issue cost without supplier callbacks. |
| Digital Keys, DigiSeller and Accounting | 16 | Replay a paid order with a single allocation and one posting per eligible movement. |
| All five project additions | 18 | Add Flex annotations and Media availability. Exercise their withdrawal independently. |

The 15-owner supplier case and its 16-owner accounting extension isolate
the business flow. A selected feature list does not prove these smaller
cases can boot or serve the operations. Verify them before changing the
project defaults. Check any historical schema requirements independently.

### Next implementation gate: installer apply

Run the [composition checks](#module-interaction-review) before freezing
the two pilot candidates. The [signed CLI runs](#first-end-to-end-scenario) reached administrator
login on prepared Linux targets. The binary pilot separately exercises the
host APIs. Join these paths on one candidate using the
[installer acceptance order](../../crates/utils/rustok-installer/docs/implementation-plan.md#pilot-acceptance-order).
Compare both active catalogs and verify excluded domain tables and routes
after restart. Confirm Core auth and Outbox without a broker. In Digital
Case prove tenant enablement independently of registration.

Keep missing, disabled and configured deployment tests. Verify exact
preparation, refusal before target writes on failure and one healthy role
observation matching the admitted digest. Apply cannot invoke Cargo or
publish another bundle. Retain Content for release and recovery verification.
Expand product acceptance to the other presets after the two pilot installs.

## Module interaction review

After the [contract migration](../roadmaps/platform-delivery.md#1-public-contracts-for-every-module),
start MP-02, MP-03 and MP-05 here. Derive the transitive set from reviewed
roots, package dependencies and co-requisites. A port can be present with
its provider absent. Preserve that choice for optional bindings. Show any
required additions in preview and reject a conflicting exclusion. Verify
the approved set again in each role. Never silently repair an admitted
manifest or change tenant policy to make a build succeed. On 2026-12-23 at `801062e685` we traced
the selection and binding paths with CodeGraph and checked the manifests,
Cargo trees and release selector separately. The results below cover source
and dependency resolution. Installation and tenant tests remain open.

### Before accepting a pilot build

1. **Compare inputs before merging.** For the seven tracked manifests and a
   local override, compare each local package's mandatory dependencies to project
   `depends_on`. The sole discrepancy in that comparison was
   [Digital Case](../../modules.digital-case.toml). It omitted the
   [DigiSeller requirement](../../crates/modules/rustok-digiseller-connector/rustok-module.toml)
   on Digital Keys. The [validator](../../crates/libs/rustok-manifest/src/validation.rs)
   follows declared edges. Both [server](../../apps/server/Cargo.toml) and
   [Distribution](../../crates/modules/rustok-distribution/Cargo.toml)
   enable Digital Keys through DigiSeller. Digital Case now declares that
   mandatory edge, matching the owner. [Validate every profile](../../xtask/docs/implementation-plan.md#restore-the-baseline)
   before accepting the general package-metadata admission gate.
2. **Exercise valid and invalid selections.** All eight inputs passed
   server and Admin feature selection. On temporary Digital Case copies,
   remove `settings.default_enabled` and vary only the five optional entries
   over all 32 subsets. The [server selector](../../crates/libs/rustok-manifest/src/bin/rustok-release-composition.rs)
   accepted 24. All eight that included DigiSeller without Digital Keys
   failed late with `Native release features include modules absent from composition: digital_key`.
   The [focused selector CI](../../.github/workflows/digital-case-composition.yml)
   now checks all 32 subsets at the declared-graph gate and rejects a stock
   installer profile with the edge edited out. Host preview and queue
   checks remain open: explain the prerequisite before confirmation and
   reject an inconsistent reviewed target before enqueue or writes. Retain the
   independent [worker check](../../crates/workers/rustok-static-distribution-worker/src/job/native_plan.rs)
   against the admitted source and expanded features.
3. **Inspect the outputs.** Compare [resolved graphs](#reduced-server-cargo-dependency-inventory)
   per role, actual migration sources, clean database journals and relations,
   registered owners, REST and GraphQL operations, workers and [Admin assets](admin-parity.md#build-selection).
   Core includes [Digital Keys migrations](../../crates/utils/rustok-migrations/README.md#known-limitations--pending-implementation)
   in source even with no Digital Keys runtime feature. The [pilot check](../../scripts/verify/verify-digital-keys-pilot.py)
   allows that dependency and omits the corresponding table absence check.
   Verify the physical result before claiming isolation. Explain historical
   dependencies separately from new installs. Preserve existing journals.
4. **Exercise each binding.** On the installed candidate, record the selected
   provider and actual result under the current tenant, caller, channel,
   locale and settings. Repeat after withdrawal, restart and recovery. Check
   a second authorized tenant throughout. Distinguish a build omission, an
   unavailable provider and a denied operation in [diagnostics](../../crates/modules/rustok-modules/docs/implementation-plan.md#operation-diagnostics).

### Interaction cases in delivery order

| Consumer and provider | What must remain independent | Acceptance test |
| --- | --- | --- |
| DigiSeller → Digital Keys | The adapter requires custody. Custody works without the adapter. | Reject removal of a required owner while dependent. Withdraw the seller binding for one tenant. Verify callback refusal, independent stock operations and replay of the same paid order after recovery. |
| Digital Keys → Accounting | Custody owns stock. Accounting owns journal entries. | Disable posting, preserve the source document and recover one eligible posting. Exercise manual and worker replay, a terminal receipt conflict and zero cost in the [operator scenario](../../crates/modules/rustok-digital-key/docs/implementation-plan.md#installed-operator-scenario). |
| Digital Keys → Flex | Annotation editing is optional. Stock and disclosure policy stay with Digital Keys. | Disable while editing, reject stale writes, reload safely and recover the stored values after re-enable. Check both clients. |
| Automation → Workflow | Workflow runs without the tenant authoring module. | The `automation` preset selects Automation, Workflow, Flex and Media. Workflow remains selectable independently. See the [build selection](../../crates/modules/rustok-automation/docs/implementation-plan.md#build-selection). Prove an authorized template run and independent Workflow execution after withdrawal. |
| Blog and Community | Shared dependencies are selected once. A preset and an individual slug have different requirements. | With AI off and no overrides, package closure from Core adds 5 for Blog, 11 for Community and 12 for both (25 total). Compare preview, direct add and actual candidate. Reject unsupported additions before mutation. |
| Product, Inventory and Pricing | Inventory and Pricing depend on Product. Product declares them as [co-requisites](../../crates/modules/rustok-product/rustok-module.toml). Media is optional. | The selector accepted Core + Product + Taxonomy alone. [Host preview](../../apps/server/src/modules/manifest/dependency_preview.rs) expands the group to include Inventory, Pricing and Region. Verify incomplete deployment refusal and partial removal through each path. Without Media, reads work and image writes fail closed. |
| Commerce → Customer | Guest checkout remains available. A signed-in operation needs the selected Customer read port. | [Built-in discovery](../../apps/server/src/modules/manifest/validation.rs) adds Customer and merges dependency sets. Reconcile the [preview fixture](../../apps/server/src/modules/manifest/dependency_preview.rs) with the [Commerce contract](../../crates/modules/rustok-commerce/README.md). Refuse an unavailable signed-in lookup without falling back to guest. |

Use the first three rows for pilot acceptance. Repeat the same method for the
remaining rows before advertising the corresponding selections. Use
[owner plans](implementation-plans-registry.md) for test evidence and the
[Distribution queue](#migration-queue) for contract migrations. A successful
embedded binding covers only the operation and deployment exercised.

## Standalone Athanor build

Use the [dedicated Cargo manifest](../../crates/modules/rustok-ai-athanor/Cargo.toml)
for this tool. It is a separate build, outside the ten functional presets
and the platform manifests. [The operator guide](../../crates/modules/rustok-ai-athanor/README.md)
explains how to view an indexed project's graph locally. The
[decision](../../DECISIONS/2026-12-12-standalone-athanor-build.md) supersedes
the earlier default retrieval provider choice.

- [x] Keep upstream dependencies and a separate lock inside the tool. The
  platform workspace excludes the package. Ordinary AI has neutral retrieval
  contracts and no automatic project access. Only the standalone workspace
  can opt into its `rag` adapter.
- [x] Check the platform lock, dependencies and module manifests with
  `python3 scripts/architecture_dependency_guard.py`. Adding a tenant entry,
  optional dependency or automatic connector would violate isolation.
  Do not list the tool in the installer, discovery catalog, module manager,
  navigation, seeds or ordinary images.
- [x] Resolve normal and build dependencies offline with a registry cache
  and no Cargo Git checkout. The default server, Admin, Storefront,
  Distribution, AI server and the three pilot server selections resolve
  without the tool. No upstream packages remain in the platform lock.
- [x] Run the [dedicated tests](../../crates/modules/rustok-ai-athanor/docs/implementation-plan.md)
  independently. With local JSONL storage, the executable produced an
  interactive report from a synthetic indexed project, failed on a missing
  index and refused to replace existing output. A local graph is private to
  the project operator. There is no shared platform dashboard route.
- [x] Exercise the [connector-free read](#working-example-of-a-connector-free-read)
  in this build alone. With `rag`, the same executable produces a local
  AI context message from an indexed project. Without it, only the graph
  command is available. The [operator guide](../../crates/modules/rustok-ai-athanor/README.md#local-ai-context)
  describes the command, access assumptions and resource limits.

Isolation evidence on the working tree based on `fed529456d` (2026-12-12)
includes all 248 platform workspace members, seven manifests, eight
offline dependency selections and three architecture regression tests.
The separate lock contains the adapter and 27 upstream packages. The main
lock contains none of them. Use `python3 scripts/verify/test-standalone-build-isolation.py`
to exercise the negative fixtures. No platform deployment or SurrealDB
runtime was exercised in this check.

### Dependency isolation before the consolidated run

The migration audit lists schema-only packages and their direct Cargo parents
separately from the total package and manifest module counts. The pilot gate
also checks that the Core package graph is a strict subset of Digital Case.
A migration-only edge is not permission to delete schema: first
check reverse runtime dependencies, migration descriptors and actual SQL
references from the owners that remain. Keep the existing full historical
inventory and only choose a scoped plan for a compatible new installation.

The base inventory excludes Marketplace Seller, Listing, Allocation,
Commission, Balance and Payout, as well as MCP, Moderation, Navigation, Product
Relations and Workflow. Seller and Listing retain their original migrations.
Listing requires Seller at runtime, and Allocation requires Listing; the
scoped schema features preserve that closure. Retained pilot migrations
do not reference Seller or Listing tables. Forum and Groups use Moderation
contracts and register adapters; the host only materializes those adapters
with the Moderation owner selected. Groups stores decision provenance, not a
foreign key to the Moderation journal. The owner still uses its original four
migrations, including their historical ordering after Fulfillment. Comments
is also excluded from the pilot. Blog alone links its port, not its tables.
Server Comments enables its original schema for native providers and
Blog-to-Forum demotion. Embedded Admin enables the schema for its native
moderation reads. Pages is likewise excluded from the pilot. Its original
schema and release-safety metadata remain selected by Pages and the embedded
Leptos storefront, whose SSR route resolver reads page data directly. The
Pages admin UI uses the backend routes; no UI package was removed. SEO is
also scoped to its module and both embedded hosts, which use its native
services. The shared locale widening for `meta_translations` still runs
under Content even when SEO is omitted. Blog is also scoped: ordinary SEO,
Search and Forum do not require Blog. The Blog feature and Comments runtime
retain the original Blog migrations. The latter needs Blog-owned PostgreSQL
tables for its TCP delegation schedule and audit persistence, even without
Blog runtime. The original Blog dependency on Taxonomy is unchanged. AI
is also scoped: opt-in AI retains its six owner migrations together with
the three original platform AI entries, with their original ownership and
identifiers. Translation alone does not select AI storage; the AI
translation provider does. Forum retains its original Standard and Iggy
plans, including their migration safety descriptors and Content, Taxonomy,
Flex and Media integrations. The scoped plan without Forum omits only the
Forum donor branches of two shared field-definition/Flex migrations. The
user, product and order branches and the historical full plan are unchanged.
Content is excluded from both pilot hosts. Search previously depended on
Content tables even without its runtime. The distribution now passes
registry-derived Content and Product scopes to Search. Tenant rebuild,
event refresh, the Forum sweeper and Product channel repair skip absent
sources. Search compares its index with bounded owner pages, including
drafts, in one read-only snapshot. Metrics use distinct source tenant
pages from those same owners. An unavailable selected source is an error
for diagnostics and an unknown bootstrap count for metrics, not zero.
The Content runtime and SEO still select the original Content migrations,
including the platform step changing `nodes.status`. Both embedded hosts
keep the schema via SEO. Commerce/Inventory dependencies are unchanged.

The six historical checkout owners (Cart, Commerce, Fulfillment, Inventory,
Order and Payment) are absent from both pilots as one schema group, not a
new module. Commerce reservation triggers and Inventory's repair depend on
each other; Commerce also owns the historical Order Flex definitions. The
shared Flex cleanup omits that donor only when the entire checkout group is
absent. No numbered owner migration was moved or rewritten. Product retains
the group because native product search still joins inventory; Order, Payment,
Fulfillment, Moderation, marketplace allocation and both embedded hosts keep
the historical dependency closure. The Digital Case key and accounting
issuance path continues to use its own receipts and documents. The Commerce Marketplace Financial extension depends on the Allocation,
Commission and Balance migration IDs and links the Marketplace aggregate,
which also pulls Payout. Ordinary Commerce does not enable these edges.
Keep their schema in runtime dependency order (Seller, Listing, Allocation,
Commission, Balance, Payout) and retain all six in the historical full plan.
The Payout migration owns payout, item and receipt tables, with no reverse
reference from retained migrations. Product Relations owns its table and
points to Product; it is
not needed just to read a Product record, but the full Commerce runtime and
embedded Admin retain its schema. The existing Product SQLite migration
rebuilds and copies `product_bundle_items`, while Pricing requires the
Product variants. Therefore Product, Pricing and Product Bundles are
selected as one historical schema group for genuine catalog consumers:
checkout, Product Relations and Marketplace Listing. Both pilot plans
omit the group. The shared Flex migration skips the missing Product donor;
Index and Digital Keys keep their own stores. No numbered migration from
the catalog owners was moved or rewritten. Forms also stays out of both
pilots: only the selected Forms backend needs its submission schema.
The Page Builder intake capability follows `mod-forms`; reusable Leptos
form components do not select or require the Forms backend. Customer and
Region likewise stay out of the pilots. The checkout schema keeps Customer
for Fulfillment integrity, and the catalog schema keeps Region for Pricing
integrity. Selecting Customer or Region itself still includes its original
migrations. Profiles and Social Graph also stay out of the pilot. Auth
redacts profile data only when Profiles is compiled in, and Index has its
own journal; Social Graph owns its separate receipts and source state.
Profiles keeps its real dependency on Social Graph; Social Graph can be
selected without Profiles. Alloy no longer enters either pilot through the
shared migrator. Local Alloy selects all its original migrations. Taxonomy
is retained by catalog, Blog, Forum and Profiles schemas required by their
references to the taxonomy tables, but neither pilot selects those owners.
Media and Accounting select their schemas independently. Core selects neither;
Digital Case explicitly selects both. Digital Key posts through the published
Accounting port wired by Distribution. Media access is provided via its own
asset ports; neither migration owner depends on the other. The host and
embedded installer share the plan for the selected profile. The embedded Leptos storefront retains Navigation schema for its
existing menu surface. One bounded hash of the omitted owner slugs identifies
the selected plan in the journal instead of accumulating a marker per owner.
A separate installer CLI built with
`--no-default-features` selects the Core plan. Adding
`--features media-schema,accounting-schema` selects the Digital Case plan; its ordinary Cargo defaults
continue to use the historical plan. A fresh scoped journal binds its
identity before applying any owner schema. The host rejects the other
Standard composition without changing an existing journal.

Manifest membership is not evidence of compile-time isolation. The historical
migration inventory now selects schema-only features for Comments,
Moderation, SEO and Pages. The owner slug, migration identifiers, SQL, order and
dependency descriptors are preserved. Activated builds still select the
server feature for these owners. Both pilot profiles resolve only
their migration features, not their server features.

Modules and the standard installer now request only the Events Outbox
publisher when built on their own. The installer requests the journal
publisher only with its explicit prepared-journal option. The server still
explicitly links both transports; this is not evidence that the Core
executable is physically free of Iggy.

Do not resume the consolidated PostgreSQL run as evidence of isolation while
unselected domain runtimes remain in the dependency graph. Iggy Connector is
now a Core capability; its SDK can be linked without provisioning a broker.
Prove that the default Outbox deployment starts and restarts without a
broker, not that it contains no SDK. Several older owners (e.g. Product,
Pricing and Content) still expose migration history through runtime
packages. Preserve their upgrade history while splitting those boundaries.

### Why unselected Content, Pricing and Product compile

The inverse normal Cargo graph for Core (also reproduced in Digital Case) leads to the [shared migrator](../../crates/utils/rustok-migrations/Cargo.toml),
not to a preset or Events. Server startup depends on `rustok-migrations`
directly, and installer persistence enables its `composition` feature.
The [migration inventory](../../crates/utils/rustok-migrations/src/lib.rs)
takes domain module objects as migration sources even when those owners
aren't selected in the runtime manifest.

| Owner | Why Cargo compiles it |
| --- | --- |
| Content | Direct inventory source `ContentModule`. The dependency also builds unconditional Content services and rich-text code. |
| Pricing | Direct inventory source `PricingModule`. The dependency also builds Pricing services and the Product adapter. |
| Product | Historical inventory source `ProductModule` and inbound runtime edges. The refreshed 2026-12-23 [CodeGraph Product boundary audit](../../crates/modules/rustok-product/docs/implementation-plan.md#cross-owner-public-contract-inventory--2026-12-23-codegraph-audit) identified Commerce, Marketplace Listing, Product Bundles and Product Relations as direct native-owner runtime consumers on its original audit base. Listing, Bundles, Relations, Pricing and Inventory root runtime edges to Product are now removed; Commerce remains. Server, Distribution and schema composition are separate. |

Use owner-local `migrations` features and dedicated migration source types
as for Comments and Pages. The migration inventory and four remaining
native-owner runtime paths, not the two closed Pricing/Inventory links,
must be classified before expecting Product to go schema-only.
Keep the actual Product runtime contracts for selected domains. Product also
has two historical data migrations that call the catalog service's
`slugify`; share that exact normalization outside the service layer so the
backfills don't change their output. One also needs the Product tag entity.
Keep migration identities, descriptors, dependency order and schema behavior
unchanged. Do not solve Cargo isolation by deleting modules from the migration
inventory. Verify the inverse Cargo graph and migration inventory before
the single consolidated PostgreSQL run.

### Migration-only split checkpoint

Content, Pricing, Product and their inbound module dependencies now expose
the historical migration sources through owner-local `migrations` features.
The same boundary covers Accounting, Cart, Customer, Fulfillment,
Marketplace Seller, Navigation, Payment, Region, Social Graph, Taxonomy and
Workflow. Digital Case includes Accounting and its schema. The current
Core server graph excludes the Accounting package. Navigation's Starter driver is selected with
Navigation; built-in seeds omit it when unavailable and authored blueprints
fail before writes. The Content bridge is no longer an unconditional host
dependency.

Ordinary default builds retain MCP through the selected Alloy authoring
surface (`mod-alloy` enables `mcp-host`). Both pilot server graphs exclude MCP and Alloy. Verify the absence of
MCP HTTP and GraphQL surfaces, protocol authentication paths and artifact
capability registration against advertised readiness. The reduced server talks to the isolated Rhai worker without linking
the Rhai engine. The pilot checks that the engine stays out of both server
dependency graphs, including build dependencies.

Flex stays one owner. Historical migration consumers enable only
`migrations`; the host selects the shared `attached` capability used for
existing donor fields. Only `mod-flex` selects the standalone server,
generic Flex API surface and standalone service adapters. The pilot graph
allows exactly `attached,migrations` when Flex is not selected. None of
these checks replaces the consolidated PostgreSQL acceptance run.

### Reduced server Cargo dependency inventory

Run `python scripts/verify/verify-digital-keys-pilot.py --dependency-audit TARGET`
with `x86_64-unknown-linux-gnu` and `x86_64-pc-windows-msvc`. The JSON lists
resolved package versions and feature sets, including build dependencies but
excluding the separate node-agent and test graphs. The command exits nonzero
on forbidden edges, but still prints the inventory. Historical migration
membership is independent of enabling an optional module runtime.

Both target checks passed at `801062e685`. Counts include distinct package
versions on normal and build edges. Core was a strict subset in both runs.

| Target | Core | Digital Case | Added |
| --- | ---: | ---: | ---: |
| x86_64-unknown-linux-gnu | 673 | 762 | 89 |
| x86_64-pc-windows-msvc | 674 | 763 | 89 |

Core resolves Digital Keys with no features and Flex with `attached,migrations`.
Digital Case selects both server features and the Accounting and Media
schema features. On Linux the prepared CLI and server agree on migration
and Distribution features for each profile. Core CLI selects Flex migrations
alone. Both server profiles still link the Iggy SDK, Redis client, SQLite
driver and Wasmtime. Verify startup requirements independently.

| Dependency family | Current owner and isolation boundary |
| --- | --- |
| Rhai and AI/Alloy integration | Absent from both reduced server graphs. The remote Rhai transport stays, and AI selects its Alloy integration only with the server runtime. |
| AWS Secrets Manager/SSO, Azure Key Vault, GCP Secret Manager | Absent from both reduced server graphs. AI server selects the secret provider SDKs explicitly; the neutral registry and its local/remote resolvers still work without them. This is separate from S3 object storage. |
| Digital Key tabular formats | CSV and spreadsheet parsing are owned by Digital Key import. The schema contribution alone adds neither. |
| Media/image codecs | Media enables resize, AVIF, WebP and other image formats. They are exclusive to Digital Case in this comparison, not to Core. Removing Media from that preset would change the selected owners. |
| Index Leptos | The Index JSON routes now mount through Axum. The headless server graph excludes Leptos, while embedded and standalone Leptos hosts retain it. |
| Iggy SDK | Events `profile-control` still selects broker worker/publisher and the Outbox bridge although default delivery runs through Outbox. Keep the mandatory connector contract and put broker-specific runtime code behind the explicit broker selection. |
| Wasmtime/Cranelift | The host's artifact runtime registers an in-process component executor, independently of the preset's native modules. Separating this requires a reviewed execution/admission boundary, not pretending to support WASM without an executor. |
| SQLite | Workspace SeaORM and migration features enable it alongside PostgreSQL. Dev/test and compatibility paths still use it. Do not remove it globally to slim down the production server. |

On `ff86482939` plus the local Rhai cleanup, the graphs contained 840/924
package versions (Core/Digital Case) on Linux and 843/927 on Windows. After
isolating cloud secrets and AI/Alloy, the same counts are 793/877 and 794/878.
Before Flex was selected, the 84 Digital Case additions on each target are reachable through the four
selected owners. On Windows the feature-graph-only comparison resolves 808
packages for Core + Digital Key + Accounting, 809 with DigiSeller, and 878
with Media. Keep Media in Digital Case. An isolated `mod-media` comparison
on both targets shows 69 additions: the Media port crate without gRPC and 68
packages reachable from Media's image processing libraries. The other domain
modules and their feature sets are unchanged. The comparison is not runtime
evidence for a new preset.

Native package validation and the Cargo graph checks do not prove successful
linking or runtime acceptance. Verify those separately on the exact binaries.

### Headless Index transport boundary

The four `POST /api/fn/index/*` JSON endpoints (bootstrap, trigger-replay,
cancel-job and retry-job) now mount directly in the server's Axum router.
The standalone Leptos admin still relays the same contract to its configured
API origin. CSR uses the bootstrap endpoint for diagnostics and GraphQL for
commands. Embedded Leptos keeps the generic dispatcher and the registered
credential-route limits. The UI relay, embedded entry point and Axum
transport use shared wire types and Index-owned operations; admission,
tenant scope, permission checks and replay stop remain in force.

The reduced Cargo graphs exclude Leptos and all UI hosts on Linux and
Windows. Link and test the exact builds separately; the pilot checks the
authenticated Index snapshot and denies an anonymous request over HTTP.

### Events transport dependency map

CodeGraph caller and implementation edges were checked against source and
the normal Cargo feature graph. The current leak has three compile-time
roots in [the server manifest](../../apps/server/Cargo.toml): direct
`rustok-iggy` defaults, Events `profile-control → iggy-worker → iggy-publisher`,
and Outbox's `iggy` feature (also enabled by `profile-control`). The direct
Iggy Connector migration feature preserves schema; it is not sufficient to
explain the broker SDK. The pilot preflight reports all detected edges for
both pilot profiles before starting any server build.

| Boundary | Current paths | Separation |
| --- | --- | --- |
| Startup and shutdown | [app runtime](../../apps/server/src/services/app_runtime.rs) → [event transport factory](../../apps/server/src/services/event_transport_factory.rs); starts the native Iggy profile and the legacy relay; [app lifecycle](../../apps/server/src/services/app_lifecycle.rs) admits and supervises background work | Keep ordinary startup on Events + Outbox; open the Core connector only for an admitted broker profile. The host supplies lifecycle and storage, not broker implementation. |
| Profile changes and recovery | [delivery settings](../../apps/server/src/services/event_delivery_settings_service.rs) → Events retirement and [journal rebind](../../apps/server/src/services/journal_rebind_preflight.rs) | Keep the durable profile and integration state; use the connector for broker-specific operations. Never silently redirect an admitted Iggy route to Outbox. |
| Broker consumers and diagnostics | [Forum search](../../apps/server/src/services/forum_search_contract_consumer.rs), [Social Graph index](../../apps/server/src/services/social_graph_index_worker.rs), and [DLQ observer](../../apps/server/src/services/event_dlq_duplicate_alert_observer.rs) | Preserve owner handlers and evidence; start broker cursor drivers only for an admitted broker route. Keep SQL queue health separate from Iggy health. |
| Configuration and admin | [Iggy settings](../../apps/server/src/services/iggy_connector_settings_service.rs), connector control and GraphQL status | Expose neutral Events state in Core; broker settings and readiness are optional adapter operations. |

The dependency audit verifies both feature paths on Linux and Windows.
`profile-read,outbox-worker` and connector `migrations` resolve without the
broker SDK; full `profile-control` and connector `iggy,migrations` retain it.
The full Events adapter resolves 93 additional package versions on Linux and
98 on Windows compared with its isolated Outbox feature selection. These are
adapter-graph counts, not expected reductions in the complete server.
The disposable pilot verifies that a successful login commits exactly one
`user.logged_in` row to SQL Outbox without a broker.

To use this boundary in the server, separate runtime availability from
mandatory connector membership and preserve the stored configuration.
Do not select Outbox from the absence of a driver: deny startup of a database
pinned to an initialized unretired journal or an unsupported persisted
profile, and deny switching to a backend the binary cannot run. Keep the
full server's existing lazy broker startup and reverse-drain safety. Verify
both deployment modes before changing either stock composition.

The host startup now separates broker-only setup into
[`event_transport_factory/iggy.rs`](../../apps/server/src/services/event_transport_factory/iggy.rs).
The common factory owns listener startup, rollback and final registration
under the existing shutdown fence. A broker-backed profile is refused before
startup or a profile write unless the validated serving composition includes
the connector. A registry-only host also refuses a database-pinned streaming
writer without that module; it does not substitute Outbox. This is runtime
admission, not compile-time isolation. The host no longer independently enables either the Iggy default feature or
the Outbox Iggy bridge; Events profile control remains the owner of the
broker-backed startup path. Continue moving direct host broker consumers
behind the Events boundary. Business producers must use the Events
transactional writer, not a second bus or a direct broker connection.
Reverse cutover, external settings comparison, DLQ scanning and Social
Graph position diagnostics now use the admitted Events runtime rather
than looking up a second shared broker handle.

## 1. Accepted product rules

There are exactly two module kinds: Core (system) and Optional. A preset is a selection aid, not a third kind, a module, an installation edition, a dependency owner or a lifecycle entity.

The thirteen mandatory backend modules are `modules`, `auth`, `rbac`, `tenant`, `cache`, `channel`, `email`, `index`, `search`, `outbox`, `events`, `iggy_connector`, `translation`. Their presence and backend activation cannot be removed by any preset, custom selection, direct API, CLI or build plan. User-facing UI availability does not change module kind.

- **AI:** optional, preselected in every ordinary composition, including headless and CRM; explicitly deselectable/removable. The exact thirteen-core-only composition remains available when AI and all other optional selections are explicitly excluded. Include supported AI provider adapters without requiring a paid subscription, credentials, inference, or external network access to boot. Domain-specific AI bridges are selected only when AI, the consumer and all actual prerequisites are selected. Do not silently include unrelated domain modules to satisfy an optional bridge. Missing credentials show a configuration-required state; manual Translation works without AI. External inference and billing require explicit configuration, authorization, egress and budget policy.
- **Iggy Connector:** included in Core, not an optional preset choice. Default Events delivery uses Outbox, without shipping or starting a broker. Configure an external endpoint or separately provision a local broker before explicitly selecting Iggy delivery. Changes to an active Iggy delivery route require explicit deployment-wide transition and durable drain/reconciliation; no silent fallback or loss of accepted work. Respect the [Outbox/Iggy decision](../../DECISIONS/2026-12-03-separate-outbox-and-iggy-profiles.md).
- **Alloy:** optional infrastructure/authoring capability, individually selectable under advanced infrastructure, off by default. Do not automatically include it in Automation or AI. Preserve the neutral sandbox foundation and its security policy independently of Alloy; an absent Alloy runner must yield a typed unavailable capability for consumers that need it. Existing persisted scripts, jobs and artifact ownership require safe lifecycle handling. See [neutral sandbox](../../DECISIONS/2026-07-11-neutral-sandbox-foundation.md).
- **Pages and Page Builder:** optional and selected in Website/CMS, with Content, Media and other dependencies. A CRM or headless deployment need not include them.
- **Media:** optional shared asset owner, selected by every functional preset to provide a usable media library. It is not a mandatory kernel module. Selection is distinct from a hard owner dependency: asset-consuming domains retain their accepted owner-port and fail-closed/degraded semantics. Do not claim attachment support for a domain that has no implemented owner integration. Core-only selection and explicit custom exclusion remain possible subject to actual hard dependencies.
- No fixed number of optional modules or fixed edition. Multiple functional presets may be combined. Custom module selection remains available. No presets selected means the mandatory core plus explicitly selected/default AI and any manually selected extras; deselect AI to obtain exact core-only.
- Separate module installation/composition, backend activation, Admin UI visibility and public Storefront activation. Only show controls for supported surfaces; preserve mandatory backend operation and auth/recovery access. Turning a public surface off must enforce actual server-side route/data access policy, not just hide navigation; authorized admin APIs and background responsibilities remain governed by their own policy. A hidden admin surface is not an authorization grant or revocation.

## 2. Initial preset catalog (owner source, pending verification)

The following is a readable projection of the owner source in [presets.rs](../../crates/modules/rustok-modules/src/presets.rs), using existing manifest slugs. The implementation must resolve and verify the full closure from canonical package/catalog metadata; these rows are not a second dependency graph or evidence of product readiness. Localized labels and descriptions are projections. Each row is an independent checkbox.

| Stable preset ID | Display label | Requested root modules |
| --- | --- | --- |
| `website` | Website and CMS | `pages`, `page_builder`, `media`, `navigation`, `seo`, `forms`, `taxonomy` |
| `blog` | Blog | `blog`, `comments`, `media` |
| `commerce` | Online store | `commerce`, `brand`, `product_relations`, `product_bundles`, `media` |
| `marketplace` | Marketplace | `commerce`, `brand`, `product_relations`, `product_bundles`, `media`, `marketplace` |
| `community` | Forum and community | `forum`, `profiles`, `groups`, `reactions`, `notifications`, `comments`, `moderation`, `media` |
| `crm` | CRM | `party`, `customer`, `deal`, `tasks`, `calendar`, `media` |
| `communications` | Communications | `messenger`, `calls`, `newsletter`, `notifications`, `media` |
| `finance` | Finance | `billing`, `accounting`, `finance`, `media` |
| `automation` | Automation and low-code | `automation`, `workflow`, `flex`, `media` |
| `documents` | Documents and knowledge base | `docs`, `media` |

Default first-run functional checkbox: Website and CMS (editable; no forced storefront). AI is a separate default-on option. Alloy appears under Advanced infrastructure, default-off. Iggy Connector is not a choice in the build selector; it is part of Core. AI and Alloy are ordinary Optional modules, never a new category. Custom selection can select none, some or all compatible modules. If an actual mandatory dependency requires an advanced optional module, explain the conflict and request an explicit reviewed choice rather than quietly activating it or bypassing dependency rules.

The [catalog tests](../../crates/modules/rustok-modules/src/presets.rs) compare
dependencies in three variants against stock and count required modules in
five inputs. Extend both checks to the seven tracked profiles. Use package
contracts for owners outside stock. Verify [advertised operations](#interaction-cases-in-delivery-order)
separately from the selector result.

## 3. Shared selection and execution

One authoritative preset catalog in the existing Modules ownership boundary; expose a typed read/preview contract shared by installer and module management. Reuse `rustok-manifest` for composition validation and graph resolution, and the existing module catalog for actual module versions, required membership, supported native/artifact paths and dependencies. No duplicate graph or list per client. Existing `InstallProfile` remains technical deployment intent, `InstallTopology` remains role/surface placement, and `SeedProfile` remains seed policy. Preset selection is separate functional intent.

Resolve the union of required roots, selected preset roots, optional defaults and manual additions; apply explicit exclusions only when valid. Recursively resolve all required dependencies, deduplicate, choose compatible reviewed versions, detect cycles, unknowns, conflicts and unavailable build paths. A required dependency cannot be excluded. Show why each module is selected and which preset or dependency requires it. Disabled optional modules with active consumers must be blocked or transitioned through the existing reviewed dependency workflow.

Preview must be side-effect free. Confirmation binds the catalog/manifest revision, exact resolved composition, exclusions, version pins, surface choices and applicable seed intent. Revalidate under existing owner admission and conflict fences before execution. Stale previews require recalculation; no client-supplied list is authority. Use the existing manifest candidate, build/admission, immutable bundle and desired/observed rollout, install session, receipt and recovery paths. Do not create a second release manager. A selection of modules not compiled in the current artifact needs a compatible admitted bundle or explicit build/preparation step before claiming installation; no fake install success. Physical removal is distinct from disabling or hiding UI and follows existing retention, rollback and data policy.

## 4. First-run and post-install UX

First-run flow: choose technical topology and instance root through the existing installer, select any combination of functional sets, review AI and Advanced infrastructure, choose available admin/storefront surfaces, optionally select demo data, preview final modules/dependencies and warnings, confirm the exact build/install plan, then display real progress/receipts and recovery status. A headless profile need not mount a public site. No external Next.js host is provisioned implicitly; use the existing external/manual Next deployment contract. Provide parity for module-set selection through applicable repository-owned Leptos and Next.js admin clients and the CLI/HTTP contract; distinguish setup-wizard hosting from external Next administration.

After installation, the module manager exposes installed modules, catalog and presets. Selecting another set creates an additive reviewed operation; already installed compatible modules are reused. The status of a set is derived from its current required closure (available, partial, installed/active, blocked as appropriate), never a new installed-preset authority. Deselecting a set is not a destructive uninstall action; users may separately remove eligible optional modules with a dependency and data-retention preview. A removed optional module is not reinstalled on restart just because it was in an original preset.

## 5. Demo data

Offer an independent opt-in for demo content, preselected only in an explicitly demo/local-friendly setup, off for production. Selecting a preset does not silently insert examples into an existing tenant. Seed only enabled/installed modules whose owners provide supported seed contracts. Example Website/CMS home/about/contact and editable builder content; Blog articles; Commerce example products; Community sample categories/topics; CRM synthetic contacts/deals. No real personal data, external mail, paid inference, real payments, live broker activation or irreversible workflow effects.

Use the existing installer seed ports, owner-local services, stable synthetic identifiers and durable tenant-scoped receipts. Retries must not duplicate records or restore deliberately removed examples. Explicit cleanup previews only demo-owned records, preserves user-created and user-modified data and referenced records, honors tenant scope/RBAC/retention, and reports blocked or partial cleanup. Do not truncate a table or infer ownership from a name prefix. Record seed/cleanup outcomes and recovery in existing owner workflow; no parallel installer state machine.

## 6. Delivery stages and acceptance gates

Prioritize [Core and Digital Case](#current-pilot-and-digital-case) within
the [open preset work](#7-existing-blockers-to-carry-forward). Dated
checkpoints below describe the state at the time of each change.

- [ ] **MP-01 — Preset catalog and module taxonomy.** Canonical typed preset roots, defaults and advanced choices, stable IDs, catalog validation and owner review. Keep AI Optional and Iggy Connector Core without treating a runtime packaging mode as a third category. Audit Alloy and bridge metadata and document current-vs-target limitations. Confirm all 14 core modules are present in required compositions. Gate: catalog fixtures, unknown/duplicate root rejection, exact defaults and no hardcoded UI graph.
- [ ] **MP-02 — Complete dependency closure and preview.** Resolve from catalog and manifests, include all mandatory roots, deduplicate, enforce explicit exclusions, detect cycles/missing dependencies/conflicts and provide reasons. Reuse existing native/artifact dependency preview. Gate: empty/core-only, default AI, Website+Blog+Community overlap, Commerce+Marketplace overlap, exclusion and version-conflict cases; no writes on preview.
- [ ] **MP-03 — Core protection and optional lifecycle.** Enforce required membership and backend activation in native/GraphQL/CLI/installer and both admin surfaces. Complete AI optional build and lifecycle, conditional provider/domain bridges, and safe AI job admission/drain/cancellation/settlement. Complete Iggy opt-in and safe route protection, Alloy opt-in and sandbox-independent execution. Check hidden hard dependencies (including Social Graph and Flex) without declaring extra core. Gate: bypass tests, no mandatory AI, Alloy or Iggy broker dependency, safe disable/re-enable/uninstall, no lost accepted work or accidental provider egress.
- [ ] **MP-04 — Installation composition and immutable preview binding.** Add functional selection to existing installer contracts and CLI/HTTP preview, bind exact reviewed graph and selected surfaces. Preserve backward compatibility only through an explicit owner-approved cutover. Gate: stale revision, tampered inputs, concurrent mutations, retries and deterministic plan/receipt evidence.
- [ ] **MP-05 — Actual native/distribution composition.** Generate candidate manifest and feature/UI selection from reviewed closure, use existing build/admission and desired/observed deployment flow; prove absent optional modules are not compiled/registered/mounted where applicable. Do not claim physical schema deletion for globally composed migrations. Gate: exact 14-core build; default AI-only addition; Website with builder; headless CRM; optional Iggy broker and Alloy; matching registry, migration and admitted role artifacts. Resolve existing installer rollout blockers; unavailable build/deploy paths must fail closed.
- [ ] **MP-06 — First-run Leptos wizard.** Multi-select presets, editable defaults, advanced infrastructure, individual override, dependency explanation, surface choices, demo opt-in and real install status/recovery. Gate: localized accessible keyboard controls, empty selection, preview confirmation, rejected requests and resume/status behavior.
- [ ] **MP-07 — Next.js and CLI/HTTP parity.** Share the same catalog/preview/confirmation semantics, enforce setup/auth boundaries, and support applicable external Next client selection without auto-provisioning Next. Gate: contract fixtures and mounted client/CLI tests for the same selected composition and error states.
- [ ] **MP-08 — Post-install preset management.** Both admin module-management clients expose presets and derived statuses; install selected missing closure with one reviewed operation. Never remove shared modules implicitly. Gate: overlapping sets, partial installation, retry, stale preview, existing data preservation and rollback through owner flow.
- [ ] **MP-09 — Surface activation and visibility.** Separate backend, administrative surface and storefront policy, scoped to supported deployment/tenant/channel/surface authority. Hide unsupported controls. Block public route/API/cache/search exposure when required; preserve authorized management, auth recovery and durable jobs. Gate: Leptos/Next, direct requests, stale cached route, unauthorized changes, headless behavior, core backend unaffected.
- [ ] **MP-10 — Demo data and end-to-end acceptance.** Owner demo providers, deterministic tenant receipts, opt-in and cleanup with user-data protection. Gate: repeat install without duplicates, deletion not resurrected, multi-tenant isolation, no external side effects; complete fresh website, headless CRM, add-preset, disable/uninstall, failed-build recovery and exact core-only scenarios. Document operations and remaining owner blockers; do not mark done until required runtime evidence is retained.

## MP-01 source checkpoint (2026-12-08)

- Reviewed base: `9095927086221a1d6c86281318a59b46f48972e0`. Added owner-owned `module_preset_catalog` in `rustok-modules/src/presets.rs`: ten typed preset identifiers/root lists, Website default, AI separate default-on, Iggy/Alloy independent default-off. No runtime default or existing installation changed.
- Added catalog validation for unknown and duplicate module facts, empty/duplicate roots, duplicate preset IDs/options, mandatory roots and independent-option leakage. Overlap between separate sets is intentional. Authored regression tests for exact defaults, root package slug checks, exact twelve mandatory entries in all four shipped manifests and rejection paths. Tests and compilation not run; owner review remains pending.
- All preset roots and independent choices exist in the root manifest and have package manifests in the reviewed tree. The server's `builtin_module_catalog` is incomplete independently of active composition (for example it lacks AI, Iggy Connector, Alloy, Navigation and several CRM/Marketplace roots); the host's current catalog merges it with installed composition, so removing such modules can hide them. Complete selectable catalog and real package/version/availability resolution are required before MP-02 preview can be exposed. Do not equate root manifest membership with guaranteed installability.
- `rustok-ai/server` directly enables Alloy, Media and Order dependencies plus domain adapters, while the AI package manifest declares no mandatory domain dependencies. Distribution AI/Translation is separately feature-gated. Keep these current dependencies visible as MP-03/MP-05 blockers; they cannot be satisfied by silently adding unrelated modules to every AI selection. AI and Iggy still use Core runtime protection while optional in the manifest; do not flip that protection before scoped lifecycle is safe. Alloy package is verified and capability-only; the neutral sandbox must remain independent.
- Social Graph remains unconditionally registered and Flex an unconditional distribution dependency. These are existing core-only build blockers, not new required modules. No new Cargo dependency, transport, database schema, worker or lifecycle authority was introduced.

## MP-01 inventory checkpoint (2026-12-08)

- Reviewed base: `3e92249aba4d63c67f607177ada09693a63104cd`. Extended the existing server first-party catalog from 27 to 65 shipped entries (38 previously missing), including all twelve mandatory modules, all functional preset roots and independently selectable AI/Iggy/Alloy. Catalog discovery no longer depends on those entries being present in the active manifest. This is the existing catalog boundary, not a second registry; new entries defer dependency/version/UI facts to their owner package manifests.
- Added source regressions for catalog coverage and crate/path/runtime/required agreement with the shipped full manifest, preset validation against the independent catalog, and discovery from a reduced core-only composition with materialized package contracts. No active composition, default enablement, feature list or lifecycle policy changed. Compilation/tests and owner review remain pending.
- Product declares Inventory and Pricing as deployment co-requisites, not ordinary dependency edges. MP-02 must incorporate the existing co-requisite admission policy without creating reverse dependency cycles or silently adding advanced optional choices. Exact versions, availability, multi-root closure/exclusion reasons and stale confirmation are still open; native candidate support is not implied by listing a module.
- The previous inventory gap is source-addressed, not verified. AI adapter isolation and safe AI/Iggy lifecycle, unconditional Social Graph/Flex dependencies, full native candidate coverage and installer rollout remain unchanged.

## Preset dependency coverage checkpoint (2026-12-08)

- Reviewed base: `baac418de2a83d938612e5e514b69879f2b6f070`. Media is an explicit root of all ten functional sets, and Marketplace now includes the entire Online Store root selection plus its marketplace umbrella. This does not turn Media into Core or invent mandatory package edges; actual hard dependencies are still resolved by package manifests.
- The declared Commerce closure includes Commerce, Cart, Customer, Product, Region, Pricing, Inventory, Order, Payment, Fulfillment, Taxonomy, Brand, Product Relations, Product Bundles and Media (15 optional modules); Marketplace adds Marketplace, Seller, Listing, Allocation, Commission, Balance, Payout and Accounting (23 optional modules in total). These are declared-graph counts, excluding Core, default AI and unresolved composition gaps. Authored a regression through the existing native dependency selection and topology/co-requisite validators for both sets; not executed. Product's Inventory/Pricing co-requisites must also be resolved for arbitrary custom selections without reverse ordinary edges.
- **Tax is an explicit unresolved commerce composition gap.** `rustok-tax` declares optional `TaxModule` and a package manifest, owns the TaxCalculationPort, and is already linked by Cart (alongside Region and Fulfillment). It is not in the shipped manifest, built-in catalog or distribution registry. Do not treat it as absent tax functionality, nor present it as an independently installable module. Before MP-02/MP-05 commerce acceptance, reconcile the Tax owner and Cart dependency contract, native feature/registry/catalog/manifest membership and embedded provider lifecycle; verify that disabling/removing Tax cannot break or bypass accepted Cart/checkout tax obligations. Review Cart's native Region and Fulfillment edges separately against actual owner contracts. These were the counts before the native Tax checkpoint below; the source gap has since been addressed, with runtime/upgrade verification still pending.
- **Inventory beyond the shipped composition:** repository tree contains 67 top-level module package manifests versus 65 in `modules.toml`; the two additional entries are Tax and Security. Security has a package contract and a distribution feature, but no normal server feature or shipped manifest membership. Review admission separately; keep Optional and do not silently add it to Core or a functional preset. Support/port crates, provider adapters and sandbox foundations must also be accounted for as technical capabilities, not automatically registered as tenant modules.
- Media audit evidence: Forum and Profiles already declare hard Media dependencies; Product explicitly permits catalog-only operation without Media but fails closed on new image writes, and Brand validates public Media assets for new logo assignments. Blog's package has no mandatory Media edge; Content provides richtext helpers. Pages and Page Builder already use the selected CMS capability composition. Docs references Media entities as an integration. CRM, communications, finance and automation now include the Media library as product selection, not evidence that each owner supports attachments. Verify authoring/upload/reference/retention/public delivery and missing-provider behavior on each actual consumer, including Blog and Forum, Product/Brand/Commerce, Pages/Builder, Profiles, Docs and other implemented attachment consumers. Keep one Media owner; no duplicate uploads, foreign-tenant asset access or direct owner table reads. Do not add a blanket dependency to every module storing data.
- Next dependency gate: derive an inventory reconciliation from actual package entrypoints, root manifest/catalog, Cargo feature graph and runtime registry, explicitly reporting every gap, conditional adapter and unsupported native candidate rather than relying on a handwritten module count. Resolve multi-root graph, co-requisites, version/conflict/exclusion and build availability before exposing an installable preview. Keep this gate in MP-02/MP-03/MP-05; no new module manager or parallel dependency graph.

## Native Tax and Cart dependency checkpoint (2026-12-08)

- Reviewed base: `f87451f016f9f36fd5d112f0a7550102103a9109`. Added Tax to the shipped full/example/runtime-local manifests, server's first-party inventory, server and distribution feature graph, distribution registry, and default commerce activation. The browser-smoke manifest contains no Cart and is unchanged. Current source inventory is 66 of 67 root package manifests; Security remains outside the default composition.
- Cart now declares the same ordinary native dependency edges in its package and runtime descriptor: Tax, Region and Fulfillment. Tax supplies the actual calculation port; Region supplies the transaction-local tax-policy read; Fulfillment supplies shipping option reads and Cart's explicit migration prerequisite. This describes the current native composition, not a new rule requiring physical shipment or region on every cart. The three providers remain Optional, and cannot be removed from a candidate that still depends on them.
- The existing built-in install default now includes Tax and Region so standalone Cart selection adds its three prerequisites to the candidate defaults. Regression sources cover Cart-only installation and removal rejection, Commerce/Marketplace graph coverage including Tax, and distribution feature/registry presence or absence. Declared Commerce closure now includes 16 optional modules; Marketplace includes 24, excluding the 12 core modules, separately selected AI and unresolved composition gaps. No tax algorithm, shipping behavior or new schema is introduced.
- **Upgrade blocker:** active composition snapshots or external custom manifests created before this change may lack Tax and will require reviewed composition/release adoption before starting the new registry. No active tenant or deployment state was mutated. Verify existing Cart-enabled tenants inherit/activate Tax and dependency policy blocks removal/disable while Cart remains active, including direct ingress paths. Native build candidate support still has the broader MP-05 limitations. Source-only changes are not proof of safe deployment or lifecycle transition.
- Security remains outside the standard composition. It declares an Optional module with Outbox dependency and a distribution feature, but its runtime permission declaration is still an empty placeholder and its event-listener registration is a stub. Complete the Security owner contract and independently review native server/UI wiring before exposing it as an installable feature. Do not equate it with the Core Auth/RBAC protection.

## Native distribution dependency checkpoint (2026-12-08)

- Reviewed base: `481251ebc2a0f496ab092450cf7dceb30c010ef5`. Social Graph no longer has unconditional registration/direct dependency in Distribution. The optional `mod-social_graph` feature is selected by Profiles and the matching server feature, retaining its Index integration; absent selection no longer adds a Social Graph registry entry. Flex's direct Distribution dependency is now optional under `mod-flex`; Docs still selects Flex. These do not prove physical dependency isolation of every consuming host.
- Forum's Distribution feature now selects its declared Media dependency instead of forcing Page Builder. Forum's owner manifest and descriptor require Content, Events, Media and Taxonomy; the builder consumer declares explicit fallback/degraded profiles rather than a hard provider edge. Pages still selects Page Builder. Blog's Media default remains the functional preset root, not an invented mandatory owner dependency.
- Reconciled 19 example-profile and 11 runtime-local manifest entries with the current owner package dependency declarations, including Events versus legacy Outbox edges, Pages/Taxonomy and Forms/Newsletter. Browser-smoke already matches the mandatory core entries. Retained each profile's membership, settings and build surfaces. Added a shared-profile drift regression and feature-specific registry tests for Profiles, Forum and Docs. Source checks only; execution is pending.
- Physical isolation remains open: the server directly links Flex, and Forum's Cargo dependencies include Flex, Profiles, Moderation, Notifications and Reactions despite its smaller declared mandatory graph. These may be hard native owner dependencies, selected adapters or explicitly degraded optional capabilities. Trace their real call/authorization and migration boundaries before changing owner edges; do not make all linked crates mandatory indiscriminately. AI still links optional domain owners. Build candidate feature derivation and full minimal-server verification remain MP-03/MP-05 blockers. Historical references above to unconditional Social Graph registration and direct Distribution Flex linkage describe the pre-fix state.

## Native co-requisite selection checkpoint (2026-12-08)

- Reviewed base: `0042940ac9e150a43269d334662ae051240ad2a9`. The existing native install dependency preview and candidate assembly now expand newly selected packages' deployment co-requisites through the same package metadata reader used by deployment admission. Ordinary dependencies still use the existing cycle-checked traversal; co-requisites are separate membership roots, not dependency or migration-order edges. Standalone Product and transitive Product selection through Product Relations now include missing Inventory, Pricing and their ordinary prerequisites without introducing a Product/Inventory cycle.
- Existing installed packages and their version/default selections are retained. The existing final candidate validation still checks ordinary dependencies, deployment co-requisite versions and available native build features; this change does not add a build path, authorize activation or modify the active composition. Authored source regressions for Product and Product Relations on core membership, preview purity, required additions, preserved dependency direction and absence of independent optional infrastructure. Compilation and test execution are pending.
- MP-02 remains open: shared multi-preset/custom selection, explicit exclusions, per-module reasons, exact reviewed version and availability facts, advanced option opt-in conflicts and revision binding are not delivered by this slice. No acceptance gate is closed.

## MP-02 first-party initial selection preview checkpoint (2026-12-08)

- Reviewed base: `4fce98f59fb9dcfc76fa6f01cc6235d1ccba4824`. Added Modules-owned explicit selection intent, editable initial defaults, deduplicated mandatory/preset/manual roots with typed reasons, and post-resolution exclusion/advanced opt-in policy. Excluding an optional preset root is allowed only if the final required graph does not reintroduce it; Core exclusions, unknown selections and contradictory explicit choices fail closed. No default is reapplied on resolution.
- The host's read-only initial preview reuses the native install traversal for multiple roots, ordinary dependencies and deployment co-requisites. It records direct dependency/co-requisite reasons alongside root reasons, reads local package versions, validates the selected topology and exposes current native feature-preflight errors separately. It never uses the active installed set as a fresh composition authority, and its temporary full-selection default list is not an activation command.
- Authored regressions for overlapping Website/Blog/Community roots, mandatory and advanced policy, default AI, exact core-only, Commerce/Marketplace combined closure, exclusion and preview purity. Compilation/tests and owner review are pending. This is a first-party local-package source API, not an installer or client integration, artifact catalog solve, explicit version pin workflow, admitted build or revision-bound confirmation. Post-install additive selection, complete native availability, external artifact resolution, revision binding and cross-surface transport remain open. No acceptance gate is closed.

## MP-02 local preview review identity checkpoint (2026-12-08)

- Reviewed base: `392ca8551660c85fb0aa7425c1a384c6abeae4e7`. Explicit exact version pins constrain selected local package versions (including dependencies); invalid semver, absent selection and mismatches are rejected, without relabeling a package or making pins into roots. The native preview verifies that every selected package has a parseable version and compares the reloaded version/dependency edges against the traversal result.
- The local review hash uses the existing canonical JSON SHA-256 contract and includes preset policy, first-party inventory, explicit intent/exclusions/pins, selected manifest and materialized package facts, co-requisite requirements, direct reasons, build topology/derived execution plan and the preflight outcome. Read-only recheck recomputes the preview and rejects a stale or tampered hash. A match does not bypass a build blocker or authorize installation.
- Regression sources cover valid/invalid/unselected/mismatched pins, repeatable hashes, changed build profile, changed pin intent with identical membership and stale/empty hashes. Tests and compilation are pending. The local review is not a durable catalog revision, an authenticated confirmation, a filesystem snapshot or an admitted source/distribution digest; unselected release versions, source bytes, role artifact admission, seed intent and owner admission fencing remain open in MP-02/MP-04/MP-05. No runtime execution or acceptance gate is claimed.

## MP-08 additive native preset preview checkpoint (2026-12-08)

- Reviewed base: `e5151056a1b011ad09955e52d8083c689d2b4a93`. Initial and additive preview share the selection and traversal. Additive review preserves exact installed entries, topology and default enablement, identifies retained/new membership and resolved local versions, rejects missing/unprotected Core, installed exclusions and retained version drift, and does not require re-opt-in for retained advanced options.
- Selected installed roots and their reached dependencies now participate in co-requisite expansion; partially installed Product can select Inventory, Pricing and Region without replacing Product. Full deployment co-requisite checks remain separate from actual defaults; unrelated inconsistent retained membership can still block the candidate.
- The host adapter reads an existing verified owner snapshot, validates its serving registry, and rechecks revision, active manifest hash and review hash. No bootstrap, write, tenant activation or build is performed. Authored regressions for retention, partial Product, no-op, exclusions, advanced opt-in, Core protection, version drift and stale/ABA review. Compilation and tests pending.
- MP-08 remains open: authenticated/idempotent multi-module candidate admission under existing owner fences, supported physical build/admitted deployment, observed status, rollback and both admin clients. MP-02/MP-04/MP-05 blockers remain. No acceptance gate is closed.

## MP-08 reviewed additive candidate admission checkpoint (2026-12-08)

- Reviewed base: `286244be451ffd22b41325238b66164474a5b9c5`. Added the trusted host confirmation adapter to the existing platform composition build service. It admits the owner operation receipt with selection and both review hashes, checks the current active revision/hash without bootstrapping, recomputes the reviewed graph, rejects stale, empty or blocked requests, derives an addition-only diff and always uses the existing candidate enqueue branch. The owner transaction locks the active base revision/hash and atomically enqueues the candidate and completes the receipt; exact terminal retries reuse the existing receipt and event delivery behavior. Existing manifest settings/defaults are preserved. No new queue, receipt store or active composition authority.
- All newly selected slugs must be supported by the shared native membership candidate policy (Blog, Forum and Forms at this checkpoint), including automatically added dependencies. Unsupported selections report a blocker in additive preview rather than entering the build queue. Other native composition coverage remains MP-05 work.
- Source regressions cover unsupported transitive additions and terminal stale-review classification; existing owner candidate transaction/replay tests remain relevant. No test execution or live build/activation evidence. This is a trusted host API only; authenticated transport, both admin clients, source/distribution admission, observed deployment/status and rollback remain open. Local review is not an immutable source snapshot; do not claim installed status from a queued candidate. No acceptance gate is closed.

## MP-05 native feature closure and backend-only Tax checkpoint (2026-12-08)

- Reviewed base: `151cae75861aa75b6113ba75587efaf39269373b`. Shared Manifest policy parses server Cargo declarations and follows package-local feature aliases to a fixed point. Candidate preflight and release CLI reject effective native modules absent from the target (for example Cart implicitly re-enables Tax). Dependency-package features and Cargo unification remain outside local preflight; actual build/registry evidence is required.
- Tax is a narrowly reviewed backend-only addition to the membership policy: server and Distribution have explicit `mod-tax` gates, Cart selects the declared dependency, and Tax has no independent UI or migrations. Absent frontend edges are represented explicitly. Existing Blog/Forum/Forms surface selections remain unchanged. Other owners, including Accounting, retain admission limits pending review.
- Authored regressions for cyclic aliases, hidden transitive Tax, unknown explicit features, backend-only surface selection and release/candidate rejection. Compilation, tests and actual native Tax build/adoption remain pending. Unmanaged defaults, unconditional admin/storefront dependencies, directly linked AI owners/Alloy, and Iggy/Outbox infrastructure still prevent exact arbitrary native composition. No acceptance gate is closed.

## MP-05 Core-only AI admin edge checkpoint (2026-12-08)

- Reviewed base: `d4083e845d9edc79ed7d3e89b1d6ed991321ea27`. Exact twelve-Core selection remains the acceptance priority; no separate preset or edition. Identified the unconditional `rustok-ai-admin` dependency, which through SSR selects AI server and Alloy even without AI membership. Made it optional behind `ui-ai`, changed SSR/hydrate and Blog drafts to weak dependency edges, and wired embedded SSR from `mod-ai` without enabling an unselected Admin host. The shared native frontend planner/release tool selects AI UI only for Admin with AI membership. Ordinary default/dev Trunk and cargo-leptos profiles retain AI UI.
- Source regressions cover selected/unselected AI across SSR/CSR/hydrate, Blog-only and combined selections, no Storefront AI feature, real Cargo declaration checks and server plan parity. AI remains outside native membership candidate admission until lifecycle/bridge coverage is safe.
- Compilation and tests pending. This removes one direct AI/Alloy activation path; it does not prove physical absence. Global migration composition still links optional owner packages, Flex is linked by host services, Iggy transport is unconditional, and other Admin/Storefront owners remain hard dependencies. These must be resolved separately, without removing mandatory system services or weakening durable lifecycle. No acceptance gate is closed.

## MP-05 Core-only AI schema contribution checkpoint (2026-12-08)

- Reviewed base: `376ab529acb909d4988a4e014a930d62064d10f6`. Extracted the six AI owner migration implementations into a schema-only workspace package using their existing source paths, matching the Blog/Forum/Forms pattern. The AI runtime reexports the same contribution and canonical slug; the global migrator uses the narrow migration port instead of the full AI server crate. Cargo workspace and lockfile updated. No SQL, historical migration name, owner, order or declared transaction metadata intentionally changed.
- Authored regression checks for the exact six migration identities, owner slug and metadata in the executable composed inventory. The three historical platform AI migrations and full global journal validation remain unchanged; this is dependency isolation, not a Core-only schema or authority to discard prior steps. Tests and compilation pending.
- Other full-runtime migration contributions and unconditional host dependencies remain. Exact selected-schema installation and safe later extension need durable admitted schema identity and journal-compatible planning; do not filter applied history or silently skip schema. No acceptance gate is closed.

## MP-05 Core-only Alloy schema contribution checkpoint (2026-12-08)

- Reviewed base: `e472fda9a863589bd9d2741807f15059ba2b204b`. Extracted Alloy's eleven numbered migrations into its owner schema-only workspace package using existing migration source paths. The two initial schema helpers are moved without SQL changes, with existing public runtime paths preserved through reexports. Runtime and global migrator share the canonical owner slug and the same executable migration source; updated Cargo workspace/lockfile and existing Alloy source guard.
- Authored regression checks for all eleven historical names, owner, ordering and transaction metadata. The complete historical inventory and database journal remain unchanged; this removes the direct runtime dependency, not historical Alloy tables. Compilation, tests and guard execution pending.
- Other dependency paths, including AI/Alloy integration, host services and other full-runtime migration contributions, remain. No Core-only build or selected-schema installation is yet verified. No acceptance gate is closed.

## MP-05 Core-only Flex schema contribution checkpoint (2026-12-08)

- Reviewed base: `b1b03b525b2d1f382dc2e8cf2b75402411d6f83f`. Extracted Flex's nine numbered migrations into the owner schema-only workspace package using existing migration source paths. Moved the shared field-definition cache-generation DDL and its existing transactional tests into that package, preserving the public runtime import path. Runtime and global migrator share the exact owner slug, executable migrations, three dependency declarations and four safety declarations; updated Cargo workspace/lockfile.
- Added source regressions for historical migration identities, metadata and transaction declarations in the composed inventory. Existing SQL and the complete historical journal remain unchanged. Auth's user-field trigger and other donor migrations still need the generation table, and Auth, Product, Order and Forum schema package retain direct Flex dependencies at this checkpoint. The host still links Flex. No physical Core-only build or selected-schema installation is claimed.
- Compilation and tests pending. Further isolate schema-only donor edges and distinguish shared system field-definition infrastructure from optional Flex runtime before enabling selected schema installation. No acceptance gate is closed.

## MP-05 Core-only Auth donor schema edge checkpoint (2026-12-08)

- Reviewed base: `d133e45ab5fb2d15544f71f3bea08743302868b9`. Auth's sole Flex source reference was the historical user-field cache-generation trigger. Auth now depends directly on the existing `flex-migrations` package rather than the optional full Flex runtime; Cargo lock and owner documentation synchronized. Both up/down use the same DDL implementation as before. The migration identity, owner and explicit ordering dependency on the shared generation-table migration are unchanged.
- Authored an Auth migration SQLite regression for repeated up, mutation generation bump, down without dropping the shared generation singleton, and restoration. Compilation and execution pending. The source change removes one direct runtime linkage, not the shared schema prerequisite or other transitive Flex dependencies.
- Forum's schema package and Commerce's historical Order trigger still import Flex runtime; Order and server runtime integrations remain to be traced. Product already uses a local migration implementation and Flex ports with a dev-only Flex dependency at this base; its historical missing-generation behavior requires separate review. No physical Core-only build or acceptance gate is claimed.

## MP-05 Core-only Forum donor schema edge checkpoint (2026-12-08)

- Reviewed base: `438cdd4278b6eface752281b545ad9501ccd39ff`. Checked all 110 Rust files in the Forum schema package for Flex imports; its historical topic-field cache-generation trigger was the only direct runtime reference. The package now selects `flex-migrations` directly, with synchronized lockfile and owner schema documentation. Both migration directions retain the same DDL implementation, name, owner and explicit ordering dependency on the shared generation-table migration.
- Authored a SQLite regression of the actual Forum migration covering replay, insert/update/delete generation bumps, repeated down, isolation from the Auth donor trigger and restoration. Compilation and execution pending. The Forum runtime retains its existing attached-field integration and direct Flex dependency; the change removes a schema-package edge, not every path to Flex.
- Commerce's historical Order trigger and native Order/host integrations remain open. No Core-only build, schema filtering or acceptance gate is claimed.

## MP-05 Core-only Commerce donor schema edge checkpoint (2026-12-08)

- Reviewed base: `4121820c0486945fcb660a9e481d05cdc1feab4f`. Checked all 283 Rust files in Commerce `src` and `tests` for Flex references. The historical Order field-definition generation trigger was the only production reference; the Product catalog fixture used public Flex port types. Commerce now uses `flex-migrations` for both migration directions and `flex-ports` as a dev-only dependency for that fixture, removing its direct full Flex runtime edge. Cargo lock and owner documentation are synchronized. Historical migration identity, owner, DDL and explicit generation-table dependency are unchanged.
- Authored a SQLite regression of the actual Commerce migration covering repeated up/down, insert/update/delete generation bumps, preservation of the Auth donor trigger and restoration. Compilation, tests and architecture/source guards remain pending.
- Order and host runtime integrations still require separate review; the global journal and shared generation schema prerequisite are unchanged. This does not establish physical Core-only exclusion, selected-schema installation or any acceptance gate.

## MP-05 Core-only Product donor schema checkpoint (2026-12-08)

- Reviewed base: `7b4d66e4a7805a21d701810d18428b6ff354160e`. Product's historical cache-generation trigger duplicated the canonical Flex migration DDL. It now uses the existing schema-only `flex-migrations` dependency, with synchronized Cargo lock and owner docs; no new runtime Flex edge. Global ordering, historical migration identity and trigger names are retained.
- Fixed rollback skipping trigger cleanup when the shared generation table is absent (SQLite can retain invalid donor triggers). Authored SQLite regressions for isolated Product fixtures, repeated up/down, insert/update/delete, transactional rollback, restoration and missing-generation cleanup. Tests, compilation and dependency guards pending.
- The historical up branch still permits isolated Product fixtures without the shared generation table; the global inventory explicitly declares that prerequisite. This is not a general missing-schema recovery mechanism, and a previously recorded skipped step needs separate admitted schema-extension/reconciliation design. Order and host runtime edges, exact selected schema, and physical Core-only build remain open. No acceptance gate is closed.

## MP-05 Flex owner consolidation correction (2026-12-08)

- Maintainer clarified that Flex is the single reusable module for extending donor entities, including Order. The preceding Flex schema-isolation checkpoints are superseded for packaging: remove the separate `flex-migrations` Cargo package and restore the numbered migrations and shared generation DDL to the existing `flex` package. Preserve the existing `flex-ports` public FBA contracts; they are not an independently installable module.
- Preserve migration identities, SQL, dependency/safety declarations and the donor replay/rollback regression sources, including Product's missing-generation cleanup. The global migrator consumes `FlexModule` again; Auth, Forum schema, Commerce and Product use `flex::cache_generation`.
- Do not eliminate normal owner dependencies merely to reduce a build graph. Reconcile actual donor requirements with module manifests and feature closure. Auth's historical DDL and the global migrator still link Flex; this does not establish a hard requirement to activate Flex custom-field administration for the twelve-module kernel. Physical Core-only composition remains blocked until its historical schema and host integration constraints are resolved without artificial capability fragmentation.
- No tests or compilation run, no acceptance gate closed. Existing non-Flex schema packages and prior FBA ownership contracts are outside this correction.

## MP-05 AI and Alloy owner consolidation correction (2026-12-08)

- Supersede the prior AI and Alloy schema-package isolation checkpoints. Remove the separate `rustok-ai-migrations` and `alloy-migrations` Cargo packages. AI's six numbered migrations are now part of `rustok-ai`, exposed via its `migrations` feature, included by `server`. Global migration composition selects the same package without requesting AI server or inference providers. Alloy's eleven migrations are part of `alloy` again; both initial DDL helpers return to their original source paths and the source guard follows those paths.
- Keep the historical migration inventory, identities, SQL and owner declarations, and existing regression sources. No database state, module membership or tenant activation is changed.
- Blog, Forum and Forms still have earlier schema package splits; those need separate review of actual dependency and installer constraints before consolidation. A package feature is not a module identity. Keep module-owned schema and legitimate dependencies rather than inventing independently selectable migration modules.
- Physical Core-only build and selection-specific schema remain open. No compilation, tests or acceptance gate claimed.

## MP-05 Blog, Forum and Forms owner consolidation correction (2026-12-08)

- Reviewed base: `385c0bdb4acd24b325c409e7de5312df06f923bf`. Following the AI, Alloy and Flex corrections, remove the separate Blog, Forum and Forms migration Cargo packages. The existing `rustok-blog`, `rustok-forum` and `rustok-forms` packages own their executable migration history under `src/migrations`. The default `server` feature includes `migrations`; the global migrator selects only `migrations` without default features. Existing runtime, UI and FBA ports keep their owner and public paths.
- Preserve the standard and fresh-Iggy Forum contributions, existing migration names, SQL, dependency descriptors, safety metadata and journal. Blog's category settings size constant remains shared by the same domain and schema. Forum's real Flex schema dependency remains intact. No module registry slug or tenant state changes.
- Update the existing Blog/Forum/Forms package-selection guards to assert the presence of the historical schema and the absence/presence of the owner `server` feature on remove/restore, while retaining the existing UI, registry and AI/Page Builder checks. The owner package may remain reachable for the historical installer inventory; that is not runtime membership.
- Cargo lock and owner schema documentation synchronized. Compilation, tests, feature graphs and deployment evidence pending. Actual transitive hard dependencies, including Forum's Flex integration and Blog asset-owner policy, require their own owner review before declaring arbitrary composition supported. No acceptance gate is closed.

## MP-05 Single Flex owner and donor dependency checkpoint (2026-12-08)

- Reviewed base: `25fee5fffd740663a929985f5c6598db61943330`. Flex remains the single optional custom-fields module for all explicit donors; keep the public FBA ports and donor-owned aggregate values, not separate donor-specific custom-field engines. A Cargo/helper/schema edge does not automatically imply a required tenant activation edge.
- Reviewed Order create/read paths: they load the current Order field definitions, but ordinary orders without active custom fields preserve their operational metadata. Order now delegates the nonempty-schema create path to the common Flex donor helper rather than rebuilding the same split/validate/merge sequence. The no-definition path is retained.
- Fixed common attached read resolution: only active localized keys may participate in locale selection and merge into the donor payload. Retired or formerly localized rows cannot override shared metadata or mask the fallback locale. Shared-only reads no longer query the localized storage table. Authored two pure resolver regressions and a Flex SQLite regression without the localized table. No historical schema or stored rows removed.
- Checked current package/runtime/root manifest declarations for Forum (Content, Events, Media, Taxonomy), Blog (Content, Events, Taxonomy, Channel), Pages (Content, Events, Page Builder capability), Commerce (existing domain owners), Product (Taxonomy), and Docs (Flex). The Blog reference documents external image URLs, not a Media asset owner integration; preserve the Media preset default without fabricating a hard runtime edge. Product's Media write capability is optional/fail-closed. No new required modules or forced Flex activation introduced by this slice.
- Actual feature closure, donor admission/activation behavior, owner schema boundaries, remaining support crates and complete repository-wide reference analysis remain open. Local checkout and code graph not available; compilation and tests not run at maintainer request. No acceptance gate closed.

## MP-05 Flex donor composition admission checkpoint (2026-12-08)

- Reviewed base: `37b9ff30b397e0fe0914789173f2f838e9efc8fa`. The host field-definition registry used to register Product, Order and Forum even when their owner feature was absent. Align registration with the selected native owner features; retain Auth's user donor and the existing conditional Taxonomy adapter. Historical donor tables are not authority to expose an unselected module. Generic Order/Forum schema lookup rejects absent owners before database access.
- The common Flex field-definition cache previously admitted an unregistered donor on a cache hit. Resolve the registered owner before the cache lookup and reuse that service on misses. Embedded versioned Product schema reads now enforce the same registration as unversioned schema and policy reads; the standalone explicitly configured Product-schema provider is unchanged.
- Authored four regression definitions for native donor membership, unselected generic schema lookup, retained cache hits and unregistered embedded versioned Product schema reads. No schema, persisted data, tenant activation or module kind changed. Compile-time native membership is not tenant activation; donor mutation admission, remote/runtime composition and lifecycle fences remain separate review work. Full reference analysis is limited to available repository sources. Compilation, tests and guards not run. No acceptance gate closed.

## MP-05 Flex tenant donor request admission checkpoint (2026-12-08)

- Reviewed base: `2eab01e2d6621c061a7afa825cb1afe86c1b49ed`, integrated on `554e7811ee9db72431b683d744fa8c3c3854b57c` after checking concurrent changes. All twelve attached administrative GraphQL operations previously checked Flex activation but not donor activation. Resolve the explicit donor owner (Auth, Product, Order, Forum, Taxonomy), require both module decisions in one existing effective tenant-policy read and verify donor registration before accessing definitions, caches, policies or values. Standalone operations retain their Flex-only requirement; ordinary business operations and owner cleanup are unchanged. No new module dependency, policy store or persisted state.
- The shared GraphQL admission helper now checks multiple module slugs against one host policy snapshot; existing single-module callers delegate without changing their denial taxonomy or detached explicit-intent semantics. Authenticated tenant and RBAC checks precede attached admission.
- Authored a mounted-schema denial matrix for all twelve attached fields, with both directions of disabled membership and one policy read per operation, plus explicit donor-owner mapping coverage. Updated the existing detached PostgreSQL Category policy fixture to provide its DB and explicit enablement, and exercise disabled donor reads/mutations followed by re-enable and the original policy/Translation assertions. No tests, compilation or guards executed.
- This is request admission, not a transaction-held lifecycle fence. Concurrent disable/uninstall versus writes, tenant-aware FBA caller authorization, standalone REST effective-policy parity, retained donor schema/data and safe Flex disable remain open. No schema or runtime tenant state was changed by this source patch; no acceptance gate closed.

## MP-05 Flex REST effective-policy parity checkpoint (2026-12-09)

- Reviewed base: `b8a333c2b5981518333d6382c1c8b2f2bb49a968`, integrated on `b0590680c9a24a0317bfb83ce8e2238acba31398` after checking concurrent changes. All ten standalone REST handlers previously used an explicit `tenant_modules` row as availability authority. Replace the row lookup with the existing uncached Modules effective-policy reader; missing/denied Flex decisions return the same `MODULE_NOT_ENABLED` HTTP 403, missing or unavailable policy authority fails closed with HTTP 500. Inherited enablement is supported; explicit enablement cannot bypass composition/dependency policy.
- Publish the reader once in the immutable host runtime after extension composition, reuse it in GraphQL and REST, and reject GraphQL startup without it. Preserve transport RBAC, standalone owner operations, DTOs and routes. No new dependency, table, or tenant state changes.
- Updated existing REST roundtrip and denial fixtures to contradict explicit override rows and exercise the effective-policy port; added missing/unavailable reader regression. Tests, compilation and guards not run. Repository code-search index did not return references; full call-site verification remains pending.
- Identified the existing Modules transaction-bound static policy resolver (`lock_and_resolve_static_policy_state_in_transaction`) and the Auth invite composition/cursor lock example. Do not emulate it with a second request check or a separate transaction: integrate admission into the actual Flex owner transaction with the canonical lock order, and address remote Product writes at their owner boundary. This patch is request admission only. Safe disable, retained data/schema, FBA lifecycle admission and acceptance gates remain open.

## MP-05 Standalone Flex CRUD transaction admission checkpoint (2026-12-09)

- Reviewed base: `a500bb20cb9b2ffa41074d1d655370fe3d78d67d`, integrated on `7f09efd39eed1af51996fea195182005db025172` after checking concurrent changes. Extracted the existing Auth invite composition/cursor lock sequence into the shared host static-policy helper, retaining the exact invite binding and permission calculation. No new lock namespace, cursor, table, or counter.
- Serving standalone Flex schema/entry create, update and delete now start the owner transaction with the active tenant parent fence, then lock the active composition and Modules `module.lifecycle` cursor and evaluate static policy on that transaction. PostgreSQL uses READ COMMITTED; SQLite reserves the writer via owner helpers. Reject missing registry, inactive tenant, unavailable policy and disabled Flex before touching Flex aggregates, translations or Outbox. Locks remain until the existing commit. REST and GraphQL construct the governed adapter; explicit detached embedders retain the original constructor.
- Authored a missing-registry regression and extended REST roundtrip with stale positive request admission versus disabled live tenant intent and subsequent restoration. The fixture changes intent directly to exercise denial; it is not evidence of concurrent canonical lifecycle serialization. Commit-time denial uses the existing redacted Flex storage-error mapping (HTTP 500/internal GraphQL), distinct from ordinary request-time MODULE_NOT_ENABLED; a typed lifecycle denial needs a broader shared error-contract change.
- This slice only fences canonical static composition/lifecycle writers against six serving standalone CRUD operations. Attached definitions/values, both field-policy stores, Translation owner commands, remote FBA, full credential/RBAC revocation and raw SQL paths remain separate work. Detached adapter call-site inventory and actual PostgreSQL/SQLite contention, RLS and lock-order verification remain pending. No tests, compilation or guards executed. No acceptance gate closed.

## MP-05 Attached Flex definition transaction admission checkpoint (2026-12-09)

- Reviewed base: `3f13767bf2aa65053426c293e3f2e2b297675f9e`, integrated on `14b015645f6986a1c73da1cadc5280a946ef86ac` after checking concurrent changes. Share the previously implemented standalone governed transaction opener; add the explicit donor decision and stronger tenant-parent admission mode for definitions. The historical create paths already lock the tenant exclusively for the count guard: acquire that mode before composition and lifecycle cursor, never upgrade after those locks. Keep PostgreSQL READ COMMITTED and SQLite owner writer admission. The existing tenant, composition, lifecycle and schema generation authorities remain independent.
- Mount a governed definition registry in the serving GraphQL schema. User/Product/Order/Forum historical adapters and generic Taxonomy definitions open their actual create/update/deactivate/reorder transactions through the same admission contract. No nested or separate admission transaction. Preserve the existing transactional Outbox, definition cache invalidation, storage and detached constructor contracts. No change to donor business operations, schema migrations or persisted data.
- Added a missing-authority regression covering four operations for each registered donor; no storage tables are available in that fixture. Compilation, tests and guards not run. Real concurrent lifecycle disable and re-enable, lock-order/RLS evidence and detached call-site inventory remain unverified. In-transaction denial retains the existing internal error mapping.
- Attached values (especially Product FBA owner), both field-policy stores and Translation commands remain open; the shared transaction opener is available for subsequent integration. No acceptance gate closed.

## MP-05 Category attached Flex value transaction admission checkpoint (2026-12-09)

- Reviewed base: `e94e33bac8540634721780e1b9a60cb2e9ed0fe6`; integration base: `be53a54a2242be0d3dcefd61dcaf4ca32f6b1f3d`. Serving Category attached-value update and delete now begin through the existing transaction-bound Modules policy authority, requiring Flex and Taxonomy before acquiring the existing Flex schema generation (update) and Category owner locks. Missing authority fails closed; the same extracted persistence functions serve explicit detached adapters without duplicating value mutation logic. Category owner hard-delete cleanup is unchanged. No new module dependency, lock namespace, schema or persisted state.
- Authored SQLite regressions for missing authority, inherited/default admission, each disabled module decision and restored admission. The override fixtures model stale positive request admission; they do not prove actual concurrent lifecycle serialization. Existing detached PostgreSQL owner/cleanup tests remain unchanged. No compilation, tests or guards run.
- User, Order and Forum value mutation lock order, embedded/remote Product admission, both field-policy stores, Translation commands, post-commit readback, full credential/RBAC revocation and live contention/RLS evidence remain open. No acceptance gate closed.

## MP-05 local donor attached Flex value transaction admission checkpoint (2026-12-09)

- Reviewed base: `0ec120b5e9dff9b8924f7712c2ed527695cf446a`; integration base: `834c87340aa1eacffe88818961fbb3f3ebf95ce7`. All four local attached-value donors now use one governed serving adapter; missing authority fails closed even when Taxonomy is not compiled. Split the existing transaction opener into tenant-parent and Modules policy phases, without duplicating authority. Auth User locks the tenant and user before composition/lifecycle to preserve the established Auth identity-before-policy order. Category retains its existing schema-generation/owner revision law.
- Order and Forum attached update/clear are moved into explicit embedded owner transaction commands. Reuse the canonical Order row fence and non-deleted Forum topic mutation fence; load active definitions on the same connection/transaction instead of the pool. Preserve Flex validation, locale persistence and non-Flex metadata. The host retains admission and commit. Existing detached adapter uses the same persistence path. Ordinary donor business commands, owner cleanup and Product port selection are unchanged.
- Authored missing-authority coverage for every compiled local donor, plus User inherited admission, disabled Flex denial with unchanged user state, and restored admission; retained Category two-decision regression. Added owner regressions for Order transaction rollback/commit, reserved metadata, locale persistence and wrong-tenant denial, plus deleted Forum topic update/clear denial. Tests, compilation and repository guards not run. The fixtures change intent directly, not through a concurrent lifecycle command. Full Order/Forum contention, positive Forum attached roundtrip, detached writer inventory, typed denial, post-commit readback, Product owner/FBA, field policies, Translation admission and credential/RBAC revocation remain open. No acceptance gate closed.

## MP-05 Product attached Flex value transaction admission checkpoint (2026-12-09)

- Embedded Product update/delete require both Flex and Product in the active composition and enabled for the tenant. The owner transaction uses READ COMMITTED on PostgreSQL and acquires the tenant, composition and Modules lifecycle fences before the Product row. Receipts, storage, event publication and ordinary Product commands are unchanged.
- The standalone daemon does not own current Modules policy. It rejects authenticated attached mutations before receipt admission; schema replication does not confer write authority. Remote writes remain blocked until an authoritative policy fence can be held through remote owner commit. Remote attached reads remain available.
- Added regression sources for both module decisions, rejection with no authority, no Product revision/event on denied writes, and standalone gRPC denial before and after restart. Concurrent PostgreSQL behavior and the full MP-05 acceptance gate remain open.

## Automatic native connector membership

**Historical implementation record.** This section records the original
four-pair rollout. For current Order behavior use [the worked example](#ai-order-worked-example).

- The shared Manifest rule derives additions/pruning from the reviewed target
  owner set. Initial installer composition preview
  (`POST /api/install/composition/preview`, setup-token protected), additive
  presets and native module install/uninstall planning use that rule. The
  separate module dependency preview identifies connectors to remove; ordinary
  dependents still block. Both server and release build planning select marked
  connector features from the target.
- Connector fixtures exercise AI + Media, either owner absent, and ordinary
  dependents blocking removal. The embedded AI ↔ Media connector declares
  automatic build membership in the shipped catalog. It registers a typed
  sink instead of linking Media from AI; before provider egress it requires
  a configured sink, owner availability and Media create/update permissions.
  Media owns atomic localized persistence. Shipped profiles explicitly default
  the connector on, but it follows effective AI and Media availability and
  preserves tenant opt-out. Remote Media upload, in-flight work during owner
  removal, and real admitted rollout are separate gates. Installer apply still requires an admitted immutable
  distribution; MP-05 and the deployment controller remain open.
  SEO now links only the Media read-port contract and does not retain the
  Media implementation when the provider is absent. Full removal still
  requires compatible manifest membership: Profiles and Forum have real
  hard dependencies on Media and must be explicitly removed first, not
  cascaded. The Profiles Leptos storefront package now follows explicit
  Profiles membership instead of being selected by every `ssr` build. The
  ordinary default storefront still includes Profiles. A reviewed native
  release now selects the Media and Profiles server roots only when present
  in its manifest; ordinary Cargo defaults remain unchanged. The migration
  inventory still includes
  the Media and Profiles owner packages, but only their `migrations` features.
  Both keep their historical migrations even when neither runtime is selected.
  Blog (including its Leptos storefront) and Customer now link only the
  Profiles presentation contract.
  Customer continues to serve the record without profile enrichment when the
  host has no Profiles reader; Profiles still owns all visibility decisions.
  The Leptos admin picker used by Brand and Pages now links only the Media
  admin capability contract; the embedded host supplies the
  owner when selected. Native Media admin requests require effective tenant
  availability; the picker cannot access an unselected or disabled owner.
  The removal matrix distinguishes retained migration-only owner crates from
  runtime and UI packages, and checks the whole dependent fixture. The shared
  Media picker remains a UI package dependency of Pages and Brand, not a
  Media runtime or a mounted library route. Forum now uses host-selected
  Profiles ports for author projections, member cards and personal mentions.
  Without a selected provider, author enrichment is absent and member cards
  read no Forum statistics. Personal mentions fail closed; plain text and
  moderator mentions do not require Profiles.
  The strict Profiles-only removal matrix passes with Forum, Media, AI and
  AI ↔ Media still selected. The server retains only the Profiles owner
  migrations and the neutral contracts, not the Profiles runtime or
  storefront package. At `ad0c1e637704d22ff2445482d88b7460cfa7876c`, a local
  server executable built with the exact selector output from that snapshot,
  including embedded Leptos SSR. Binary symbols confirmed the four retained
  modules and Profiles migrations, with no Profiles runtime or storefront
  symbols. The executable reached its CLI argument handler without starting
  the host. This does not verify browser assets, a database-backed boot or
  live membership admission. Media and Profiles still require lifecycle,
  staged rollout and rollback evidence before live membership can be admitted.
- AI ↔ Order uses the same automatic membership rule. It replaces the host's
  direct AI-to-checkout wiring with a factory for a read-only status reader.
  Shipped profiles default to enabling the connector with Order; the reader still
  requires effective owner and connector policy and Order read permission.
  Order projects only saved status fields, not the full order or buyer data.
  The global installer migrator now selects migration-only features for
  Order and Commerce. It keeps the Order journal and Commerce's historical
  dependency ordering without linking their runtime services through the
  installer. At `491f74dfeb0236ad34649303bcff2f7e9997a5f1`, the exported
  Standard (794 steps) and Iggy (748 steps) plans were byte-identical before
  and after the split. Native Leptos Admin selects the Order and Commerce
  UI packages from their respective owners, with matching hydration and
  embedded SSR edges. Native
  Admin SSR and Wasm hydration both type-check with and without the two owners;
  their generated routes and navigation follow the same selection. The
  diagnostic server graph retains Admin while the historical Order and Commerce
  packages are migration-only and AI ↔ Order is absent. Native Storefront now
  selects Commerce checkout and its Cart, Fulfillment, Order and Payment
  surfaces from Commerce membership. Product keeps its independent catalog
  and shared client-side Cart types without enabling the Cart SSR adapter.
  The global migrator now takes only historical schema from Marketplace
  Allocation, Commission, Balance and Payout as well. Against
  `6d312927795bb107ff6e268f46de7014c7333764`, the exported Standard (796)
  and Iggy (750) plans match byte for byte; no numbered migration changed.
  The native server build selector follows reviewed membership for Order,
  Commerce, Marketplace and those four financial owners. A snapshot that omits Order must explicitly
  omit its ordinary dependents; only AI ↔ Order is automatically pruned.
  The strict Commerce, Marketplace and Order removal fixtures now slice the
  effective Cargo graph. The Order fixture retains both Leptos hosts, Product,
  Marketplace Seller and Listing, and AI ↔ Media. It retains the Order,
  Commerce and four financial owners only as historical migrations. The
  repository's release selector produced this exact feature set. At
  `9673d3c6f5ad8134aade0bc11e187c3f2072a14c`, the selected native server built
  and linked as a local Linux executable with both embedded Leptos host
  features. The generated registries retain Product in both UIs and omit the
  Order and Commerce UI packages. The ELF symbol table confirmed Product,
  Forum, Media, Marketplace Seller and Listing, and the AI connectors for
  Media, Blog and Product. It contained the six historical migration owners,
  but no Order or Commerce runtime, removed Marketplace runtime, Order or
  Commerce UI, or AI ↔ Order connector symbols. The AI Order advisory task
  contracts remain in the AI build; they are not the Order owner connector.
  The executable reached its argument handler without starting the host.
  Browser assets, a database-backed boot, and live membership admission were
  not verified.
- AI ↔ Product follows the same automatic membership rule. It binds to the
  host-selected Product catalogue; matched read and write authority is
  required to save localized copy with a predecessor revision.

- The four native AI connectors passed committed tenant enable/disable
  verification on PostgreSQL 17.12. The integration test uses the real Modules
  lifecycle writer and canonical Modules/Outbox migrations with fixture module
  registrations. Owner changes affect connector availability without changing
  its override or lifecycle revision. Explicit opt-out survives re-enabling the
  owner; an enabled ordinary consumer still blocks owner disablement. This does
  not verify HTTP entry points, full server startup, or deployment.
  Run against a disposable PostgreSQL instance with
  `RUSTOK_MODULES_TEST_DATABASE_URL` and a role allowed to create a database:
  `cargo test -p rustok-modules --test policy_commit_guard_sqlite postgres_native_ai_connectors_follow_committed_owner_toggles -- --ignored --exact`.


## Direct and preset membership admission parity (2026-12-25)

Live membership changes (install and uninstall) are always candidate builds.
Direct preview and mutation expand the target, then use the same exact
membership delta guard as additive preset review. A supported Blog root
cannot admit unsupported new members such as Content or Taxonomy from Core;
retained unsupported members do not create a new admission by themselves.
Unsupported roots cannot fall through to immediate active-snapshot
replacement. The generic manifest/build replacement adapter also rejects any
membership delta. No missing serving composition is bootstrapped by a refused
operator mutation. Initial installer selection remains a distinct path.

Scoped local evidence on 2026-12-25 (source base `940febd9`, Rust 1.100.1):
eight `rustok-server --no-default-features` composition service tests passed,
covering direct/preset Blog-from-Core blocker parity, unsupported Media
install/removal, raw replacement denial, missing active composition,
terminal replay, unchanged serving manifest/defaults/build queue, supported
Blog/Forum candidate admission, stale revision and unavailable version.
Five manifest-native selection tests, seven Leptos GraphQL source-contract
tests and 30 Next Admin module tests passed. The Digital Case release
composition regression and Flex exact numeric readback regression passed.
Control-plane, lifecycle and registry source guards passed on the restored
source as well. The full remediation gate passed on base `59b6e39e` after
separately fixing existing server dependency lint and stale test-fixture
compilation blockers; strict all-target Clippy passed for Flex ports, Admin,
Brand, Commerce, Core, Manifest, Modules, Pricing, Server and Starter.
No full workspace test suite was run. These are not signed build, deployment,
PostgreSQL fleet concurrency or host rollout acceptance.

## Blog + Forum additive installation stage

This historical fixture predates the AI pair conversions. The
[Core-to-preset cases](#interaction-cases-in-delivery-order) still need
independent evidence.

On PostgreSQL 17.12 at source base
`76624afe2a0adbde4106f4fa9281415894d7ff12`, the real server composition service
reviewed individual Blog and Forum additions. The [fixture](../../apps/server/tests/platform_composition_build_service.rs)
started from the full manifest minus `blog`, `forum` and `ai_blog_connector`,
with an empty preset list and explicit `include = ["blog", "forum"]`.
AI and Media were already present. Content, Events and Taxonomy retained their existing identities. The
candidate added only Blog, Forum and the derived AI ↔ Blog connector. Preview
wrote no build; confirmation enqueued one build; an exact idempotency retry
returned its existing ID; candidate export did not change the serving manifest
or tenant defaults. The Cargo removal matrix independently verified the Blog and
Forum slices.

A diagnostic rerun with a fresh command ID, the same selection and the same
unchanged serving base queued a second build while the first was pending. Exact
retry safety alone was not deduplication of pending work across independent
commands. The Build owner now serializes admission by exact candidate identity
and reuses a queued, running, or completed candidate across separate command
receipts. A new command may retry a failed or cancelled candidate. Existing
duplicate rows are left intact.

This stage uses the real owner and build queue with fixture registry descriptors
and an isolated database. It does not verify an authenticated additive-preset
endpoint, build or sign the candidate, admit a release, or perform an observed
rollout. In particular, a queued candidate is not an installation.

At this checkpoint the signed rollout preflight stopped before deployment. The trusted worker
materializes the exact admitted native candidate source and manifest and
refuses a server plan that does not match the reviewed source's feature graph.
A local before/after check with digest-verified snapshots confirmed that the
release resolver selects the Blog and Forum packages for embedded storefront
and admin hydration, adds the AI ↔ Blog connector to the server, and keeps
Content, Events and Taxonomy in both server graphs. This checked Cargo
dependency graphs, not output artifacts. The worker now has a separate
unpublished native server stage: fixed locked and offline Cargo, the exact
owner-claimed manifest, the archive's unchanged dependency lock, and a fresh
output directory. A fixture exercises real Cargo linking with Blog, Forum and
their connector feature roots. It is not a build of the full platform modules.
The existing embedded Admin recipe now supports offline execution against a
digest-pinned composition snapshot and immutable Cargo/npm locks. The
preinstalled toolchain and dependency caches must already be available; the
recipe cannot hydrate missing tools or packages in this mode. The native
server stage runs the recipe itself when embedding Admin and checks the resulting file inventory before and after compiling. The
promotion launcher is not the native orchestrator. Full Storefront output,
lease orchestration, signed role bundle, admission and observed rollout
remain open for this additive candidate. The [prepared CLI installs](#first-end-to-end-scenario)
cover a separate deployment path.
Do not install an unsigned or unmatched binary as a shortcut.

```sh
# Set RUSTOK_PRESET_TEST_DATABASE_URL to a disposable PostgreSQL database first.
cargo test -p rustok-server --no-default-features --test platform_composition_build_service \
  postgres_blog_and_forum_preset_reuses_shared_dependencies_and_replays_build -- --ignored --exact
```


## 7. Existing blockers to carry forward

### P0. Make the selected composition buildable

1. **MP-01 and MP-02. Reconcile discovery and build checks.** The built-in
   catalog now lists Digital Keys even though the stock composition excludes it.
   The dedicated manifest opts into its server feature. The catalog regression
   is authored; compiled registry and discovery on a reduced deployment remain
   unverified. Keep Security unavailable until its owner review is complete.
2. **MP-01 and MP-05. Close the CI blind spot.** The [feature check](../../scripts/ci/modules-manifest-features.mjs)
   follows declared package paths and expands feature groups. Eight focused
   tests pass, including missing packages, missing connectors and unexpected
   runtime features. The default-build registry test no longer skips on a short
   registry count; run it and the [catalog regression](../../apps/server/src/modules/manifest/tests.rs)
   before closing the gate.
3. **MP-01, MP-03 and MP-05. Fix manifest validation for automatic connectors.**
   [xtask](../../xtask/src/server_feature_contracts.rs) now expands feature
   groups and checks compiled owners separately from connector intent.
   Six targeted tests cover shipped defaults, missing build owners and
   ordinary closure. Retain the [tenant availability rule](../../DECISIONS/2026-12-08-module-presets.md#tenant-availability-of-a-stateless-connector).
   Require both owners in the build and gate availability on their effective
   policy. Preserve independent tenant defaults and explicit opt-out. Keep
   strict dependency closure for ordinary consumers. Expand Cargo aliases
   before checking server coverage. Test all shipped profiles, a dormant
   connector, a missing build owner and a missing ordinary dependency.
4. **MP-02 and MP-05. Derive features from the reviewed target.** The
   [selector](../../crates/libs/rustok-manifest/src/native_build.rs) now filters
   default module roots by reviewed membership and selects the explicit Digital
   Keys feature only when requested. The wider plan still needs to derive
   technical roots, eligible bridges and surfaces consistently across targets. Reuse one rule
   across preview, candidate, [release CLI](../../crates/libs/rustok-manifest/src/bin/rustok-release-composition.rs)
   and [worker](../../crates/workers/rustok-static-distribution-worker/src/job/native_plan.rs).
   The CLI, server and worker now call `composition_roots` with the requested
   embedding flags. The [selector recheck](#native-selector-recheck)
   passed for both pilot profiles and all preset combinations. Verify worker
   and server parity separately.
   Keep live membership admission separate from feature selection. Automate the
   [matrix below](#native-selector-recheck) and require zero unexpected
   or missing runtime features for supported targets. Test Admin and Storefront
   independently as well as together. Keep the regression proving that
   `embed-admin → richtext-assets` does not select `mod-content`. Verify
   editor assets when needed. Start with Core plus embedded Admin and CRM plus
   embedded Admin. Neither selection requests Content. Use Blog as the
   positive control and exercise the rich-text editor in the built client.
   Do not fix the negative cases by adding Content to Core or the CRM preset.
5. **MP-03 and MP-05. Prove Core isolation.** Trace the normal and build
   dependency graphs beyond server aliases. The [server](../../apps/server/Cargo.toml)
   links attached Flex and Iggy infrastructure. Separate broker activation
   from connector membership and check the [migration inventory](#module-interaction-review).
   Gate owner implementations and workers on reviewed membership.
   Keep the neutral sandbox, manual Translation and Outbox operational. Account
   separately for contracts and migration-only features. Preserve historical
   migrations and verify their ordering. Build and boot Core with exactly thirteen
   registered owners, then Core plus AI without provider credentials. Check
   registry, routes, schema contributions, UI packages and worker registrations.
   Prove no implicit provider traffic or Iggy route switch.

### P1. Complete integrations and deployment

- **MP-02, MP-03 and MP-05. Reduce integration modules.** Follow the
  [implementation sequence](#8-removing-unnecessary-connector-modules).
  The four AI pair identities have been retired in source. Verify
  [installed cutover](#87-cutover-checklist-for-each-pair), retained opt-outs
  and rollback. Use the [Digital Keys example](#84-digital-keys-and-accounting-in-one-table)
  for an optional operation and the [editor example](#85-one-editor-action-for-blog-and-forum)
  for a repeated feature.
- **MP-03. Protect live work.** Test optional AI withdrawal and broker
  shutdown independently. Keep Iggy Connector in Core and Outbox operational.
  Prove admission stops, in-flight work drains or settles safely, and retries
  and rollback preserve accepted work. Check tenant policy and permissions
  before inference and again before persistence.
- **MP-04 and MP-05. Bind preview to execution.** The setup-token-protected
  [HTTP preview](../../apps/server/src/controllers/installer.rs) returns slugs,
  connectors, a review hash and a blocked flag. Expose safe reasons, versions
  and actionable blockers. Carry selection and review identity through the
  [install plan](../../crates/utils/rustok-installer/src/plan.rs) and CLI.
  Recheck under owner admission against the exact source, composition, surfaces,
  seed intent and signed bundle. Reject stale, tampered or incompatible choices
  before writes. Test concurrent confirmations and receipt replay.
- **MP-05. Connect rollout.** CLI and HTTP preflight and apply now consume
  one [host-composed deployment port](../../crates/utils/rustok-installer-persistence/src/distribution_observation.rs).
  HTTP retains that binding when handing work to the durable job, and the CLI
  adapter forwards both preparation and rollout. Unbound entrypoints report
  deployment unavailable. Repeat prepared CLI acceptance through the HTTP
  host and verify recovery under the [release owner](module-release-rollback-plan.md).
  A blocked CLI preflight now keeps its redacted report and exits with code 1,
  so shell automation cannot mistake a blocked rollout for admission. A plan
  or dry-run report is still not evidence of installation.
- **MP-08. Add presets to a running Core deployment.** [Additive preview](../../apps/server/src/modules/manifest/dependency_preview.rs)
  supports new Blog, Forum, Forms and Tax. Check both [admission paths](../../crates/modules/rustok-modules/docs/implementation-plan.md#composition-changes).
  Extend admission to the complete prerequisites of each supported selection,
  including Content, Taxonomy, Comments and Media for the Blog preset. Expose
  the authenticated operation through both admin clients. Test actual `blog`
  and `community` preset IDs from Core, shared dependency reuse, independent
  commands for the same pending candidate, failed builds and rollback. Show
  installed status only after the deployment is observed.

### P2. Finish operator workflows and documentation

- **MP-06, MP-07 and MP-09.** Replace the [wizard's slug fields](../../apps/admin/src/pages/installer.rs)
  as the primary selection UI with the shared catalog. Show locked Core,
  combinable presets, editable Website and AI defaults, advanced Alloy
  opt-in, separate broker configuration and individual overrides. Explain required additions, remaining
  connector changes and newly available actions. Operators never assemble
  pairs. Count only installed modules in module totals. Show surface
  choices, demo opt-in, blockers, confirmation, progress and recovery. Exercise
  the same selections and errors in Leptos, Next.js administration and CLI/HTTP.
  Verify headless operation and server-side public access controls. Next.js
  remains externally deployed.
- **MP-04 and MP-10.** Installers now keep demo intent independent from activation and record a Demo step after identity and module verification. Test Core-only, partial and repeated installs, mounted runtime and owner-scoped cleanup; preserve user edits and never resurrect removed examples.
- **MP-01 and MP-05.** Keep the workload examples in [Distribution Profiles and Builds](../architecture/distribution-profiles.md)
  distinct from the ten functional presets. Verify every advertised native
  build command against the CLI, reviewed manifest and selected artifacts.

### First end-to-end scenario

The Core / Digital Case runtime pilot is not the stock installer path. On
2026-12-13 the retained `cd54fd3ca3` binaries passed the pilot on disposable
PostgreSQL with matching source and package metadata (13 and 17 modules,
restart, DigiSeller toggle, exactly one Accounting posting). Running those
same binaries against the current checkout reached Core readiness and login
but failed at GraphQL catalog projection. Neither run proves the behavior of
fresh builds from `0e96b056d1` or successful stock installation.

Separately, the stock HTTP routes on both retained profiles were exercised
against disposable PostgreSQL. Without a trusted release binding, `plan` and
`preflight` returned 400; `apply` returned 503
(`distribution_deployment_unavailable`). `status` remained `not_started`,
with no job, session or target root created. This is evidence for the
rejection path only; successful admission, rollout and recovery remain open.

The scoped installer CLI build from `0e96b056d1` also reached two Media
compile failures before tests: TIFF 0.11.3 reports dimensions through a
fallible mutable decoder call, and SeaORM's `ExprTrait::max` conflicts with
the upload-signing window's numeric `max`. The local fixes preserve the
existing frame policy and signing time bounds; neither enables rollout.
The scoped `rustok-installer-cli` library suite passed 11 tests and the
`rustok-media` library suite passed 80, including single- and multi-page TIFF
behavior and the persisted signing deadline.

On 2026-12-14 the pre-provisioned stock `rustok-cli install apply` completed
for Core on a fresh disposable Linux PostgreSQL database. The CLI was built
with `--no-default-features`, carried Translation, and excluded Media,
Accounting and Forum from its normal dependencies. The default full CLI
profile remains available. The pilot used the exact signed Core binary,
a rehearsed recovery archive, separate installer and executor mTLS
identities, and a real controller and independent native agent. The CLI
returned `completed` with a deployment receipt, and the local supervisor
continued serving HTTP through the actual loopback ingress after the CLI
exited; the administrator provisioned by apply signed in through that
ingress. Tables for excluded owners were absent. No public ingress,
Windows run, Digital Case install, update or rollback is established by
this evidence.

The same pre-provisioned stock command also passed for Digital Case on
2026-12-14 in a separate clean Linux PostgreSQL database. The CLI uses
`--no-default-features --features digital-case` and matches the signed server
from `modules.digital-case.toml`. After `completed`, the retained supervisor
served HTTP and the administrator signed in. The live catalog contained
exactly 18 modules, including Media, Accounting, Flex, Digital Keys, and
DigiSeller. Media, Accounting, Flex, and key stock relations existed; excluded
Forum, Content, Commerce, Alloy, Workflow, and Taxonomy relations remained
absent. The installation run did not use demo data or perform a sale.
The catalog check does not assert per-tenant activation. Update, rollback,
Windows and public ingress remain unverified.

The installer-to-Modules hand-off now passes the signed-base fixture on a
fresh PostgreSQL database. The rollout ledger previously failed to read
completed receipts and assignment ordinals because SQL returned `INT4`
where the owner decoded `i64`. The fixture verifies exact request, lease and
report replay, rejection of changed recovery evidence and premature
activation, and observation of the admitted monolith after activation.
The fixture drives the owner through its narrow agent port and exercises
rejection of heartbeats from a different principal. The external controller
now exposes the native claim, heartbeat and report service under a separate
opt-in mTLS allowlist. In addition to 39 controller/transport unit tests, the
wire test passed over loopback mTLS: an unlisted certificate, wrong protocol
revision and mismatched report identities were rejected. The native process
executor and stock installer host remain unconnected.

The native agent's opt-in preparation mode now completes the local byte
stage for owner-selected roles. It leases only pending or recoverable failed
assignments, independently rehashes the provided artifact, and reports
`prepared` without process health or traffic authority. A retained exact role
can be reused under a new rollout journal. The 76 scoped unit tests and two
loopback mTLS tests passed, including corrupt-byte rejection and no local
materialization when the owner refused the lease renewal. On disposable
PostgreSQL, the owner replayed the same pending preparation lease and did not
give the preparer a lease on a Prepared or Healthy role. The full assignment
path still advanced the admitted monolith through convergence.

The Linux agent can optionally launch a private, rehashed role copy and
verify a fresh reply from the exact process without application startup.
The freshly built Core executable passed this test; changed bytes and a
successful exit without a challenge response were rejected. This is
process-start evidence only. It never supplies rollout health evidence.

The controller now defaults native certificates to preparation scope. Only
an explicitly configured execution principal can take full assignments or
report health and activation. Their lease identities are distinct, including
when node UUID and agent label are equal. The 51 scoped tests and two
loopback mTLS tests passed.

On the local `642d492a4e` working tree, a separate Linux smoke run verified
the previously built Core binary on a disposable PostgreSQL 16.13 instance.
The verifier matched the listening socket before and after readiness to the
same child running the private, rehashed executable and rejected a listener
owned by a different process. PostgreSQL, schema, Events and Outbox lag
checks passed; anonymous readiness hid diagnostic fields and login worked.
The aggregate was `degraded` (HTTP 200): email was disabled and the
Email, Events, Outbox and Search module hooks reported degraded separately
from their host checks. Restart passed with automatic migration off.
Stopping PostgreSQL made Core exit with the JWT generation-fence failure;
restarting the database and a new Core process restored readiness and login.

```sh
python3 scripts/verify/verify-digital-keys-pilot.py \
  --pg-bin /path/to/postgresql/bin \
  --core-readiness-binary target/debug/rustok-server \
  --managed-lease-test /path/to/postgres_base_distribution_import \
  --native-tls-fixture /path/to/disposable-mtls
```

The compiled fixture initializes the mandatory Backup owner in an independent
disposable PostgreSQL control cluster. The initial standalone readiness
phase does not create an owner rollout or switch traffic; the managed
assignment phase uses the same explicit Backup binding.
Separately, native protocol v2 now carries the owner database's sampled
lease clock and expiry. The agent bounds local preparation and offline
process observation by the remaining lease on a monotonic clock. It
renews before reporting; the owner still checks rollout and lease identity
atomically. The 52 scoped tests, two loopback mTLS tests and exact binary
offline probe passed. The disposable PostgreSQL owner fixture also passed:
a Healthy report with a different claim was rejected, and the valid
assignment still converged. The preparation agent still cannot emit
Healthy or Active.

The Linux agent library now checks the exact serving child under that lease
boundary. It verifies the admitted artifact digest, retained child and
loopback listener before and after HTTP readiness, and renews the lease
again before returning the observation. The real Core binary on disposable
PostgreSQL returned degraded without being promoted to ok. A foreign
listener, an exited child, and mTLS lease loss after the HTTP response were
rejected. All 53 scoped tests and four isolated integration tests passed.
The live Core test uses an mTLS fixture owner and sends no health report.
A separate supervisor-facing handoff reports only an explicit `ok` as
`Healthy` using the same authenticated claim. The PostgreSQL handoff test
exercises the production mTLS adapter and durable owner with a verified
test HTTP child. On disposable PostgreSQL both non-ready statuses left the
claim intact, `ok` durably recorded `Healthy` and consumed the claim, and the
rollout remained `Activating` with no installer receipt. The original owner
lifecycle regression and all agent/controller/transport checks also passed
(53 scoped tests and six isolated integrations in total). Outside-supervisor
launch and worker/traffic fencing remain separate gates before stock apply.

The native server also has an explicit `native-candidate <port>` diagnostic
mode. It binds IPv4 loopback only and exposes just `GET /health/candidate`.
It validates the JWT document without granting a signing lease, rejects
auto-migrate, and reads the PostgreSQL migration journal and essential Core
relations under a bounded, read-only snapshot. It never enters application
bootstrap, so it opens no business routes or worker claims. This is a schema
preflight, not serving readiness: it cannot return `/health/ready`, report
`Healthy`, or switch in place to the serving process. A later supervisor must
still authorize and observe a separately launched serving process.
The exact Core binary passed the disposable PostgreSQL pilot: the candidate
worked with SELECT-only credentials while the predecessor still served login,
refused auto-migrate, left a blank database unmodified, returned 503 for
missing access or an extra journal entry, and served no business routes.

The outside-supervisor library can launch that exact private
copy for a Prepared monolith under its active mTLS lease, distinguish the
diagnostic response from serving readiness, and reap the child before
returning. The result is not a local Standby slot or a release-owner
observation. The exact Core fixture on disposable PostgreSQL confirmed a
successful preflight, a negative result on an empty schema, rejection of
an occupied port and of lease revocation after the diagnostic, and release
of the child port without an owner report. The lease in this test is
served by the mTLS fixture owner. A separately fenced serving launch,
worker handoff, and traffic admission are still required.

The explicit `native-managed` server mode gives a future supervisor a portable
shutdown mechanism: the parent holds the child's stdin pipe open and closes it
to request the ordinary HTTP and worker drain. EOF is not a receipt. The
supervisor still needs to confirm a clean exit of the exact tracked process
before launching another worker-capable process. Do not start this mode as a
standby beside a worker-capable predecessor; it performs normal host startup.
It is not wired to stock apply. The retained first-install launch accepts
an owner-issued Prepared monolith lease and holds the verified child and its
local launch fence across a fresh `Healthy` report. The disposable
PostgreSQL test applies the installer schema to a second clean database,
checks the selected migration inventory, records `Healthy` through mTLS
while the exact Core process is still live, rejects a duplicate local launch,
and drains the child. The serving launch takes an explicit composition
manifest, not the checkout default.
Modules remains `Activating` and the installer cannot get a completion
receipt. This path never grants worker/traffic admission or issues
`Active`; it cannot launch replacements or recovery rollouts.
New Unix layouts create local storage with owner-only permissions, even
under a group-writable umask. An existing directory is never chmodded.
The Core pilot uses a loopback TLS SMTP fixture with a disposable CA. For
private SMTP relays, `rustok.email.smtp.ca_pem` adds an explicit trust anchor
without disabling hostname or certificate validation. The pilot can invoke
the real Modules-assignment test via `--managed-lease-test` and disposable
`--native-tls-fixture`. Coverage of database/outbox/search/email dependencies
comes from their concrete host checks, not placeholder module hooks.
The external native-controller port stays preparation-only for replacement
and recovery rollouts until the owner has a durable predecessor-drain handoff.
This rule also applies if a degraded rollout lost its observed head. It does
not prevent byte staging, and an execution certificate alone cannot resume a
previous execution lease or advance the assignment.

Linux and Windows use the same native launch, readiness, and lease protocol.
The OS boundary differs: Linux validates the private executable and socket
inode via `/proc`; Windows uses a protected, pinned executable and verifies
process image identity and TCP listener ownership through Win32. Both deny
readiness when local process verification fails. The Windows runner has
dedicated snapshot and listener tests; Windows installer activation is not
enabled by this change.

Use **individual module choices** for this sequence. The Blog preset already
selects Media, which would hide the independent Media transition. Run once
under the current contract and repeat after each conversion. For each pair
still using a connector, expect its derived slug only while both owners are
present. For each converted pair, expect the same authorized operation with
zero additional module entries. Counts below are the final target.

| Reviewed operation | Required observation after rollout and restart |
| --- | --- |
| Install Core with all optional choices cleared | Exactly fourteen Core owners serve. No domain UI, AI, Alloy or Iggy delivery is active. |
| Add AI alone | Core and AI boot without credentials. No domain connector or paid call appears. |
| Add `blog` | 17 owners including AI, Content, Taxonomy and Blog. Draft creation becomes available under policy. Media remains absent. |
| Add `media` | 18 owners. Verify authorized image storage, denial for a disabled integration and continued draft support. |
| Explicitly remove `blog` | With dependencies retained, 17 owners remain. Draft creation is unavailable. AI, Media, image storage, shared dependencies and saved data survive. |
| Exercise failed deployment and rollback | The previous admitted composition is restored. Verify tenant overrides, data, receipts and retry behavior after restart. |

Repeat with the Blog and Community presets together. Verify deduplication and
the refusal to remove Media while Forum or Profiles requires it. Clearing
a preset checkbox must never perform a destructive uninstall.

### Composition review on 2026-12-12

Reviewed `33d0383b7f5ec494f316e208397e64b727f36a06`. Rechecked the selector
inputs and local graph experiment on `d567218be3f5648f99c79a85c97596ae8c967a95`.
The matrix covered all 1,024 subsets of the ten presets, each with AI off and
on, with no manual extras, Alloy or Iggy. Resolve Core and preset roots, expand
package dependencies and co-requisites, then reconcile automatic connectors.
For each temporary manifest compare the expanded server `mod-*` features with
the selected slugs. The release selector rejected all 2,048 cases. Alloy was
the only extra feature common to every case.

| Target | Selected modules including connectors | Unexpected module features |
| --- | ---: | ---: |
| Core | 12 | 40 |
| Core + AI | 13 | 40 |
| Website + AI | 22 | 34 |
| Blog + AI | 20 | 37 |
| Community + AI | 25 | 32 |
| Blog + Community + AI | 27 | 32 |
| CRM + AI | 20 | 35 |
| Commerce + AI | 32 | 27 |
| All ten presets + AI | 68 | 1 |

As a control, explicitly adding Alloy to all ten presets plus AI passed
feature selection. A separate local experiment started from `mod-translation`
and `redis-cache`, added the selected optional features and the AI translation
bridge when applicable, then expanded local aliases. All 2,048 headless targets
had zero extra module features. With both Leptos hosts embedded, 256 still
pulled Content through Admin. This experiment changed no repository code.
It measured extra features only. Full Cargo unification, missing features,
compilation, database startup, client assets and live deployment remain to verify.

The review passed 40 Manifest tests, 12 isolated tests of `presets.rs`, six
Node feature-check tests and seven removal-matrix tooling tests. The Modules
crate test build was interrupted to release the shared Cargo lock. The matrix used temporary
fixtures. MP-05 must turn it into a repeatable regression derived from the
owner catalog.

The Node check still passed after removing each AI connector feature from
the default group in memory. Comparing declared paths with the checker's
lookup found 15 missed packages. These were the four AI connectors,
`product_relations`, `product_bundles`, `social_graph`, `page_builder`,
`digital_key` and the six Marketplace owners for Seller, Listing, Allocation,
Commission, Balance and Payout. Use the [package discovery pattern](../standards/logic-hygiene-patterns.md#p-manifest-package-discovery--resolve-declared-package-paths)
to cover future slugs as well.

On `d567218be3`, `npm run verify:manifest` rejected six default dependency
edges on the four connectors. AI was outside tenant defaults for all four,
and Blog and Media were outside the defaults of their respective connectors.
The example and runtime-local manifests reproduced the same validation error
in temporary fixtures. Adding AI, Blog and Media to a temporary copy's defaults
exposed a second failure. The check missed all four features inside
`native-default-connectors`. Preserve the shipped tenant choices when fixing
both checks.

### Native selector recheck

The release CLI selects `redis-cache` and `mod-translation` for both pilot
manifests. Digital Case adds Accounting, Flex, Media, Digital Keys and DigiSeller.

```sh
for manifest in modules.browser-smoke.toml modules.digital-case.toml
do
  cargo run --locked -p rustok-manifest --bin rustok-release-composition -- \
    server "$manifest" apps/server/Cargo.toml || exit 1
done
```

At `801062e685`, we reran the server selector with temporary manifests
for the ten [preset root lists](../../crates/modules/rustok-modules/src/presets.rs).
Start with the 13 required entries. Toggle each preset and AI independently,
leave Alloy off, expand package dependencies and co-requisites to a fixed
point and copy the resulting module specs from `modules.marketplace.toml`.
Omit tenant defaults. Run the command above for each distinct set and each
pair of `embed_admin` and `embed_storefront` flags.

| Embedded Leptos surfaces | Distinct sets accepted | Weighted choices accepted |
| --- | ---: | ---: |
| Neither | 1,536 | 2,048 |
| Storefront only | 1,536 | 2,048 |
| Admin only | 1,536 | 2,048 |
| Admin and Storefront | 1,536 | 2,048 |

All 6,144 selector calls passed, including the previously failing no-Content
cases. This checks package-derived inputs and local server features. It
bypasses built-in discovery and tests neither artifact contents nor the
availability of advertised operations. In particular the Automation owner
is absent from every set. Keep the [interaction checks](#module-interaction-review)
open.

#### Historical selector results

The same CLI was exercised with temporary manifests for the ten presets.
The 2,048 choices produced 1,536 distinct module sets per embedding mode.
Run each unique set once and weight it by the number of choices it represents.
Use empty tenant defaults to isolate build selection. Compare the expanded
local `mod-*` roots against every selected owner with a corresponding
server feature. The CLI rejects extras. Check missing roots independently.

| Embedded Leptos surfaces | Exact feature matches | Rejected for extra Content |
| --- | ---: | ---: |
| Neither | 2,048 | 0 |
| Storefront only | 2,048 | 0 |
| Admin only | 1,792 | 256 |
| Admin and Storefront | 1,792 | 256 |

All 256 selections without Website, Blog or Community omit Content.
At that historical revision, embedding Admin added Content through
`richtext-assets`. The shared frame router now belongs to `rustok-web`,
and the server's asset feature no longer selects the Content module.
Named Core, CRM and Blog selection/route controls are in
`embedded-admin-richtext-owner-boundary.yml`. The full Cargo graph,
database boot, tenant policy and live rollout
remain separate acceptance gates. In particular, Admin SSR currently links
SEO UI/owner packages which themselves depend on Content; removing the
direct editor edge does not certify a physically Content-free executable.

## 8. Removing unnecessary connector modules

**Operator outcome.** Choose Blog and AI. When both are available to the
tenant, an authorized editor can use AI in Blog without installing, finding
or enabling an extra module. Disable AI and ordinary Blog work continues.
Re-enable AI and previous choices still apply. An action appearing on screen
never sends content to a provider, posts a journal entry or saves a draft.

This is work within MP-02, MP-03, MP-05, MP-08 and MP-09. The
[Order decision](../../DECISIONS/2026-12-12-ai-order-status-binding.md) and
[AI owner bindings](../../DECISIONS/2026-12-12-ai-owner-bindings.md) replace
the four connector identities with optional public-port bindings. The
[preset contract](../../DECISIONS/2026-12-08-module-presets.md#automatic-native-connectors)
now rejects the retired active composition input. Existing installations
still need the reviewed [cutover](#87-cutover-checklist-for-each-pair).

### 8.1 Baseline and success criteria

Count separately what an operator installs, what Cargo links, and which
operations are available. At `fed529456d5b593a25778965a4947b7063e12c03` the
first-party pair modules are `ai_order_connector`, `ai_blog_connector`,
`ai_product_connector` and `ai_media_connector`. They contribute factories.
The business records belong to Order, Blog, Product and Media. AI owns the
runs. Tenant choices about these integrations are real state.

| Tracked profile at `801062e685` | Entries | Pair entries | Inherited integration defaults |
| --- | ---: | ---: | --- |
| `modules.toml` | 60 | 0 | All four on |
| `modules.toml.example` | 59 | 0 | Media off, other three on |
| `modules.runtime-local.toml` | 52 | 0 | All four on |
| `modules.browser-smoke.toml` | 13 | 0 | None |
| `modules.digital-case.toml` | 18 | 0 | None |
| `modules.content.toml` | 30 | 0 | None |
| `modules.marketplace.toml` | 66 | 0 | All four on |

The dedicated Digital Keys build reduced the stock manifest from 71 to 70.
Retiring the four AI entries reduced it from 70 to 66. All three profiles
retain their prior defaults, including Media off in the example profile. Digital Case includes Flex
by default. Disable it independently to verify the journal without fields.

The source comparison uses the [ten preset roots](#2-initial-preset-catalog-owner-source-pending-verification),
13 required modules, AI when chosen, transitive dependencies and co-requisites.
A local override such as `modules.local.toml` is outside the checked-in set.
The last column below records the historical conversion only. The current
[selector run](#native-selector-recheck) uses package dependencies, including
Commerce without a mandatory Customer.

| Selection with AI | Before conversion | After Order | Operations to preserve | After all four conversions |
| --- | ---: | ---: | --- | ---: |
| No preset | 14 | 14 | None | 14 |
| Website | 23 | 23 | Media | 22 |
| Blog | 21 | 21 | Media, Blog | 19 |
| Commerce | 33 | 32 | Media, Order, Product | 30 |
| Marketplace | 41 | 40 | Media, Order, Product | 38 |
| Community | 26 | 26 | Media | 25 |
| CRM | 21 | 21 | Media | 20 |
| Communications | 20 | 20 | Media | 19 |
| Finance | 19 | 19 | Media | 18 |
| Automation | 18 | 18 | Media | 17 |
| Documents | 18 | 18 | Media | 17 |
| Blog + Community | 28 | 28 | Media, Blog | 26 |
| All ten presets | 69 | 68 | All four | 65 |

**Source comparison against `e3677a0d77`, 2026-12-12.** For each subset
of the ten roots, with and without AI, union the required entries and
the requested roots. Expand `depends_on`, package dependencies and
co-requisites to a fixed point. Include automatic pairs whose owners are
present. Compare the two slug sets. Exactly 768 combinations lost only
`ai_order_connector` and 1,280 stayed identical. No slug was added. These
are metadata results. Verify actual selection and compiled dependencies
separately using the [composition review](#composition-review-on-2026-12-12).

For all four pairs the expected reductions are zero for 1,025 cases,
one for 127, two for 128, three for 384 and four for 384. The zero group
includes every AI-off case and AI alone. **Compare sets**, since a missing
owner and an extra connector can cancel out numerically. Derive the fixtures
from [the catalog](../../crates/modules/rustok-modules/src/presets.rs) and
resolved package paths. Refresh the baseline for unrelated owner changes.
Never hardcode these totals into the resolver.

The completion target for these four operations is **4 → 0 installable pair
modules, 4 → 0 pair implementation crates, zero replacement pair features,
zero extra operator steps, zero lost operations**. Count a renamed headless
module, a hidden `runtime = "extension"` entry or four new support crates
as failed reductions. A typed port, a small mapping function and a tenant's
explicit refusal may still be necessary. Record why each survives.

### 8.2 Choose the smallest implementation

Review **all** selected packages through the paths in the manifest. Include
entries without a connector suffix. For each candidate record its public
operations, records, independent lifecycle, callers, affected settings and
the smallest replacement. A real owner may be headless. A package with no
UI and no tables still needs its consumers traced before removal.

For each suspected dependency, omit the provider from the build, then test
a second build with the provider present but disabled for one tenant. Name
the first operation that can no longer succeed. Apply these distinctions
using [manifest classification](manifest.md#dependency-classification),
[owner ports](../../DECISIONS/2026-11-11-canonical-fba-owner-ports.md)
and [integration settings](../architecture/settings.md).

| Question | Action | Example and expected behavior |
| --- | --- | --- |
| Does the owner have no valid operating mode without the provider? | Keep `depends_on`, package dependencies and runtime declarations aligned. Block removal while required. | Forum currently requires Media. Removing Media under Forum fails. |
| Must two owners be deployed together without introducing a cycle? | Check `co_requisites` and compatible versions separately from ordering. | Product requires Inventory and Pricing in the deployment. |
| Is this only a convenient group at installation? | Select roots in the preset. | Blog preset includes Comments and Media. Individual Blog can omit both. |
| Can a read omit extra information? | Inject an optional reader. Return the base record without unauthorized enrichment. | Customer without Profiles, SEO without Media, AI without Order facts. |
| Does only one operation need the other owner? | Require its port for that operation. Leave unrelated work available. | Groups can operate without categories. A category assignment requires Taxonomy. Digital Keys needs Accounting only for posting and journal access. |
| Does a user choice change the behavior? | Read the consumer's existing typed settings and check current provider policy. | Blog `comments_mode` stays `disabled` or `read_only` even if Comments becomes available. A re-enabled provider never overrides `use_reactions = false`. |
| Is the same operation useful in several screens? | Use a shared control with an optional callback. Accept the smallest typed input and return a result to the caller. | Blog and Forum request a text suggestion. Neither needs a dedicated AI module. |
| Is one owner accepting multiple contributions of the same shape? | Reuse its typed registration pattern. Validate keys before publishing extensions. | [SEO targets](../../crates/libs/rustok-seo-targets/src/lib.rs) accept providers from several owners and reject duplicate slugs. |
| Does the capability own durable state, delivery guarantees or an independent operational lifecycle? | Keep the real owner and verify its own lifecycle. | AI owns providers and runs. Flex owns field definitions. `iggy_connector` owns delivery responsibilities and needs a drain. A suffix is insufficient evidence for deletion. |
| Does the module implement a separately selected external protocol? | Keep its explicit selection and prove the generic deployment works without it. | [DigiSeller](../../crates/modules/rustok-digiseller-connector/docs/README.md) verifies signed supplier requests and payments. It requires Digital Keys. Installing Digital Keys alone must never expose supplier callbacks. |

For a new pair, first try the existing provider port directly. If the
request or reply differs, adapt it once at the [distribution boundary](../../crates/modules/rustok-distribution/src/lib.rs).
Keep domain validation, authorization and transactions with the owner.
A separate toggle alone can be a setting. A new module needs a concrete
independent responsibility and evidence that the smaller options fail.

**Example for a future Forum integration.** A suggested title needs the
editor action in [section 8.5](#85-one-editor-action-for-blog-and-forum).
Creating a topic requires Forum's authenticated create operation, validation
and moderation. The suggestion grants no right to create a topic. Reuse the
normal form submit if the operator accepts it. There is no reason to add a
Forum writer to AI for this flow.

Review package costs separately. Inspect `cargo tree` and actual callers of
`rustok-ai-content`, `rustok-ai-media`, `rustok-ai-order`, `rustok-ai-product`
and `rustok-ai-alloy`. For each, list its consumers, exported types, feature
isolation and tests. Fold single-consumer forwarding code into its owner
when that preserves independent builds. Keep a shared contract when removing
it would link another runtime. [AI translation](../../crates/modules/rustok-ai-translation/README.md)
already supplies machine translation without a module entry. Preserve manual
translation when AI is absent. Verify the neutral sandbox independently.
Avoid introducing an integration manager,
another catalog, a table of enabled pairs, a generic event bus or runtime
schema discovery to replace four small adapters.

#### Working example of a connector-free read

Start with [the executable](../../crates/modules/rustok-ai-athanor/src/main.rs)
and [its behavior tests](../../crates/modules/rustok-ai-athanor/tests/context.rs).
The existing standalone build has two useful modes. Graph export needs
only Athanor. Selecting AI retrieval in the same build automatically adds
`--context`. The operator chooses when to search. Merely enabling the
option never reads a project or calls a model.

1. **Identify one operation.** AI needs ranked evidence with citations.
   It already owns [the retrieval contract and coordinator](../../crates/modules/rustok-ai/src/rag.rs).
   Athanor owns the index. Its [local adapter](../../crates/modules/rustok-ai-athanor/src/adapter.rs)
   maps search results and source locations into those existing types.
   There is no third module, service, database table or second registry.
2. **Bind it once where both sides are present.** In this executable the
   entire binding is `Arc<dyn RagRetrievalPort>` passed to
   `RagCoordinator::new`. AI never imports the provider. Keep the existing
   `rag` option local to the tool. A normal tenant module uses the selected
   owners in Distribution and their existing runtime extensions. Never
   copy this tool's Cargo option, local paths or UUID input into the host.
3. **Check access at the read.** A trusted local operator has filesystem
   access to the whole project. The provider checks the configured store,
   tenant and requested sources, rejects mixed document ownership and pins
   one snapshot for search and expansion. A new request opens a fresh
   adapter. For a tenant module obtain identity from authenticated context,
   check both effective policies, the saved integration choice and the
   actor's resource permissions. A compiled binding grants no access.
4. **Keep the result narrow.** The coordinator returns an untrusted user
   message with source revisions, paths and byte ranges where available.
   No provider secret, model request, task run, publication or write is
   involved. A missing snapshot fails. An authorized search with no matches
   succeeds with an empty citation list. Never substitute generic inference.
5. **Prove independent operation.** Run the [two build variants](../../crates/modules/rustok-ai-athanor/docs/implementation-plan.md#verification)
   and the ordinary dependency checks. Test the real entry point, rejection
   before access, changed source during a read and absence of side effects.
   For a tenant operation also exercise disabled owners, saved opt-out,
   revocation, retries and both clients as applicable.

This demonstrates how to avoid a **new** pair module. There was no installed
pair or saved preference to migrate here. Order also requires tenant choices and authorization. See the
[worked example](#ai-order-worked-example) for the additional tests.

**Local evidence, 2026-12-12, base `e3677a0d77`.** Both locked JSONL
builds passed the commands in the [tool plan](../../crates/modules/rustok-ai-athanor/docs/implementation-plan.md#verification).
Four tests passed in graph mode and ten with `rag`. Coverage includes a
real indexed Markdown project, a published document, replacement during a
read, cross-tenant denial, invalid sources, storage escape, unsupported
vector search, oversized output and empty results. The architecture guard
and its three isolation fixtures passed. Offline normal and build
dependency trees for Distribution, the default server and both AI variants
resolved without a Git checkout. All six local platform manifests excluded
the tool. The graph build excluded AI. The context build linked the AI
library without any connector package. Both lockfiles stayed unchanged.
No SurrealDB, deployed service or external inference was exercised.

### 8.3 Execution order

Check one box only after its evidence is recorded in this plan. The
existing ten MP stages remain the acceptance record.

1. [ ] **Capture the baseline.** Record main SHA, working diff, profiles,
   versions, selected owners, package/features, public operations, defaults,
   overrides and pending work. Run the [focused checks](#9-verification-and-handover).
   Add failing cases for absent owners, stale tasks and lost opt-outs before
   modifying registration. Fix [P0](#p0-make-the-selected-composition-buildable)
   for supported builds. Keep checks for every still-shipped connector.
2. [ ] **Resolve the architecture decision.** Prepare a superseding ADR for
   the affected [preset rules](../../DECISIONS/2026-12-08-module-presets.md)
   under [repository governance](../../AGENTS.md#11-architecture-decisions-and-implementation-plans).
   Specify which operations become optional bindings, who owns intent and
   profile defaults, how to migrate and reverse the change, the fate of
   generic connector support and the approval conditions for any exception.
   Preserve unrelated preset rules. Obtain acceptance before changing module
   identity, persisted policy, manifest semantics or public preview contracts.
   Order has its [decision](../../DECISIONS/2026-12-12-ai-order-status-binding.md). Blog, Product and Media follow the [remaining AI pair decision](../../DECISIONS/2026-12-12-ai-owner-bindings.md). The two pilots below can proceed
   independently where existing contracts suffice.
3. [ ] **Prove the two examples.** Implement and exercise [one inventory
   table](#84-digital-keys-and-accounting-in-one-table) and [one editor action](#85-one-editor-action-for-blog-and-forum)
   in both admin clients. Use their existing components. Extract only behavior
   actually shared by the two editors. Neither pilot adds an installable module.
4. [ ] **Protect dispatch and work in progress.** Implement the [AI checks](#86-converting-the-four-ai-integrations)
   under the current identities. Demonstrate failure before inference on
   missing required capabilities and safe settlement on removal.
5. [ ] **Convert one pair at a time.** Start with the read-only Order path,
   then Blog, Product and Media. For each, run the entire [cutover checklist](#87-cutover-checklist-for-each-pair)
   including data, clients, packaging, rollback and tests. Expected remaining
   pair counts are 3, 2, 1 and 0. Leave any blocked pair intact and record the
   exact missing capability. A change to the checked-in catalog never silently
   changes a running installation.
6. [ ] **Remove unused machinery.** After the last consumer is gone, follow
   [the final checks](#88-final-cleanup-and-regression-tests). Re-run all
   preset combinations and the [first installation scenario](#first-end-to-end-scenario).
   Record what still needs a separate lifecycle and why.

### 8.4 Digital Keys and Accounting in one table

**Functional scope: MVP for the public-contract migration.** Keep the existing
Digital Case operations and their verified Accounting bindings. New business
scenarios, recovery posting and live provider integrations are backlog, not
prerequisites for this migration. Validate the public boundary without adding
features, then continue with Product and Groups → Taxonomy in the queue.
This is not full-profile acceptance.

**Existing behavior.** [Distribution](../../crates/modules/rustok-distribution/src/lib.rs)
checks both Cargo features and both registry entries, then binds the
[Accounting posting provider](../../crates/modules/rustok-accounting/ports/README.md)
to Digital Keys.
[Leptos](../../crates/modules/rustok-digital-key/admin/src/ui/leptos/mod.rs)
and [Next.js](../../apps/next-admin/packages/digital-key/src/page.tsx)
explicitly render the [journal below inventory](../../crates/modules/rustok-digital-key/docs/README.md#accounting-workspace).
The current journal query can filter by one document ID. Neither client
discovers arbitrary columns from other modules.

**Acceptance checkpoint (2026-12-19).** The embedded posting path passed
the [SQLite and PostgreSQL regressions](../research/fluid-backend-architecture-unified-plan.md#first-command-through-the-selected-provider).
The Next.js gateway, grid tests (7/7, including module and permission
changes in the Digital Keys workspace) and typecheck passed. Leptos SSR
compiled and all three admin tests passed. A failed Leptos journal request
now preserves the displayed page, cursor and unsaved annotation draft.
Accounting and Digital Keys passed 39 and 11 regular library tests,
respectively. Four additional PostgreSQL scenarios passed: journal replay and
reversal, Flex annotation persistence, stock imports and delivery, and
competing allocations. The [host pilot](../../scripts/verify/verify-digital-keys-pilot.py)
passed at `352643e185` on PostgreSQL 18.7: Core (13 modules) and Digital Case
(18) migrated, started and restarted independently. Digital Case kept stock
usable with Accounting off; after re-enablement, repeated issue posting
returned one journal entry with the expected cost. Flex and DigiSeller
toggles passed independently.

**Inventory links.** Both clients show receipt and issue columns only when
the operator can read the journal. The page uses a single bounded
[Accounting query](../../crates/modules/rustok-accounting/CRATE_API.md#digital-keys-posting-references)
without changing stock pagination. Known postings and reversals link to the
journal by transaction number; unresolved legacy or truncated groups link
to the full document search. The SQLite and PostgreSQL owner tests exercise
equal source UUIDs across movements, tenant isolation, historical receipts,
reversals and bounded results. The browser fixture checks deduplication,
tabular links, filtering and failure without clearing inventory. All seven
Next.js grid tests and the Leptos SSR library suite passed for the new slice.
The full server pilot shown above is evidence for its pinned revision, not a
rerun after the new journal migration.

**Automatic stock posting checkpoint.** The owner now records receipt and
issue jobs atomically with new opted-in stock operations, then uses the
existing scheduler and selected Accounting port. SQLite and PostgreSQL
fixtures cover a held job, missing rule, ordered receipt/issue, manual
posting before the worker, and replay after lost acknowledgement. The
PostgreSQL check also races two scheduler claims for one due job. The
setting is off by default. Full host re-verification of this migration and
worker binding remains open.

**Financial reconciliation checkpoint.** The
[Digital Keys line evidence contract](../../crates/modules/rustok-digital-key/CRATE_API.md#sale-and-refund-evidence)
now accepts a scoped source capture and partial refunds without using an
order total or creating an Accounting posting. Currency, exact line binding,
source replay and the shared refund limit have SQLite and PostgreSQL evidence.
A separate operator command posts an existing capture through
`digital_key_financial / capture`, using the fact UUID for replay and journal
search. The opt-in tenant rule is independent of warehouse costs and the
command neither auto-posts evidence nor nets refunds. SQLite and the
PostgreSQL Distribution profile test exercised operator and tenant gates,
missing-rule recovery, exact line amount and currency, and replay with the
original initiator. PostgreSQL also tested two concurrent requests.
The same command now posts a recorded refund through the separate
`digital_key_financial / linked_refund` rule. Accounting links the refund to
the original journal and limits cumulative postings without rewriting the
capture. The SQLite and PostgreSQL Distribution fixture verifies the source
and permission gates, missing-rule rollback/retry, exact amount, journal
detail and replay. PostgreSQL also races duplicate refund requests and two
different refunds competing for the same balance. Provider onboarding is
separate from the RusTok owner-contract work. [Settlement intake](../../crates/modules/rustok-digital-key/CRATE_API.md#confirmed-settlement-allocation)
now checks a confirmed payout line against one same-currency capture and
records the supplied gross, fees and net without touching Accounting. SQLite
and PostgreSQL fixtures cover mismatched amounts and replay; PostgreSQL also
races competing allocations of one source line. The separate operator
[settlement command](../../crates/modules/rustok-digital-key/CRATE_API.md#explicit-settlement-posting)
posts the stored net and fees in one balanced journal linked to the capture.
SQLite and PostgreSQL cover permissions, missing-rule rollback/retry and
journal identity; PostgreSQL also races duplicate posts.
[Chargeback evidence](../../crates/modules/rustok-digital-key/CRATE_API.md#confirmed-chargeback-evidence)
now records confirmed debited principal on the original capture. The owner
shares its cap with refunds and preserves source identity on replay; the
PostgreSQL fixture races the two debit types. The separate operator
[chargeback posting](../../crates/modules/rustok-digital-key/CRATE_API.md#explicit-chargeback-posting)
links accepted principal to the original capture and independently enforces
the same limit across refund and chargeback journals. SQLite and PostgreSQL
verify gate, missing-rule retry and replay; PostgreSQL races the debit types
at the journal boundary. [Confirmed recovery intake](../../crates/modules/rustok-digital-key/CRATE_API.md#confirmed-chargeback-recovery-evidence)
records actual credits against the original chargeback and rejects credits
exceeding its principal. The PostgreSQL fixture races two partial credits;
recording evidence does not reopen the capture or post to Accounting.
Live provider integration, recovery journal posting and full deployment
acceptance remain open in the
[Digital Keys owner plan](../../crates/modules/rustok-digital-key/docs/implementation-plan.md#remaining-delivery-work).
Keep staging Magento/DigiSeller and mail/recovery acceptance distinct from
local PostgreSQL and operator interface fixtures. A read or a UI refresh
must never trigger posting.

**Acceptance requirements.** Keep the full journal alongside the grid;
verify the following when either owner or client changes.

1. In the [Leptos grid](../../crates/modules/rustok-digital-key/admin/src/ui/leptos/inventory.rs)
   and [Next.js table](../../apps/next-admin/packages/digital-key/src/inventory.tsx)
   use the existing column definitions. Digital Keys owns row identity,
   inventory filters and cursors. Accounting supplies document summaries.
   With Accounting absent, disabled or unreadable, omit its columns and
   requests. Receiving, lookup and issue must still work.
2. For the visible page collect distinct batch IDs for `receive` and issue
   receipt IDs for `issue`. Pass only the authorized source references to
   Accounting. Never send codes, ciphertext, reveal responses or buyer data.
   Define a bounded batch read with Accounting and expose it through its
   public API. Check tenant and `accounting:read`. Charge one bounded lookup
   per page, independent of row count. Reject oversized requests.
3. Resolve correlation in [Accounting](../../crates/modules/rustok-accounting/src/services/journal.rs).
   The posting rule has `operation_type`. The journal header projects
   `document_type` and `document_id`. Establish an unambiguous mapping for
   `digital_key`, including overlapping IDs, reversals and multiple entries.
   Do not guess the operation from row order or treat absence in the first
   25 [journal results](../../apps/next-admin/packages/digital-key/src/accounting-api.ts)
   as proof of no posting. Report incomplete or ambiguous matches explicitly.
4. Join summaries by reference without changing row order, count or cursor.
   Show separate receipt and issue links, with access to all matches.
   Keep sorting/filtering on those columns unavailable until the owning query
   supports them over the full result. Distinguish a successful empty result
   from a timeout. On a tenant, permission or page change discard stale
   replies and clear old values. Keep the inventory usable during failures.
5. With Flex available, load authorized [field definitions](../../crates/modules/rustok-accounting/CRATE_API.md#document-custom-fields)
   once per relevant context. Open values for the selected journal UUID,
   or batch them for explicitly chosen columns. Flex owns definitions and
   validation. Accounting owns `accounting.document` values across document
   types. Saving a supplier reference changes only that document's annotations.
   Check read, update and definition-management grants separately. Adding a
   key-specific field would require a Digital Keys owner contract.
6. Preserve [explicit posting](../../crates/modules/rustok-digital-key/src/controllers/mod.rs)
   with `digital_keys:execute`, `accounting:update` and configured posting
   rules. Derive amounts from stock facts by currency. Retry returns the same
   journal identity. Refresh affected rows after commit. Field editing, screen
   load, module activation and demo seeding cannot trigger posting.

**Fixture for both clients.** Use synthetic IDs below as labels for real UUIDs.
Give two units the same batch, issue the second, and post that issue later.

| Inventory row | Source references | Receipt column | Issue column |
| --- | --- | --- | --- |
| Unit A in stock | Batch B1 | Journal J1 | No issue |
| Unit B issued | Batch B1, receipt R2 | Same J1 | No posting yet, then J2 |
| Unit C issued | Batch B3, receipt R4 | J3 and its reversal | All matching documents for R4 |

Verify one lookup for B1, no duplicated units, no accidental edit of J1
while editing J2 and no cross-tenant match for identical external references.
Repeat with Accounting only, Digital Keys only, both, both plus Flex,
Flex disabled again and Accounting re-enabled. Saved values must survive.
Test an operator who can read but cannot post and one who cannot read.
A direct API request must respect the same restrictions.

### 8.5 One editor action for Blog and Forum

**Proposed user flow.** Select text, choose *Improve text*, review the
suggestion, accept or discard, then use the normal editor save action.
This operation is separate from `blog_draft`, which can write a Blog draft.

1. Use the existing [Blog](../../crates/modules/rustok-blog/admin/src/ui/richtext.rs)
   and [Forum](../../crates/modules/rustok-forum/admin/src/ui/richtext.rs)
   wrappers around `RichTextEditorFrame` and the [Next.js editor](../../apps/next-admin/src/shared/ui/rich-text-editor.tsx)
   used by the post, topic and reply forms. Give the control an optional
   action supplied by the host. Keep AI SDKs and domain imports out of
   shared editor code. A third editor should be able to opt in without an
   AI handler, manifest entry, pair crate or new deployment feature.
2. Only offer the action for an editable authorized selection under effective
   owner, AI and tenant policy. Without AI, omit it. With missing credentials,
   explain the configuration requirement to an authorized operator. Keep
   ordinary editing available. Opening an editor causes zero inference calls.
3. On explicit invocation, recheck access, classification, provider,
   budget and egress rules. Send only the allowed selected text, language
   and instruction. Exclude private metadata, unrelated content and hidden
   moderation context. AI returns a suggestion without a Blog or Forum writer.
4. Reject a stale response after tenant, document, locale, selection,
   revision or access changes. Cancel, denial, timeout and discard leave
   the draft unchanged. Accept changes only the unsaved selection and
   preserves structured quotes, links and undo. The owner's ordinary save
   enforces validation, moderation, revision checks and publication rules.

Test Blog, Forum topic and reply, both locales used by the fixture, a
read-only user, a late response after a tenant switch and save conflict.
Use a deterministic provider double. Verify zero automatic writes or
publication and no separate `ai_forum_connector`. Apply the same approach
to Pages or product text only after proving those controls have matching
semantics. Product catalog copy remains a distinct authorized operation.

### 8.6 Converting the four AI integrations

**Before each conversion.** Inspect [direct dispatch](../../crates/modules/rustok-ai/src/direct.rs),
[task execution](../../crates/modules/rustok-ai/src/service.rs),
[factory lookup](../../crates/modules/rustok-ai/src/service/types.rs)
and [task permissions](../../crates/modules/rustok-ai/src/service/helpers.rs).
`DirectExecutionRegistry::with_defaults` builds a central list. A saved
Blog draft has an explicit missing-port guard. Simply dropping a direct
handler can let a saved task reach generic retrieval and inference.

- [ ] Classify each task by its actual operation before dispatch. Required
  writers for `blog_draft`, `product_copy` and `image_asset` must be available
  and authorized **before** any provider call. Reject missing handlers with a
  typed error. If a run exists, persist failure and publish its terminal stream
  state. Test saved profiles, retries, resumed sessions and workflow calls.
  Assert zero generic chat, retrieval, tool calls or provider charges on denial.
- [ ] Keep advisory handlers usable without optional enrichment only where their
  task contract allows it. Report skipped enrichment, exclude protected facts
  and preserve the caller's task permissions. Never turn a failed write task
  into advisory text silently.
- [ ] Cover retrieval failure in the server's `continue_run`. The current
  generic branch calls `apply_rag_context(...).await?` after inserting a
  running row. A missing port, invalid policy or retrieval error can bypass
  terminal failure recording. Exercise chat and job entry points. Assert
  persisted failure, one terminal stream event and zero inference calls.
  Direct handlers return before this step. Check their own declared
  requirements separately. The local context example creates no server run.
- [ ] Compose selected operations through the existing [runtime extensions](../../crates/libs/rustok-core/src/module.rs).
  Replace unconditional domain registration with selected contributions.
  Reuse one typed provider port directly where possible. Where adaptation is
  necessary, bind the factory in Distribution only when both owners are
  compiled, registered and compatible with the configured topology.
  Keep business logic in owners. Avoid a new per-pair switch in `apps/server`.
  Reject duplicate factories or task slugs before insertion. Both raw maps
  can overwrite an earlier registration. Test both registration orders.
- [ ] Recheck current tenant policy, effective actor permissions and target
  revision at the last authorized read or write after inference. Reusing an
  earlier permission slice cannot prove a grant is still valid. Test revocation
  while a mock provider is paused. Account for completed inference even when
  persistence is refused. Preserve run, trace, locale and idempotency context.

The retired sources are available at the base commit. The behavioral tests
now run inside Distribution beside the bindings.

| Order of conversion | Binding and responsibility to preserve | Required positive and negative tests |
| --- | --- | --- |
| 1. Order (source converted) | Adapt the Order status reader to `order_analytics` and `order_ops_assistant`. Keep the embedded read-only path and bounded wait. | `ai_order_tests.rs`. Require `ORDERS_READ` and persisted tenant-wide scope. A customer with own-row access cannot supply status. With no reader, keep allowed advisory work free of protected facts. No buyer details, checkout or write access. |
| 2. `ai_blog_connector` | Bind Blog draft create and locale edit through Blog's owner contract. Blog handles rich text, taxonomy, transactions and events. | `draft.rs`. Check persisted actor, read plus create or update permission, unscheduled draft state and predecessor version. Preserve other locales and `command_id = run_id`. Replays do not duplicate writes. Reject stale, published or scheduled posts and command rebinding. |
| 3. `ai_product_connector` | Use Product's selected read and command ports. `product_copy` needs a common authority, either embedded or the same external service. `product_attributes` remains advisory. | `catalog.rs`. Keep AI text and Product update checks on both tasks, read authorization on enrichment. Mixed profiles cannot write. Preserve predecessor revision, `ai-product-copy:{product.id}:{expected_revision}` and other locales. Never change prices, attributes, publication or unrelated fields. |
| 4. `ai_media_connector` | Bind the generated image sink for `image_asset` with the selected Media storage runtime. Media owns localized upload, translation, blob and receipt. | `image_storage.rs`. Require Media create and update before generation and on save. Missing storage prevents inference. Simulate lost acknowledgement after a successful upload. Prove reconciliation before retry to avoid a duplicate asset or paid regeneration. Block cutover if the result remains ambiguous. |

Order, Blog and Media currently bind embedded services. A remote topology
without the required published port must report unavailable. Never use
local private tables as a fallback. Exercise Product's compatible remote
path independently. AI retains provider selection, secrets, budgets, policy,
cancellation and settlement in every case.

### 8.7 Cutover checklist for each pair

Use this checklist for **one** pair in a single complete change. Keep the
other pairs working under their current contracts. The target behavior
uses three separate decisions.

| Decision | Authority | Example |
| --- | --- | --- |
| Can the binary perform the operation? | Reviewed composition, registered owners and a compatible port in Distribution | AI and Order can supply a reader. AI alone cannot pull Order into the build. |
| Should this tenant see it? | Effective owner policy plus the consumer's integration intent and applicable channel/surface settings | Both owners are enabled, but a tenant's explicit off choice still wins. |
| May this request run? | Current actor, resource scope, operation permissions and provider prerequisites | An editor can request a suggestion but cannot necessarily publish a post. |

#### AI Order worked example

**Scope on 2026-12-12, base `e3677a0d77`.** Source conversion for a new
embedded composition is implemented under the [AI Order decision](../../DECISIONS/2026-12-12-ai-order-status-binding.md).
Old installations still need the reviewed transition below. Keep serving
their admitted bundle until the transition and rollback are available.

**Operator check.** Choose AI and Order. There is no third package to
install or enable. Open Modules → AI → Settings in either admin. Change
`order_status` and save against the current revision. The equivalent
settings object is `{"order_status":"disabled"}`. Keep unrelated fields.
An absent field inherits the reviewed profile. In Next.js load
`tenantModuleSettings(moduleSlug: $slug)` and the selected package schema
together. A list of existing overrides can omit tenants before their first
save. Retain the returned revision, including zero. Use an authorized test
account and a synthetic order. Run `order_analytics` with the order ID,
then `order_ops_assistant`. Check the AI run metadata and the recorded
request to a test provider. Never print real customer input.

| Setup | Expected observable result |
| --- | --- |
| AI only, or Order disabled | Authorized advisory work still runs. No status snapshots reach inference. |
| Order only | Order operates without AI or a pair dependency. |
| Both owners, inherited true, staff with text and tenant-wide Order read access | One status projection per distinct requested ID. The model can use ID, status, paid, shipped, delivered and total amount. |
| Inherited false or missing, then explicit enabled | First request omits evidence. Second may read after all checks pass. |
| Explicit disabled, then switch Order off and on | Both requests omit evidence. The saved refusal remains intact. |
| Customer, foreign order, revoked grant, unavailable reader, timeout or mismatched ID | Omit the whole batch, including earlier successes. Return sanitized diagnostics. |
| Missing text permission | Deny the task before inference, including a saved profile with a different capability. |
| Old composition or unresolved former tenant row | Omit enrichment. Reconcile through maintenance. Never infer consent or delete a row at startup. |

**How to convert the next pair**

1. **Record the old behavior.** Run its existing library tests and the
   corresponding AI handlers before edits. Trace the request from an actual
   task slug through factory lookup, user and tenant checks, owner method,
   storage and returned metadata. List operations separately. Keep a failing
   test for each defect. A package contract test alone proves no call flow.
2. **Keep contracts with their owners.** AI already has a
   [reader and factory](../../crates/modules/rustok-ai/src/ports/order_status_reader.rs).
   Order owns the projection. Preserve the pure task library
   [rustok-ai-order](../../crates/modules/rustok-ai-order/README.md). Move
   only the translation between the two contracts to
   [Distribution](../../crates/modules/rustok-distribution/src/ai_order.rs).
   Carry actor, tenant, locale, trace and deadline. Reject unknown identity
   or scope. Do not import foreign repositories or expose a broader service.
3. **Wire exactly once.** In [build_runtime_extensions](../../crates/modules/rustok-distribution/src/lib.rs)
   guard the file and registration with both existing features. Require
   both registry entries and reject duplicate factories. Keep the existing
   [AI lookup](../../crates/modules/rustok-ai/src/service/types.rs). Exercise
   an empty registry, each single owner and the pair. Missing policy and
   settings ports must yield no reader. Do not create a pair flag, server
   switch, package alias or a replacement module in the installer.
4. **Preserve choice separately from authorization.** Declare the consumer
   setting in [rustok-module.toml](../../crates/modules/rustok-ai/rustok-module.toml).
   Copy the previous profile choice into [integration defaults](manifest.md#optional-integration-defaults)
   for every affected **source** profile. Use the active manifest and
   Modules settings reader at runtime. Check both effective owners, the
   caller's grant, persisted grants and tenant-wide scope. Recheck after
   disabling and re-enabling an owner. Never save temporary unavailability
   as an opt-out. Treat installed data under the checklist below.
5. **Test the operation, including side effects.** The [Order handlers](../../crates/modules/rustok-ai/src/direct_order_tasks.rs)
   cap input at 100 IDs, reject nil IDs and share one three-second deadline.
   They pass the complete authorized projection only to structured generation.
   Status diagnostics keep source, count, deadline and sanitized errors.
   Both tool traces are sensitive. Retain only the request count and status
   diagnostics in trace payloads. The ordinary AI result can still contain
   generated details and requires human review.
   For Blog, Product copy and Media, replace advisory fallback with preflight
   rejection before paid generation and reauthorization at the write. Use
   [the operation matrix](#86-converting-the-four-ai-integrations) for
   revisions, receipts and retry tests. For Blog keep both [guard suites](#checks-before-moving-blog) green.
6. **Remove the redundant identity together.** Check workspace members,
   dependency catalog, lockfile, server feature groups, Distribution, CLI
   registry, every profile and default list, selector and removal fixtures,
   FBA registry and evidence, module registry and generated topology. Keep
   the generic connector resolver and unrelated connectors until their last
   consumer is converted. Compare actual module sets for all four builds.

Run these checks from the repository root. For the next pair substitute
its feature and test filters. The [binding test](../../crates/modules/rustok-distribution/src/ai_order_tests.rs)
uses SQLite and a controlled effective-policy reader. The [AI tests](../../crates/modules/rustok-ai/src/direct.rs)
use recording ports and deterministic generation. Together they test both
sides of the factory without paid calls. They do not prove a deployed host.

```sh
cargo test --locked -p rustok-distribution --features mod-ai,mod-order --lib ai_order
cargo test --locked -p rustok-ai --features server --lib direct_order_
cargo test --locked -p rustok-ai-order --lib
cargo test --locked -p rustok-manifest --lib --bin rustok-release-composition
cargo test --locked -p xtask validate_default_enabled_server_contract
node --test apps/next-admin/src/shared/api/modules.test.mjs \
  apps/next-admin/src/features/modules/components/module-settings-json.test.mjs
python3 scripts/verify/test-native-module-removal-matrix.py
python3 scripts/architecture_dependency_guard.py
npm run verify:manifest
npm run verify:server:ai-optional-dependency
npm run verify:ai-order:fba
npm run verify:ai:domain-verticals
for features in '' mod-ai mod-order mod-ai,mod-order; do
  cargo tree --locked -p rustok-distribution --no-default-features \
    --features "$features" -e normal,build --prefix none
done
```

**Evidence.** Before removal, three connector tests and three AI handler
tests passed. After removal five focused AI tests and both Distribution
tests passed, including revocation, tenant isolation, refusal, unresolved
rows and duplicate registration. The complete direct-handler selection
passed all 22 tests. The AI Order contract passed 11 tests. The manifest
library and release selector passed 30 tests across five tracked profiles.
The four trees contained neither owner, only AI, only Order and both
respectively. No tree contained the removed package. Four Next.js settings
tests passed. Record PostgreSQL, browser, worker and deployment evidence
separately before any live transition.

**Historical baseline for Blog, Product and Media.** The retired packages
were verified before the adapters moved. Run their surviving tests in Distribution.
The first Media run failed before the owner call because the temporary
root permitted group writes. Storage now creates a private child directory
for the fixture using its normal runtime checks. No production permissions
were relaxed.

```sh
cargo test --locked -p rustok-distribution --features mod-ai,mod-blog,mod-product,mod-media --lib ai_
```

| Package test suite | Local evidence on 2026-12-12 | Keep when moving the adapter |
| --- | --- | --- |
| [Blog](../../crates/modules/rustok-distribution/src/ai_blog_tests.rs) | 3 passed | Localized draft persistence, idempotent retry, stale revision, scheduled and published targets |
| [Product](../../crates/modules/rustok-distribution/src/ai_product_tests.rs) | 4 passed | Owner profile agreement, permissions, tenant scope and text-only mapping at the expected revision |
| [Media](../../crates/modules/rustok-distribution/src/ai_media_tests.rs) | 3 passed | Admission, duplicate registration rejection, localization and actual file persistence |

At the baseline a separate [SQLite lifecycle test](../../crates/modules/rustok-modules/tests/policy_commit_guard_sqlite.rs)
passed for all three remaining pairs. It exercises owner toggles and
preservation of an explicit tenant refusal. The converted bindings have owner policy and intent checks in Distribution.

These counts include two package contract tests per connector. Keep the
behavioral assertions at the new surviving entry point. Replace obsolete
package assertions with absence checks. The passing fixtures do not
establish safe replay after a lost provider response.

#### Remaining AI pair conversions

| Setting in AI | Factory | Operator behavior |
| --- | --- | --- |
| `blog_drafts` | [Blog binding](../../crates/modules/rustok-distribution/src/ai_blog.rs) | Create or update an unscheduled draft with current Blog read and write grants. |
| `product_catalog` | [Product binding](../../crates/modules/rustok-distribution/src/ai_product.rs) | Enrich advisory attributes when allowed. Save localized copy only through a compatible command port at the expected revision. |
| `media_images` | [Media binding](../../crates/modules/rustok-distribution/src/ai_media.rs) | Check tenant intent, storage and current Media grants before generation and before save. |

The source comparison against `e3677a0d77` covered all 2,048 combinations.
In every combination the only removed slugs were the four retired AI pairs
selected by the original profile. No owner slug was added or removed.
The Cargo trees covered neither owner, AI alone, each domain owner alone
and both owners for all four bindings. The stock manifest validator passed
with 66 modules.

Each setting supports `inherit`, `enabled` and `disabled` in both admin
clients. For new installations use the [composition defaults](manifest.md#optional-integration-defaults).
These choices do not change the module set. A saved writer task with a missing
port or the wrong execution mode fails before reaching inference. Product
attributes can still return advisory suggestions without live catalogue data.

Pending deployment evidence includes reviewed conversion of old tenant
intent, rollback and AI-run recovery when the caller loses both the Media
response and the generated bytes. Media can recover a committed result
from the same import request and operation key. The AI-generated image
uses the run ID to derive that key.

#### Public owner port boundary

Distribution calls public owner ports. It selects the available factories,
checks integration intent and grants, and maps between the consumer and
owner requests. Neither binding constructs an owner service.

| Pair | Public contract | Owner behavior |
| --- | --- | --- |
| Product | Selected Product read and command ports | Separate read and write when profiles differ. Copy uses the expected revision. |
| Blog | [BlogEditorialDraftPort](../../crates/modules/rustok-blog/ports/src/editorial_draft.rs) | Builds rich text, enforces author scope and draft state, and retains the prior command identity and revision checks. |
| Media | [LocalizedMediaImportPort](../../crates/modules/rustok-media/ports/src/localized_import.rs) | Imports bytes available in the same process. Validates actor claims, writes the asset and translation, and persists the receipt atomically. Remote uploads use Media's existing transport. |

For a lost Media response, retry the exact import with the same caller
key. Media replays the original receipt and rejects changed inputs using
that key. Check returned asset and translation IDs and confirm the asset
count remains one. If the generated bytes are also lost, AI still needs
an operation recovery path before automatic resumption can be verified.

#### Offline intent review

The [`cargo xtask ai-cutover-preview` command](../../xtask/README.md#review-retired-ai-integration-settings)
compares the exact old and candidate TOML with an offline tenant snapshot.
It rejects a different owner set, changed defaults, a dependency on a
retired pair, or contradictory or unknown stored intent. It reports inherited
defaults separately from tenant-level choices and records the source, target,
snapshot digests and expected revisions. Read-only `--verify` recomputes
the full report against refreshed input files and fails on drift or edited
decisions. This does not run under the live lifecycle fence. No database
writes, rollout admission, or rollback are implemented by the preview.

#### Required steps for an installed pair

1. [ ] **Inventory references.** Search the slug, crate name, type names,
   feature names, generated manifests, defaults, settings, permissions,
   receipts, pending jobs and ordinary dependents. Identify active, desired
   and rollback compositions. An ordinary dependent of a retiring slug blocks
   removal until its owning contract is migrated. Preserve immutable release,
   audit and migration history. Classify disposable fixtures separately.
2. [ ] **Specify the intent mapping before changing storage.** Apply the
   [settings decision](../../DECISIONS/2026-09-22-platform-module-settings-architecture.md).
   For AI consuming an owner port, AI owns the meaning of the integration
   choice. Modules owns static settings persistence, lifecycle claims and
   revisions. Verify that the selected settings path works for a deployment
   extension before relying on it. No second writer or independent enablement
   table. Preserve the old profile default separately from each override.

   | Source intent | New intent | When an owner disappears and returns |
   | --- | --- | --- |
   | Missing override or inherited value | Inherit the reviewed profile choice | Re-evaluate the same profile choice |
   | Explicitly enabled | Explicit on, still subject to both owners and policy | Unavailable while absent, available again when allowed |
   | Explicitly disabled | Explicit off | Stays off |
   | Conflicting destination value, unknown stored settings or missing profile evidence | Block and report the affected operation | No inferred grant or discarded data |

   Never convert a currently unavailable operation into a saved off choice.
   Exercise an inherited Media choice in both `modules.toml.example` and
   `modules.toml` and an explicit refusal in a second tenant. Re-enable
   Media and verify the two inherited results still differ.
3. [ ] **Prepare a reviewed transition.** Existing [additive preview](../../apps/server/src/modules/manifest/dependency_preview.rs)
   retains installed entries. Provide an explicit owner-approved conversion
   for a composition containing the retiring slug. Bind old and new manifest
   digests, settings revisions, exact source, lock, role artifacts and affected
   work to the existing review and [admission flow](../../apps/server/src/services/platform_composition.rs).
   Reject stale reviews, mismatched workers, unsupported topologies and
   concurrent toggles. No mutation on preview, restart or preset deselection.
4. [ ] **Bind the surviving operation and migrate tests.** Follow the row
   in [section 8.6](#86-converting-the-four-ai-integrations). Build each owner
   independently and together. Remove connector-only registration, imports,
   crate, feature, package manifest, dependencies, tests already relocated
   and current documentation in the same change. No compatibility alias,
   alternate task, parallel implementation or dual policy read/write.
5. [ ] **Reconcile every projection in the change.** Use the file map below.
   Test the selector, deployment worker and installer against the same exact
   candidate. Where Admin is embedded, verify its build attempt and asset
   inventory against that server build. Show the feature under its consumer's settings or screen when
   supported. Preserve the user's ability to turn it off without disabling
   either owner. Never count it as a third installed module.
6. [ ] **Apply through the existing lifecycle.** Before switching a live
   deployment, stop affected admissions, complete or safely settle accepted
   jobs and reconcile external results. Under the [Modules lifecycle writer](../../crates/modules/rustok-modules/src/lifecycle_writer.rs)
   fence, check claims, revisions and dormant settings. Transform canonical
   intent once with a transaction and replay-safe operation receipt. Preserve
   unrelated settings, owner data and history. Invalidate affected policy and
   UI caches through existing revision propagation. Publish the new state
   only after the admitted bundle is observed. Keep rollout blocked while
   the [deployment paths](#p1-complete-integrations-and-deployment) are unavailable.
7. [ ] **Rehearse recovery.** Interrupt before conversion, after persistence
   and before observation. Replay the same operation without duplicate writes
   or events. Reject a changed payload under the same identity. Exercise stale
   sessions, concurrent toggle, worker restart and failed rollout. Restore a
   compatible bundle and its matching intent under the same fences. If the
   previous release cannot safely read restored state, require the existing
   maintenance/recovery flow. Never promise automatic rollback from a local
   test. Resume admission only once state and release agree.

| Surface | Files to inspect and reconcile |
| --- | --- |
| Selection and defaults | All profiles in section 8.1, package `rustok-module.toml` files, [Manifest](../../crates/libs/rustok-manifest/src/) types, validation, connector rules, native build and release CLI, [catalog and preview](../../apps/server/src/modules/manifest/) |
| Cargo and execution | Workspace `Cargo.toml` and `Cargo.lock`, [server](../../apps/server/Cargo.toml), [Distribution](../../crates/modules/rustok-distribution/Cargo.toml) features and registry, [CLI registry](../../crates/utils/rustok-cli-registry/Cargo.toml), [worker](../../crates/workers/rustok-static-distribution-worker/src/job/) `native_plan.rs`, `native_server.rs` and `workspace.rs` |
| Policy and transport | Modules `definition.rs`, `policy.rs` and lifecycle writer, [installer preview](../../apps/server/src/controllers/installer.rs), CLI, GraphQL [types](../../apps/server/src/graphql/types.rs) and [queries](../../apps/server/src/graphql/queries.rs), schema, generated operations and error messages |
| Screens and guards | [Leptos dependency dialog](../../apps/admin/src/features/modules/components/composition_dependency_dialog.rs), [Next.js modules](../../apps/next-admin/src/features/modules/components/modules-list.tsx), localized labels, policy cache, API tests, task selectors, owner UI and GraphQL contracts |
| Evidence | [Module registry](registry.md), package docs, affected owner plans, [architecture checks](../../scripts/verify/), FBA evidence including Blog rich text, AI Order, Product catalog read and gRPC, Leptos package selection, CI feature and removal fixtures |

### 8.8 Final cleanup and regression tests

- [x] Remove internal automatic connector selection, build roots, dependency-
  gated exception, scaffolding, installer preview and both admin projections.
  Preserve ordinary dependency checks and Iggy delivery controls.
- [x] Replace the four stale Marketplace composition entries with explicit
  defaults for the same AI capabilities. Preserve migration evidence and
  admission guards for unresolved historical tenant intent. Manifest
  regressions reject the old declaration and pair identities.
- [ ] Run the 2,048 selections through the shared resolver and compare
  old membership minus the converted pairs to new membership. Cover
  headless, Admin only, Storefront only and both across feature selection.
  Add manual choices for each owner alone, both together, neither,
  conflicting exclusions and a required dependent. Check runtime crates,
  ports, migrations and client assets separately. Require exact membership
  on supported builds and an explicit blocker elsewhere.
- [ ] Verify installation from Core, adding presets to an existing instance,
  toggles, explicit removal, failed rollout and recovery through real entry
  points. Compare previews, applied receipts, observed versions and available
  actions across HTTP, CLI, Leptos and Next.js. A stale browser must not
  bypass server policy. Verify no unrequested provider, billing, financial,
  demo or Iggy activity.

### 8.9 Distribution owner-port migration

Keep the selected registry, build generation, provider selection and runtime
registration in [Distribution](../../crates/modules/rustok-distribution/docs/README.md).
A binding may map public request and response types, preserve their context and
combine published capabilities for the selected deployment. The owner of the data
defines and implements its reads, commands, invariants and persistence. The
consumer defines why and when it uses those operations. Use the
[AI Blog, Product and Media port examples](#public-owner-port-boundary) and
the [owner-local operations decision](../../DECISIONS/2026-12-04-owner-local-operations-and-justified-derived-infrastructure.md).
Reuse published ports first. Give a missing operation an owner-defined contract
and add it to the owner's `<owner>-ports` package when converting that boundary
to the [FBA layout](../backend/module-backend-implementation.md#remote-fba-module-layout).

The [unified FBA plan](../research/fluid-backend-architecture-unified-plan.md#first-command-through-the-selected-provider)
uses this queue for owner migrations. Keep per-binding progress here. A
verified embedded operation does not qualify a remote deployment or an
independent package. Apply the [uniform public-contract standard and convergence
gate](../research/fluid-backend-architecture-unified-plan.md#uniform-public-contract-standard-and-convergence)
to each binding. After the migration, first perform the
[mandatory second-round CodeGraph inventory](../research/fluid-backend-architecture-unified-plan.md#mandatory-second-round-codegraph-inventory)
on every in-scope owner, including completed rows; resolve newly found edges
before final uniformity of package structure, naming, API appearance and
evidence. Keep first-pass, graph-recheck and final convergence results separate
in the existing module rows and linked owner records.

#### Migration queue

The rows below track the Distribution bindings. Digital Keys and Accounting
form the first command-port pilot. Index changes follow the active Index serving
and replay plans.

| Status and binding | Current evidence | Work and acceptance evidence |
| --- | --- | --- |
| [x] Digital Keys → Accounting (embedded MVP posting pilot) | [Accounting publishes rule-based document posting](../../crates/modules/rustok-accounting/ports/README.md). [Digital Keys](../../crates/modules/rustok-digital-key/src/controllers/mod.rs) maps a tenant stock operation to the owner request and calls the selected port. [Distribution](../../crates/modules/rustok-distribution/src/lib.rs) only binds the provider. | [Reverified on SQLite and PostgreSQL](../research/fluid-backend-architecture-unified-plan.md#first-command-through-the-selected-provider): selected provider precedence, tenant and permission gates, receipt and issue, rollback and replay preserving the original journal UUID and initiator. Parallel posting passed on PostgreSQL. [Inventory journal links](#84-digital-keys-and-accounting-in-one-table) have separate acceptance evidence. [Automatic stock, explicit capture and linked refund posting](#84-digital-keys-and-accounting-in-one-table) have separate SQLite and PostgreSQL evidence. Same-currency settlement intake and explicit linked posting are verified; chargeback intake and posting share the refund cap. Confirmed recovery intake is verified. Live provider integration and recovery posting are deferred beyond the MVP; full deployment acceptance is not claimed. |
| [x] Product and Groups → Taxonomy (embedded) | [Product](../../crates/modules/rustok-distribution/src/product_taxonomy_port.rs) and [Groups](../../crates/modules/rustok-distribution/src/groups_taxonomy_port.rs) call the [embedded Taxonomy owner contract](../../crates/modules/rustok-taxonomy/src/embedded_owner.rs); [server composition](../../apps/server/src/services/commerce_provider_runtime.rs) honors the selected factory. Category scope and lock ordering remain owner decisions on the caller's transaction. | [Product evidence](../research/fluid-backend-architecture-unified-plan.md#product-and-groups--taxonomy) passed on SQLite (6/6 portable reads; 8/8 embedded binding tests, including tag reuse and caller rollback). Groups passed 2 SQLite binding tests: scoped category admission/hydration, direct tag-port ID reuse and caller rollback. PostgreSQL verifies the shared fence for competing tag batches and stale Product move rejection after a Taxonomy hierarchy commit. The focused server test executes the selected host factory before the server fallback. Keep transaction-bound writes co-located; no full deployment or remote claim. |
| [x] AI → Order (embedded read) | [Distribution](../../crates/modules/rustok-distribution/src/ai_order.rs) binds the [Order-owned tenant-wide status port](../../crates/modules/rustok-order/ports/src/tenant_status.rs) using the Modules policy/settings contracts. [Order](../../crates/modules/rustok-order/src/tenant_status.rs) rechecks the current RBAC grants and role before reading a tenant-scoped status. | [SQLite verified (2/2)](../research/fluid-backend-architecture-unified-plan.md#ai--order): tenant-wide access, own-row denial, role downgrade and revocation, cross-tenant isolation, opt-out and fail-closed composition. Actual persisted RBAC and Order projection; tenant policy is supplied by the test. No remote transport or live installation cutover. |
| [x] AI integration admission (embedded) | [Blog, Product, and Media](../../crates/modules/rustok-distribution/src/ai_integration.rs) use Modules' active-composition projection and RBAC's current-grant reader. AI owns tenant intent and tool policy; the target owners retain operation admission. | [Embedded binding acceptance](../research/fluid-backend-architecture-unified-plan.md#ai-integration-admission): inherited defaults, tenant opt-out, revoked grants and the narrower owner rules. SQLite passed (4 tests for these bindings, plus both Order regressions). The fixture supplies effective policy; no live provider or remote cutover was tested. |
| [x] Standalone Blog scheduled writes | [CLI and integrated hosts](../../crates/modules/rustok-distribution/src/static_write_admission.rs) share Auth/Modules admission on the Blog write transaction. Hosts provide their existing verified package or registry inputs; [Modules](../../crates/modules/rustok-modules/src/policy_revision_consumer.rs) decides active selection and effective enablement. | [SQLite verified](../research/fluid-backend-architecture-unified-plan.md#standalone-blog-scheduled-writes): four Distribution tests and one integrated-server test. An outbox failure rolls back the admission cursor and leaves the draft due; retry commits one publication and one event. Verified provider precedence at the CLI fallback and refusal of missing, stale or invalid serving evidence. No live deployment or PostgreSQL contention claim. |
| [x] Product and Channel → Index (embedded) | [Product adapters](../../crates/modules/rustok-distribution/src/product_index/) and [variant replay](../../crates/modules/rustok-distribution/src/product_variant_index.rs) consume Product owner contracts. The [Channel bridge](../../crates/modules/rustok-distribution/src/channel_index.rs) binds Channel replay and freshness without requiring Product. Index owns derived state and query execution. | [PostgreSQL verified](../research/fluid-backend-architecture-unified-plan.md#product-and-channel--index): replay and tombstones, locale absence, Channel identity and restartable Product relation convergence, admission before filter/order/page/count, and linked-target availability. Standalone replay does not grant remote serving; unsupported split-owner profiles remain gated. See the [Index owner-read ADR](../../DECISIONS/2026-11-08-distribution-index-owner-read-contracts.md). |
| [x] Localized records → Index (embedded contract) | [Distribution](../../crates/modules/rustok-distribution/src/localized_record_index/) binds the exact-locale owner port and composes owner freshness with Modules discovery policy. [Index](../../crates/modules/rustok-index/CRATE_API.md) owns batch persistence and stable inbox identity. | [PostgreSQL verified](../research/fluid-backend-architecture-unified-plan.md#localized-records--index): delayed refresh uses the current owner snapshot, a behind owner is refused, stale exact copies are not served, and a partial write keeps the event pending until the full batch is persisted. Remote storefront serving and deployment are not part of this acceptance. |
| [x] Inventory and Pricing → Index (non-serving contracts) | [Inventory](../../crates/modules/rustok-distribution/src/inventory_index/) supplies scoped stock and retained deletions; [Pricing](../../crates/modules/rustok-distribution/src/pricing_index.rs) supplies scoped base prices or absence. The [server sweep](../../apps/server/src/services/pricing_index_sweep.rs) binds the existing worker. [Index](../../crates/modules/rustok-index/CRATE_API.md) persists projection batches and verifies current deliveries. | [Locally verified](../research/fluid-backend-architecture-unified-plan.md#inventory-and-pricing--index): 17 Inventory tests (including 4 PostgreSQL cases), 9 Pricing PostgreSQL cases, and 3 PostgreSQL comparison and Search regressions. Stock and price freshness run before paging and exact counts; replay, tombstones, failed writes and sweep resume are covered. An old receipt no longer completes Pricing work. Separate-store comparison does not enable public serving. |
| [x] Marketplace Listing → Index (explicit publication and shadow reads) | [Listing](../../crates/modules/rustok-marketplace-listing/src/buyer_offer_source.rs) owns tenant, seller, market, Channel and current eligibility. [Distribution](../../crates/modules/rustok-distribution/src/marketplace_index.rs) binds the selected stores and maps revisioned facts; [Index](../../crates/modules/rustok-index/CRATE_API.md) owns batch persistence and exact delivery verification. | [Two PostgreSQL databases verified](../research/fluid-backend-architecture-unified-plan.md#marketplace-listing--index): native/shadow parity before sorting, pagination and exact counts; wrong scope or destination refused; batch rollback and idempotent retry; stale or withdrawn offers cannot pass using an old receipt. No new buyer-facing route, default provider, or deployment claim. |
| [x] Profiles → Social Graph (selected privacy read) | [Social Graph publishes a portable read contract](../../crates/modules/rustok-social-graph/ports/README.md); the host shares the selected provider with Profiles and notification policy. Profiles has no normal Social Graph runtime dependency. | 26 scoped tests passed: portable contract, real Social Graph SQLite owner, Profiles privacy/presentation and server selection/readiness/audience policy. Separate owner database, revocation and malformed/missing provider fail-closed behavior are covered. Native SSR compiles. No remote or full-module acceptance. |
| [x] Profiles → Taxonomy (selected tag read and co-located write) | [Taxonomy publishes bounded vocabulary snapshots](../../crates/modules/rustok-taxonomy/ports/src/lib.rs); [Distribution](../../crates/modules/rustok-distribution/src/profiles_taxonomy.rs) binds the native transaction participant to Taxonomy’s existing embedded owner. Profiles has no normal foreign runtime imports. | 53 focused tests passed (7 Taxonomy, 38 Profiles, 2 actual server selection/round-trip, 6 server policy regressions). Locale-chain parity, alias coalescing, tenant admission and rollback without a provider are covered. Native SSR and CLI content compile. No remote transaction or full-module acceptance. |
| [x] Forum → Profiles (portable mention lookup and native recheck) | [Profiles publishes bounded mention identity](../../crates/modules/rustok-profiles/ports/src/mention.rs); [Distribution](../../crates/modules/rustok-distribution/src/forum_profiles.rs) binds the Forum outgoing transaction participant to the same selected Profiles owner. Public ports no longer contain SeaORM. | 38 focused cases passed (8 Profiles including GraphQL and uncommitted-state recheck, 17 Forum relation tests, 13 server tests). Actual owner revocation, cross-tenant refusal, explicit-provider precedence, absent-owner refusal, and strict FBA layout covered. Profiles storefront, Forum storefront and Forum admin SSR compile. Native recheck is co-located; no remote write or full-Forum acceptance. |
| [x] Pricing → Channel (selected native price scope) | [Channel’s native composition](../../crates/modules/rustok-channel/src/ports.rs) supplies portable selection and co-located reference participants; [Pricing](../../crates/modules/rustok-pricing/src/channel_runtime.rs) receives them from the selected host, never constructs a Channel owner in its default native runtime. | 206 scoped tests passed, including Pricing owner/port, host selection and 96 Commerce pricing cases. Four native SSR packages and the existing Pricing service profile compile. Missing scoped provider and invalid batch predecessors refuse writes/events. Existing service-only Channel root dependency and other native seams remain; this verifies the internal native binding, not independent deployment. |
| [x] Pricing → Region (runtime cutover) | [Region ports](../../crates/modules/rustok-region/ports/src/lib.rs) supply the chosen read owner and a generic borrowed-transaction currency capability. No production Region runtime dependency remains in Pricing. | 107 executed owner tests plus one host selection regression, strict Clippy, selected server and four SSR consumers, service profile and Commerce/Distribution test compilation passed. One existing Region PostgreSQL test remains ignored; remote transaction evidence remains separate. |
| [x] Pricing → Product (reverse lifecycle and native SKU reference) | [Product ports](../../crates/modules/rustok-product/ports/src/pricing_lifecycle.rs) publish the generic Pricing lifecycle and selected native structural reference. Reverse adapter no longer imports Product runtime; scope proof precedes price IO in the caller snapshot. | 715 executed Rust tests, strict Clippy, server and four SSR profiles, Commerce/Distribution/Pricing Admin test targets, existing service/process-test and PostgreSQL migration smoke compilation passed. Forward Pricing runtime remains; no external transaction claim. |
| [x] Pricing → Product (direct price commands and selected revision) | [Product ports](../../crates/modules/rustok-product/ports/src/pricing_lifecycle.rs) carry the native SKU lock and exact last unscoped PriceUpdated revision cause, without direct Product runtime imports in Pricing commands/scope. | 718 Rust tests (99 Commerce Pricing), 17 source-contract tests, strict Clippy, Commerce server/four SSR, service and consumer test-target compilation passed. Canonical write facade, mixed scoped/unscoped event cause, missing/foreign provider and real Outbox rollback verified. PostgreSQL refresh-ledger test compiles; execution requires an isolated DB. Catalog/replay and Index runtime dependencies remain. |
| [x] Pricing → Product (catalog/replay, named snapshot and runtime cutover) | [Product ports](../../crates/modules/rustok-product/ports/src/pricing_lifecycle.rs) carry selected catalog/identity and native transaction capabilities; pure validators stay in the contract package. Native preview explicitly scopes tenant; Distribution selects the trusted Product-owned Index SQL in the original fence. Pricing server/service normal/build graphs exclude Product runtime; dev fixture only. | 812 executed Rust tests (497 owner, 10 runtime, 223 Commerce, 31 GraphQL, 51 Admin), 102 source-contract and five inventory tests passed. Strict Clippy, server/four SSR, service, affected consumer test targets and checkout migration smoke compile. PostgreSQL named snapshot and Index baseline tests compile; execution needs an explicit isolated database. Service-only Channel remains. |
| [~] Product ↔ Brand (native admission and deletion lifecycle implemented) | [CodeGraph audit and accepted Brand ADR](../../crates/modules/rustok-product/docs/implementation-plan.md#cross-owner-public-contract-inventory--2026-12-23-codegraph-audit). Previous Product write accepted random Brand IDs without a Brand store. Native Product now requires selected Brand reference proof in its own transaction. | Native admission: selected pure Brand reference port verifies exact active tenant identities and refuses unavailable/unknown/foreign Brand. Native deletion: required sealed lifecycle delivery selects Product-owned cleanup, deterministic primary, revision and Index refresh. Commerce directory/read and commands now select portable Brand capabilities; native FFA compatibility, legacy dangling-link repair and remote lifecycle remain. No hard dependency cycle. |
| [~] Inventory Admin / Product Admin / native storefront → selected Product | Existing Product catalog list/detail/facets ports; CodeGraph confirms Inventory Admin builds a local CatalogService and Product Admin bypasses selection for list/facets. | Native Inventory Admin list/detail and Product Admin list/facets now use the selected pure ProductCatalogReadPort binding, with no local CatalogService construction. Inventory Admin normal manifest imports only Product ports. Remaining: native storefront fallbacks and detached/remote behavioral parity. |
| [x] Product Bundles and Product Relations → Product native references | CodeGraph confirms direct Product SQL helpers for Product existence, SKU parent and source Product lock. | Selected ProductStructuralReferencePort shares the actual caller transaction. Retains native FKs, source lock/reload, reorder and receipt semantics. Relation storefront Product reads import pure DTOs. Pricing quote declaration and cross-owner FK lifecycle reconciliation remain separate. |
| [x] Marketplace Listing → Product (pure identity and activation admission) | Existing Product catalog read through owner-root reexport; receipt-bound create stores projection Product ID, missing exact returned identity correlation. | Selected ProductVariantIdentityReadPort checks exact draft identity; separate selected ProductVariantPublicationReadPort checks exact parent/Channel and current publication on activation and eligibility. Receipt replay precedes owner IO. Retained Listing state stays independent; fresh reads refuse withdrawn/deleted SKU. PostgreSQL lifecycle, competing owner row lock, two-store comparison and buyer scope verified; 555 Rust successes, 207 source checks, opt-in server/SSR compile. No distributed lock, gRPC publication operation or new serving route. |
| [x] Marketplace Listing and Marketplace root → Seller (portable contracts and selected native revision) | Seller declarations were in the owner root; Listing directly invoked native Seller SQL revision helper and root/admin linked Seller runtime. | New pure package contains owner read/command/operational and native revision declaration; Listing, Marketplace root and Admin SSR consume it. Explicit selected revision in Distribution and combined Index snapshot retains Seller fence. Static lint now discovers profile-only owners without changing deployment selection. Verified 149 ordinary Rust + 3 PostgreSQL cases, 5 tool cases and 225 source cases plus 5 Rust guards; full Marketplace server/SSR compiled. No Seller runtime resolved in Listing, Marketplace root or Seller SSR. |
| [x] Marketplace root, Admin SSR and Distribution → Listing | Listing declarations were in owner runtime; Distribution called native implementation functions. | [Portable Listing ports](../../crates/modules/rustok-marketplace-listing/ports/Cargo.toml) publish administrative and buyer match operations and transaction-generic observation capability. Composition selects the native Listing/Seller participant; returned exact scope and identities are validated before Index effects. Distribution retains owner runtime only for module registration/composition. 138 Rust cases incl. 3 PostgreSQL, 54 source tests and five Rust guards passed. No remote lock or new serving route. |
| [x] Marketplace, Commission, Balance and Commerce → Allocation | Owner DTOs and ports were exported by the runtime; Commission and Balance created independent Allocation owners and checkout composed three local adapters. | [Pure Allocation contracts](../../crates/modules/rustok-marketplace-allocation/ports/Cargo.toml); selected native process runtime at server composition, Commission directly consumes Allocation read, Balance consumes Commission read; checkout uses the same selected commands across HTTP and GraphQL. Malformed financial batch is refused before assessment receipt. No Allocation owner root in normal/build consumer graphs. 106 scoped Rust cases including two PostgreSQL, 70 source mutation tests and strict FBA passed. |
| [x] Marketplace, Balance and Commerce → Commission | Commission DTOs and read/command traits were exported through the runtime. Ledger and checkout verified partly different assessment properties. | [Portable Commission contracts](../../crates/modules/rustok-marketplace-commission/ports/Cargo.toml); server selects the same Commission read/command pair, with explicit replacement supported. Canonical validation refuses foreign tenant/order, repeated identities, reversed assessment, invalid rule revision or inconsistent minor units; checkout correlates each assessment to its exact allocation before checkpoint. Owner rule calculation remains authoritative. 104 scoped Rust tests incl. two PostgreSQL and 94 source mutation cases passed. |
| [x] Commerce / Product UI → Product schema and media; Product → Shipping Profile, Media (published declarations and selected native schema) | [Product schema](../../crates/modules/rustok-product/ports/src/schema.rs), [Media](../../crates/modules/rustok-product/ports/src/media.rs), and Shipping Profile contracts are ORM-free. Native Product Admin directory/effective-form/value reads and eleven schema writes now use selected owner ports instead of constructing a service. | Existing receipt keys and owner transactions retained; no new gRPC methods or independent owner deployment claim. Commerce still has other Product runtime calls. |
| [x] Product → Taxonomy native transaction and Category Image admin (selected declaration) | [Product Taxonomy public collaboration](../../crates/modules/rustok-product/ports/src/taxonomy.rs) takes caller-chosen borrowed handles and typed errors; [Category Image admin port](../../crates/modules/rustok-product/ports/src/category_image.rs) is selected after final host policy/Media composition. | Native alias and Distribution implementation keep existing transaction, owner revision, identity, retention and permission semantics. GraphQL and SSR no longer invoke local Product image helper. No remote RPC or retention deployment claim. |
| [x] Cart / Pricing / Product SSR → selected Product read/proof and checkout capabilities | Cart add/decrement share selected Product, Pricing and Inventory ports; Pricing Admin receives Product read/proof bindings, Pricing/Product Storefront selected Pricing read. All five UI-local Product fallback constructors removed. | Three native UI package direct Product-runtime dependencies removed; Cart also uses pure Inventory ports. No change to mounted checkout receipts or detached owner test fixtures. Commerce runtime carrier remains open. |
| [x] Commerce / Order / Product Admin → selected catalog command, schema, Media and checkout read ports | Host publishes authoritative optional Product bindings after owner composition. REST/GraphQL/native Order share a single checkout Product read port; Order Storefront normal/build no longer directly imports Product runtime. | Fresh checkout requires Product and Inventory; exact completed receipt recovery keeps its existing Cart and journal admission. Commerce read runtime carriers, compatibility construction and public error reexports stay open; no new remote transaction claim. |
| [x] Commerce / Product Storefront → selected public catalog read and Cart/Pricing capabilities | [Product storefront ports](../../crates/modules/rustok-product/ports/src/storefront_catalog.rs) publish filtered lists, legacy HTTP lists and stock-hydrated detail. Commerce mounted state no longer requires concrete Product runtime; selected structural proof, Pricing read/write, Product reads and Inventory availability replace consumer-side factories. | Explicit None blocks fresh owner operations. Empty Cart context requires no quote; nonempty Cart is repriced under selected authority before one owner command. Pricing read/write declarations remain in the Pricing root; detached compatibility, runtime DTO/error and other owner dependencies remain open. |
| [x] Pricing portable read/write contracts and Relations consumer | [Pricing ports](../../crates/modules/rustok-pricing/ports/src/contracts.rs) publish the existing 8 reads and 4 writes with canonical DTOs, error presentation and identical owner reexports. Product Relations and three storefront UI packages replace direct Pricing runtime deps; Pricing Admin uses selected metadata/quote/preview/list. | Base and gRPC-client port trees are owner-runtime/ORM-free; actual native owner writes/transactions remain unchanged. Same-owner Pricing Admin runtime writes, list and lifecycle, Commerce detached construction and Distribution Index native collaboration remain open. 168 scoped Rust tests (one existing PostgreSQL Relations case ignored), 30 source mutation tests, pure Cargo trees, and table/remediation gates passed. Final locked default server and affected SSR profiles compiled in 3m 58s. |
| [x] Pricing Admin → selected public read/write capabilities and Price List lifecycle declarations | [Pricing ports](../../crates/modules/rustok-pricing/ports/src/contracts.rs) add bounded Admin listing; four native Admin write paths select the existing writer, with Price List rule admission and result projection in the owner transaction. Existing Price List lifecycle declarations/DTOs are portable. | SSR normal/build has no Pricing/Product runtime. The later selected native Pricing command guarantee row covers durable receipt/CAS and operational Price List facts; no new remote or lifecycle CRUD route. 174 scoped Rust tests, 33 source mutation tests, docs and architecture gates passed; default server/native SSR compilation passed (3m 48s). |
| [x] Pricing public durable commands and operational Price List policy facts | Four write-port operations admit an exact shared owner receipt and complete it with the native mutation/Outbox. Optional expected state CAS under existing locks; scope proves child SKU tenants with nonlocking selected Product reference. GraphQL explicit caller key supports retry and keyless legacy calls get distinct identities. | Typed rule/scope policy events, no synthetic base-price Index event; current Index tracks only base price and contextual quotes read active policy. Generated digest and 18 source checks passed; shipped PostgreSQL 16.13 base-revision trigger verified list policy/no-op/rollback separation. 377 scoped Rust tests passed: 105 Commerce Pricing, 31 Pricing GraphQL parity, 27 Commerce pricing unit, 99 owner, 3 ports, 112 Events/canonical. Real SQLite Outbox receipt/CAS/release/foreign SKU and GraphQL key behavior verified; three broad source failures reproduced on pre-change HEAD. Locked default server/SSR compilation passed; pure base/gRPC-client ports graph. Remote writes, unmounted lifecycle CRUD events, monotonic revision/ABA and future contextual cache delivery remain open. |
| [x] Commerce → Product Relations selected public read/write and recommendation contracts; native Product FK order guarantee | [Relations ports](../../crates/modules/rustok-product-relations/ports/src/lib.rs) preserve tenant, receipt identity and selected Product/Pricing owner admission. Public dense ordinal survives a target FK cascade without inverse locks or removing native FKs. Commerce mounted and detached paths consume explicit Relations ports only; direct Relations runtime dependency is removed. | New strict layout passed; 24 scoped Rust tests (including mounted Commerce), 52 source mutation tests and pure/dependency graphs passed. Default native server/SSR compilation passed (3m 54s). No remote or browser execution claim. |
| [x] Commerce → Product Bundles selected public read/write and native FK lifecycle | [Bundle ports](../../crates/modules/rustok-product-bundles/ports/src/lib.rs) publish four reads and five durable commands with canonical DTOs, deployed key framing and typed errors. Commerce no longer imports Bundle runtime and selects host providers without fallback. | Strict layout, pure Cargo graph, 54 source-mutation checks and locked inventory pass. Auth/Channel merged main inventory synchronized separately. 26 scoped Rust tests including mounted Bundle/Relations and SQLite FK/replay passed; four old PostgreSQL tests ignored. Broad Commerce after adapting the Channel fixture: 381 passed, five pre-existing failures reproduced in the previous binary. Both merge conflict sets resolved. Locked default server/SSR and Commerce GraphQL parity target compiled; merger-only SSR dependency and Forum heading ownership fixes preserved UI behavior. No PostgreSQL, remote or browser execution claim. |
| [x] Commerce Collection membership native lifecycle and scope | [Commerce migration](../../crates/modules/rustok-commerce/src/migrations/m20261224_000001_enforce_collection_membership_tenant.rs) fences the same tenant on both parents and retains native Product and Collection cascades; no production membership writer or serving projection found. | Isolated PostgreSQL and SQLite executed the migration SQL, including legacy-invalid rollback, insert/update and parent tenant reassignment refusal, both deletion cascades, valid backfill, downgrade/reapply. Commerce migration-only Rust suite passed 4/4, including two new lifecycle regressions. Distribution remains a read-only comparison; updated federated test not rerun. No new portable package, event, deployment or remote transaction claim. |
| [x] Commerce → Brand selected catalog and command capabilities | [Brand ports](../../crates/modules/rustok-brand/ports/src/lib.rs) publish seven catalog reads and three receipt-bound commands, canonical DTOs, scoped key and Media logo validation. All nine Commerce read paths select Brand; normal/build dependency on Brand runtime is removed. | Authoritative optional host slots; explicit detached reference proof; exact tenant/id/slug/batch scope; bounded provider calls. Native receipt and lifecycle Outbox completion share the mutation transaction. Optional GraphQL caller key preserves current clients; only stable explicit keys replay across requests. Pure Cargo graphs, strict FBA and 15 source-guard cases passed. 25 scoped Rust tests passed, including actual selected Commerce and PostgreSQL 16.13/SQLite receipt, actor, Outbox rollback and Product reference proof. Three unrelated broad source guards fail on pre-change HEAD. Locked default server/SSR compilation passed. Native host composition source regression authored; selected Commerce GraphQL integration executed. No remote or FFA parity claim. |
| [x] Pricing standalone → Channel runtime residual | CodeGraph traced the read-only storefront card-price operation to the existing ActiveChannelSelectionPort. Standalone selects the Channel-owned narrow co-located reader from [rustok-channel-embedded](../../crates/modules/rustok-channel/embedded/README.md); Channel runtime uses the same implementation. No reference/write participant or Channel owner root in Pricing normal/build profiles. | Strict Pricing FBA passes (23/30 reviewed); 208 scoped Rust tests passed including SQLite, PostgreSQL 16.13 schema-shadow/tenant/activity/ambiguous-selector cases, and actual Pricing process rejecting invalid Channel before the Product RPC and timing out safely after active admission. 53 source checks, locked production-only standalone binary check and architecture/docs gates passed; full Product/Pricing positive cross-process fixture still requires the real Product binary. No remote Channel transport or separate storage claim. |
| [x] Commerce → Region and Tax compatibility residuals | CodeGraph confirmed Region DTO/reader reexports, detached native GraphQL Pricing/Cart composition, journaled checkout and the legacy checkout file included by the mounted runtime. Native Fulfillment SSR also rebuilt Region/Tax in a shipping-only constructor, bypassing host selection. | Normal/build Commerce graph excludes both roots. Mounted/detached/native selection and deadline/atomicity verified: 635 scoped Rust successes including real PostgreSQL 16.13 checkout compensation rollback/retry; 40 source mutation checks and architecture/docs gates. Three unrelated broad failures reproduced on prior executables. Locked default server/native SSR and two provider test targets compile (14m02s); server-specific test execution remains open. |
| [x] Commerce → Channel runtime residual | CodeGraph traced saved Cart active-selection checks, Inventory reservation and Order creation, detached Pricing/Product compatibility and Shop routes. Portable route grammar now lives in Channel ports, shared tenant-slug validation in pure API. | Constructors are unbound until composition selects the active identity reader; journaled checkout retains selected legacy authority. Detached Pricing explicitly receives native participants, not a reconstructed Channel service. Shop route response/deadline verification added. 1,275 scoped Rust successes including isolated PostgreSQL 16.13 checkout rollback/retry; three previously reproduced unrelated broad failures unchanged. Normal/build Commerce graph excludes Channel; portable Channel graphs, 56 source regression cases and architecture/table/docs gates passed. Locked default server/native SSR compile passed (14m05s); the new server selection unit regression is authored but not executed. |
| [x] Commerce → Pricing runtime residual | CodeGraph traced detached GraphQL read/write factories and both detached Product catalog collaborators; mounted/HTTP already used selected ports. | Move Pricing runtime to development fixtures only. Detached typed optional read/write slots and the existing native Product-owned Pricing participant are selected independently; no Pricing factory or Channel/Region reconstruction in Commerce. Normal/build graph excludes Pricing. 668 scoped Rust successes including PostgreSQL 16.13 checkout compensation. Both new raw-schema selection and Product lifecycle cases passed, with receipt replay after owner withdrawal. Three previously reproduced unrelated broad failures unchanged. 69 source regression cases; pure graphs and architecture/table/docs gates passed. Locked default server/native SSR compile passed (3m45s). |
| [x] Commerce → Tenant runtime residual | CodeGraph traced StoreContextService tenant/locale-policy factories and legacy Shop route settings. The existing Tenant contracts now live in the portable Tenant ports package; the host selects the exact pair and the existing module-control-plane settings reader. | 737 scoped Rust successes including isolated PostgreSQL checkout rollback/retry, 85 source regression cases and 24/31 strict FBA. New address and payment preparation refuse withdrawn Tenant; historical payment reuse remains available. Normal/build Commerce graph excludes Tenant. Three previously reproduced unrelated broad failures unchanged. Locked default server/native SSR and migrated schema smoke target compile passed (17m29s); smoke target not executed separately. |
| [x] Commerce → Product catalog capability selection (phase 1) | CodeGraph traced detached Product catalog read/write factories, Product DTO/error and request grammar, REST/GraphQL schema/list/detail and detached journaled checkout. | Select explicit optional portable capabilities; no fallback to a concrete Product runtime. Composition root retains native Pricing/Inventory collaborators; journaled checkout retains the exact selected Product/Inventory ports. Product ports owns reusable query/channel visibility grammar, safe error policy and optional media presentation. 1,087 successful Rust tests including isolated PostgreSQL 16.13; 117 source regressions, pure graphs, table/dependency/docs checks passed. Three unchanged pre-existing Commerce cases fail. Locked default server and native SSR check passed (8m52s); independent server selection regression authored but not run. |
| [x] Commerce → Product native Inventory transaction cutover | CodeGraph traced cancellation/compensation, return restock and shipment. Native Inventory reference selected at host, optional withdrawal wins; Product owner root is dev-only. | Same borrowed transaction, SKU/tenant and stock-provenance checks retained. Missing proof refuses tracked fresh cancellation/return before financial effects. Normal/build Commerce standard and marketplace-financial graphs exclude Product even transitively. 938 scoped Rust successes (including four PostgreSQL 16.13 cases), 144 source regressions, dependency/table/docs and 24/31 strict FBA passed. Three unchanged pre-existing Commerce failures; locked default server/native SSR check passed (3m15s). |
| [x] Product named Search native snapshot | Product port owns the generic borrowed-transaction named Search capability and admitted session; Search axis DTOs are pure. Distribution no longer transports CatalogService or reconstructs Product pricing proof; host selects Channel. | Preserve named audience, same snapshot, one Channel check per owner batch, bounded SKU axis/price/stock proofs, and exact freshness. 654 regular Rust cases, 3 actual PostgreSQL 16.13 scenarios, 128 source cases; sparse load preserves bounded Channel reads. No remote transaction or new serving endpoint. |
| [x] Product native host/migration/lifecycle residuals | [Audit inventory](../../crates/modules/rustok-product/docs/implementation-plan.md#cross-owner-public-contract-inventory--2026-12-23-codegraph-audit): service-only Events and migration-only Flex are deliberately retained; Index comparison has no serving caller. Foreign FK lifecycle regression covers public Product commands and surviving Bundle/Relations/Collection reads, receipt replay and final Outbox refusal. Commerce comparison composes the Product-owned native candidate facts. Verified: 553 regular Rust, 7 actual PostgreSQL 16.13 cases, 188 source-contract tests. One pre-existing Commerce metadata fixture remains unrelated. | Preserve native FK/receipt integrity, Product Index refresh evidence and no invented cross-DB transaction claim. |
| [x] Blog → Channel (selected native reference and read) | [Channel ports](../../crates/modules/rustok-channel/ports/README.md) replace implicit native Channel construction in Blog; native transactional references remain selected at composition. | Commit `c117129b72`; scoped tests and native/CLI builds recorded in [Blog plan](../../crates/modules/rustok-blog/docs/implementation-plan.md). No independent deployment claim. |
| [x] Blog → Comments (portable thread consumer) | [Comments ports](../../crates/modules/rustok-comments/ports/src/thread.rs) carry the selected thread contract without owner-runtime imports. | Commit `5a89e324d9`; scoped native and consumer evidence in [Comments plan](../../crates/modules/rustok-comments/docs/implementation-plan.md). Other Comments integrations remain separate. |
| [x] Blog and Forum → Content (portable richtext policy) | [Content-owned richtext](../../crates/modules/rustok-content/richtext/) supplies policy/schema without pulling the Content runtime. | Commit `1cf03ad8c8`, 700 scoped Rust tests passed; one opt-in Blog case ignored. Selected server, SSR, CLI and exact browser schema/profile generation verified in [Content plan](../../crates/modules/rustok-content/docs/implementation-plan.md). |
| [x] Blog and Forum → Reactions (portable subject contract) | [Reactions ports](../../crates/modules/rustok-reactions/ports/src/provider.rs) retain terminal Blog and reversible Forum subject semantics. | `af6dea34f4`, 617 scoped tests plus four real selected host cases on merged main, including PostgreSQL apply/replay/repair/cleanup. See [Reactions plan](../../crates/modules/rustok-reactions/docs/implementation-plan.md). No remote delivery claim. |
| [x] Cart → Fulfillment (selected shipping projection) | [Fulfillment ports](../../crates/modules/rustok-fulfillment/ports/src/lib.rs) and the host-selected Cart runtime preserve owner availability, shipping money and atomic rollback. | `a00ae0fe40`, 108 scoped tests; server and five SSR libraries compile. See [Cart plan](../../crates/modules/rustok-cart/docs/implementation-plan.md). |
| [x] Cart → Region (portable policy and co-located transaction) | [Region ports](../../crates/modules/rustok-region/ports/src/lib.rs) and the native borrowed transaction adapter preserve the exact writer snapshot. | `86861b08e1`, 132 scoped tests including real PostgreSQL and two selected host tests; server and SSR compile. No remote write snapshot claim. |
| [x] Cart → Tax (selected portable calculation) | [Tax ports](../../crates/modules/rustok-tax/ports/src/lib.rs) replace Cart's final foreign runtime dependency. Explicit compatibility composition remains in Commerce. | `d39ec876a1`, 133 scoped tests, strict Cart/Tax FBA, server and five SSR libraries compile. Request/result validation and rollback over selected malformed or stalled providers verified. |
| [x] Inventory → Product (selected availability policy read) | [Product publishes a narrow portable reference](../../crates/modules/rustok-product/ports/src/inventory_reference.rs). Inventory consumes it before reading its own stock; the selected Product runtime supplies the capability and absence fails closed. | 139 Inventory library tests passed, including live Product tenant/parent proof, refreshed policy, selected reader without Product tables, channel stock, denial, timeout and absent/foreign provider. This is nonlocking availability only. |
| [x] Inventory → Product (selected native transaction and reverse lifecycle) | [Product ports](../../crates/modules/rustok-product/ports/src/inventory_lifecycle.rs) own the stock lifecycle declaration; selected transaction proof for quantity and reservations uses the existing owner lock in the caller transaction. | 143 Inventory + 26 Product ports tests passed; selected Commerce server and Inventory Admin SSR compiled. No external transaction claim. |
| [x] Inventory → Product (native deletion, history and reverse stock reads) | [Inventory](../../crates/modules/rustok-inventory/docs/implementation-plan.md) now uses native Product parent proof, bounded cursor, whole-set deletion lock and selected stock projection proof. Legacy physical writers use the explicit native compatibility binding. | 144 Inventory + 26 Product ports tests and 46 source-contract tests passed; Commerce server/Inventory Admin SSR compiled. No remote transaction claim. |
| [x] Inventory → Product (runtime cutover) | Native owner selection is explicit at composition roots and normal/runtime manifest imports only Product ports. The unused generic database fallback has been retired; native transaction and ordinary reads require an explicitly supplied capability. | 170 owner/ports tests, 46 source-contract cases and strict FBA passed. Commerce server, Inventory Admin and Cart Storefront SSR compiled; Commerce, Distribution and two migration smoke test targets type-checked. Remote transaction proof remains separate. |


The `ai-translation` branch in [Distribution registration](../../crates/modules/rustok-distribution/src/lib.rs)
already binds a [provider factory](../../crates/modules/rustok-ai-translation/src/lib.rs)
to the [Translation-owned contract](../../crates/modules/rustok-translation/src/machine.rs).
Use it when checking how small a registration can be. Any provider package
consolidation belongs to the [Translation provider plan](../../crates/modules/rustok-ai-translation/docs/implementation-plan.md).

#### Cutover for each binding

1. Start at `build_runtime_extensions` and any direct host caller. Record Cargo
   features, runtime providers, tenant gates, the existing owner ports and both
   the normal and missing-provider behavior. Include worker or transport entry
   points when the binding has them. Capture the current behavior through those
   entry points before editing it.
2. Classify each read, write, permission check, event, transaction and projection
   by owner. Extend the smallest applicable owner contract, document who can
   call it and wire it into the same path in the same change. A shared database
   snapshot or caller transaction must be part of the documented embedded
   contract. A separate provider must prove equivalent behavior for the
   deployment it advertises. Review new architectural exceptions through the
   applicable ADR before changing the runtime.
3. Reduce the Distribution binding to selection, registration and public DTO
   adaptation. Delete replaced calls and duplicate rules after verification.
   Preserve ordinary required dependencies. For optional pairs, keep their
   availability derived from the selected and tenant-enabled owners and any
   explicit feature setting. A binding adds no independently installed module.
4. Test required and optional configurations separately. For an optional pair,
   test both present, either present alone and neither present, plus a tenant
   with one owner disabled. For a required pair, verify dependency enforcement.
   Check positive, denied, retry and rollback outcomes where the operation
   supports them. Run scoped tests for the owners and Distribution under the
   actual feature flags, then `python3 scripts/architecture_dependency_guard.py`.
   Exercise the same capability over a remote port when it is advertised. For
   PostgreSQL freshness work, include the relevant concurrent and delayed-event
   fixtures and compare rows, order, next page and exact count.
5. Update the affected owner docs and record the tested profile and entry point
   in this queue. Close a row once every caller uses published contracts and
   Distribution holds only the selected wiring. Identify explicitly any
   remaining topology gate and its acceptance criterion.

Use the [owner SQL read boundary pattern](../standards/logic-hygiene-patterns.md#pattern-24-owner-sql-read-boundaries-p-owner-read-boundary)
to distinguish reviewed owner SQL composed within one snapshot from SQL that
depends directly on a foreign owner's storage model. Check for public owner
runtime imports and registration paths as well as raw SQL when expanding this
source inventory.

### 8.10 Optional integrations in owner editors

Use the [canonical UI contract](../UI/module-package-architecture.md#optional-integrations-inside-module-editors).
Registry and owner-port tests prove backend composition. A separate mounted
editor check proves that the user sees the controls at the right time.

| Work | Current behavior | Acceptance |
| --- | --- | --- |
| [ ] AI controls in Product, Media and Blog | The [AI admin surfaces](../../crates/modules/rustok-ai/docs/README.md#ui-packages) run Product copy, Media image and Blog draft jobs. Product and Media currently lack the corresponding owner-editor entrypoints. | Mount localized copy generation in Product, image generation in Media and draft generation in Blog. Use the existing task and owner ports in Leptos and Next.js. Bind the current tenant, locale and a target ID when the task requires one. Check `product_catalog`, `media_images` and `blog_drafts` independently. A denied or disabled integration makes zero inference calls and owner writes. Existing copy, assets and manual editing remain available. |
| [ ] SEO sections in owner editors | A shared Leptos widget exists. Current editor mounts and Product Next's local fields leave visibility and common-contract gaps. | Complete the [SEO owner editor cutover](../../crates/modules/rustok-seo/docs/implementation-plan.md#owner-editor-cutover). Pages, Product, Blog and Forum host their own section. SEO supplies the explicit overrides and shared behavior. Preserve saved metadata and the owner fallback while reconciling older write paths. |
| Digital Keys reference | Both clients conditionally mount the Accounting workspace below the inventory and require Flex for journal annotations. [Leptos](../../crates/modules/rustok-digital-key/admin/src/ui/leptos/mod.rs) and [Next.js](../../apps/next-admin/packages/digital-key/src/page.tsx). | Keep base inventory, receipt and issue independent. The [inventory-grid integration](#84-digital-keys-and-accounting-in-one-table) has its own acceptance. |

For each optional editor integration, verify selected and authorized, optional
owner absent from the build, disabled for the tenant, explicit opt-out where
supported, and missing caller permissions. Exercise stale open editors and a
tenant switch. After re-enable, read the same saved values. Check that base
editing works in every case and that denial produces zero integration writes.
Run the matrix in both clients against the same effective policy and include a
direct request to prove server enforcement. Use the lifecycle scope each
module actually supports. AI currently has a deployment-wide runtime with
tenant integration decisions, as defined in the [presets ADR](../../DECISIONS/2026-12-08-module-presets.md).

## 9. Verification and handover

Run the relevant checks below from the repository root. These are execution
instructions. The [dated review](#composition-review-on-2026-12-12) lists
the evidence already collected. Capture failures before changing guards.

**Inventory and composition**

```sh
rg -n 'automatic_connector|ai[_-](order|blog|product|media)[_-]connector|native-default-connectors|is_dependency_gated_connector' \
  --glob '!*.md' --glob '!target/**'
cargo test --locked -p rustok-manifest --lib --bin rustok-release-composition
cargo test --locked -p rustok-modules --no-default-features --lib presets::tests
cargo test --locked -p rustok-distribution --lib ai_
node --test scripts/ci/modules-manifest-features.test.mjs
node scripts/ci/modules-manifest-features.mjs --check
python3 scripts/verify/test-native-module-removal-matrix.py
npm run verify:manifest
```

**Pilot and pair checks**

Run each existing connector test suite before removing that crate.
In the same change run its relocated tests under the
surviving owner with the appropriate features. Check the number and names
of tests executed. A filter matching zero tests is a failure.

```sh
cargo test --locked -p rustok-distribution --lib --no-default-features \
  --features mod-digital_key,mod-accounting digital_key_accounting_tests
node scripts/verify/verify-ui-digital-key-grid.mjs
npm run verify:ui:grid-parity
npm run verify:blog:admin-boundary
npm run verify:forum:admin-boundary
cargo test --locked -p rustok-ai --features server --lib direct::tests
cargo test --locked -p rustok-distribution --features mod-ai,mod-order --lib ai_order
cargo test --locked -p rustok-distribution --features mod-ai,mod-blog,mod-product,mod-media --lib ai_
npm run verify:server:ai-optional-dependency
npm run verify:ai:fba-baseline
npm run verify:ai-product:fba
npm run verify:ai-media:fba
npm run verify:blog:ai-richtext-boundary
```

### Checks before moving Blog

Verified on 2026-12-12 against the working tree based on `e3677a0d77`.
These checks previously passed their fixtures while failing on the checkout.
Run the real guard and the fixtures together.

- [x] **Optional Admin packaging.** The [Blog Admin guard](../../scripts/verify/verify-blog-admin-boundary.mjs)
  checks the optional dependency and its selection by `ui-blog`. The
  `csr`, `hydrate` and `ssr` modes forward their matching weak features.
  All 25 fixtures passed, including missing forwarding and forced selection.
- [x] **Editorial writer location.** The [rich-text guard](../../scripts/verify/verify-blog-ai-richtext-boundary.mjs)
  and [evidence](../../crates/modules/rustok-blog/contracts/evidence/blog-ai-richtext-boundary.json)
  now check the draft-only command in [editorial.rs](../../crates/modules/rustok-blog/src/services/post/commands/editorial.rs)
  and its scheduling, version and draft checks in [commands.rs](../../crates/modules/rustok-blog/src/services/post/commands.rs).
  All eight fixtures passed, including missing writer, bypassed draft-only
  command, missing schedule fence and attempted publication. Move the
  connector-specific paths when migrating Blog.

```sh
npm run verify:blog:admin-boundary
npm run test:verify:blog:admin-boundary
npm run verify:blog:ai-richtext-boundary
npm run test:verify:blog:ai-richtext-boundary
```

### Evidence for each completed operation

Also run scoped checks for changed owner packages, the actual Installer,
worker, GraphQL and CLI paths, mounted client behavior, PostgreSQL lifecycle
and recovery. Use [the verification guide](../verification/README.md).
Run `python3 scripts/architecture_dependency_guard.py` on boundary changes,
`npm run verify:docs`, `npm run verify:adrs` and `git diff --check`.
Update commands and test names here as their old targets disappear.

For each conversion append evidence here using this format. Keep an open
MP gate for missing runtime, client or rollout evidence.

| Date and main SHA | Operation and MP stage | Before → after modules, crates and features | Saved intent and work reconciled | Commands, test counts and observed results | Blocker or next action |
| --- | --- | --- | --- | --- | --- |
| 2026-12-12, `d567218be3` | Baseline for MP-02/03/05 | Four AI pair modules and four pair crates remain | No conversion performed | Metadata counts in section 8.1 | P0, decision and behavior tests pending |
| 2026-12-12, `fed529456d` | MP-02/03/05 recheck | Four pairs remain. Stock membership changed independently to 70. | No conversion performed | 23 Manifest library tests, 5 of 6 release CLI tests, 8 feature tests and 7 removal tests passed. See [selector results](#native-selector-recheck). | Repair the 14-owner expectation, the six tenant-default edges still rejected by `verify:manifest`, embedded Admin selection and [two Blog checks](#checks-before-moving-blog). |
| 2026-12-12, `e3677a0d77` | MP-02/03/05, [AI Order embedded read](#ai-order-worked-example) | Stock 70 → 69, AI pair modules and crates 4 → 3, one pair feature removed from each of server and Distribution | Shipped defaults preserved. No live conversion. Old compositions and unresolved rows block enrichment. | All 2,048 source sets compared. 22 direct, 11 AI Order, 2 Distribution, 30 manifest, 16 xtask and 10 remaining connector tests passed. `verify:manifest` validated 69 packages. | Verify mounted clients and worker settings, PostgreSQL, reviewed transition and rollback. The next row records the three follow-up source conversions. |
| 2026-12-12, `e3677a0d77` | MP-02/03/05, [Blog, Product and Media](#remaining-ai-pair-conversions) | Stock 69 → 66. Three pair crates and their features removed. | Source profile defaults preserve prior intent. Unresolved installed state blocks the corresponding binding. | Compared all 2,048 source sets and all 16 pair feature trees. Stock manifest validation passed. | Reviewed installed transition, rollback, PostgreSQL and Media acknowledgement recovery remain open. |
| 2026-12-13, `e3677a0d77` | MP-05, [public owner ports](#public-owner-port-boundary) | Blog and Media publish narrow owner contracts. Product keeps its existing ports. | Media commits its import receipt with the asset and initial translation. The original request replays to the same IDs. | Four Distribution tests, 22 direct AI tests, 30 manifest and release tests, six xtask tests, 25 Blog and Product source guard fixtures, stock manifest and Leptos feature selection passed. | Verify installed-state conversion and rollback on PostgreSQL. AI recovery without the original generated bytes still needs a durable checkpoint. |
